//! Preview lines: shaped and rasterized on worker threads straight from the
//! font file, cached as textures with a memory limit.
//!
//! Fonts are never loaded into Windows for a preview. The UI asks for a
//! [`Key`] every frame; a miss queues a job and shows the last texture of the
//! same face and size until the new one arrives.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::Instant;

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureId, TextureOptions};
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::shape::ShapeContext;
use swash::zeno::Format;
use swash::FontRef;

/// Widest line rendered, in pixels.
const MAX_LINE_PX: usize = 2400;
/// Line box height as a multiple of the font size.
pub const LINE_BOX: f32 = 1.6;

/// What identifies one rendered line.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    /// Index into the snapshot's faces.
    pub face: u32,
    /// Font size in physical pixels.
    pub px: u16,
    pub text: Arc<str>,
    /// Variation and feature settings: `wght=700;+smcp;-liga`. Empty for the
    /// font's defaults.
    pub opts: Arc<str>,
    /// Text color baked into the line. Only color fonts use it; for all
    /// others it is zero and the line is a mask tinted when drawn.
    pub fg: [u8; 3],
    /// Width to wrap the text at, in pixels; 0 keeps it on one line.
    pub wrap: u16,
    /// Line height in tenths of the font size, for wrapped text; 0 = default.
    pub leading: u8,
}

/// `Shown::missing` of a line whose font file could not be read or drawn.
pub const UNREADABLE: u16 = u16::MAX;

/// A cached line as the UI needs it to draw.
#[derive(Clone, Copy)]
pub struct Shown {
    pub tex: TextureId,
    /// Size in physical pixels.
    pub size: [usize; 2],
    pub glyphs: u16,
    /// Glyphs of the text the font does not have.
    pub missing: u16,
    /// The texture carries its own colors and must not be tinted.
    pub colored: bool,
    /// False while an older line of the same face stands in.
    pub fresh: bool,
}

struct Entry {
    tex: TextureHandle,
    /// Size to draw at, in pixels. A thumbnail is drawn larger than its texture.
    size: [usize; 2],
    glyphs: u16,
    missing: u16,
    colored: bool,
    last_frame: u64,
    bytes: usize,
}

struct Job {
    key: Key,
    path: Arc<str>,
    index: u32,
    epoch: u64,
}

struct Done {
    key: Key,
    epoch: u64,
    w: usize,
    h: usize,
    pixels: Vec<Color32>,
    glyphs: u16,
    missing: u16,
    colored: bool,
    render_us: u32,
}

struct Shared {
    queue: Mutex<Vec<Job>>,
    cv: Condvar,
    inflight: Mutex<HashSet<Key>>,
    quit: AtomicBool,
}

pub struct Previews {
    shared: Arc<Shared>,
    rx: mpsc::Receiver<Done>,
    cache: HashMap<Key, Entry>,
    /// Latest line per face and size, shown while a new one renders.
    recent: HashMap<(u32, u16), Key>,
    wanted: Vec<Job>,
    wanted_set: HashSet<Key>,
    frame: u64,
    /// Bumped when the snapshot is replaced; older results are dropped.
    epoch: u64,
    bytes: usize,
    limit_bytes: usize,
    pub render_us: Vec<f32>,
    serial: u64,
}

impl Previews {
    pub fn new(ctx: &egui::Context, threads: usize, limit_bytes: usize) -> Previews {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Vec::new()),
            cv: Condvar::new(),
            inflight: Mutex::new(HashSet::new()),
            quit: AtomicBool::new(false),
        });
        let (tx, rx) = mpsc::channel();
        for i in 0..threads {
            let (s, t, c) = (shared.clone(), tx.clone(), ctx.clone());
            let _ = std::thread::Builder::new()
                .name(format!("typothek-preview-{i}"))
                .spawn(move || worker(s, t, c));
        }
        Previews {
            shared,
            rx,
            cache: HashMap::new(),
            recent: HashMap::new(),
            wanted: Vec::new(),
            wanted_set: HashSet::new(),
            frame: 0,
            epoch: 0,
            bytes: 0,
            limit_bytes,
            render_us: Vec::new(),
            serial: 0,
        }
    }

    /// Takes finished lines from the workers and trims the cache.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        while let Ok(d) = self.rx.try_recv() {
            if self.render_us.len() < 100_000 {
                self.render_us.push(d.render_us as f32);
            }
            if d.epoch != self.epoch || self.cache.contains_key(&d.key) {
                continue;
            }
            self.serial += 1;
            let bytes = d.w * d.h * 4;
            let tex = ctx.load_texture(
                format!("line{}", self.serial),
                ColorImage::new([d.w, d.h], d.pixels),
                TextureOptions::LINEAR,
            );
            self.recent.insert((d.key.face, d.key.px), d.key.clone());
            self.bytes += bytes;
            self.cache.insert(
                d.key,
                Entry {
                    tex,
                    size: [d.w, d.h],
                    glyphs: d.glyphs,
                    missing: d.missing,
                    colored: d.colored,
                    last_frame: self.frame,
                    bytes,
                },
            );
        }
        if self.bytes > self.limit_bytes {
            // The oldest few per frame, never a burst: freeing hundreds of
            // textures at once costs a frame.
            let cutoff = self.frame.saturating_sub(2);
            let mut old: Vec<(u64, Key)> = self
                .cache
                .iter()
                .filter(|(_, e)| e.last_frame < cutoff)
                .map(|(k, e)| (e.last_frame, k.clone()))
                .collect();
            old.sort_unstable_by_key(|(f, _)| *f);
            for (_, key) in old.into_iter().take(32) {
                if let Some(e) = self.cache.remove(&key) {
                    self.bytes -= e.bytes;
                }
                if self.recent.get(&(key.face, key.px)) == Some(&key) {
                    self.recent.remove(&(key.face, key.px));
                }
            }
        }
    }

    /// Returns the line for `key`, or an older line of the same face while
    /// the new one renders. Call order sets the priority: first asked, first
    /// rendered.
    pub fn get(&mut self, key: &Key, path: &str, index: u32) -> Option<Shown> {
        let frame = self.frame;
        if let Some(e) = self.cache.get_mut(key) {
            e.last_frame = frame;
            return Some(shown(e, true));
        }
        if self.wanted_set.insert(key.clone()) {
            self.wanted.push(Job {
                key: key.clone(),
                path: Arc::from(path),
                index,
                epoch: self.epoch,
            });
        }
        let stand_in = self.recent.get(&(key.face, key.px))?;
        let e = self.cache.get_mut(stand_in)?;
        e.last_frame = frame;
        Some(shown(e, false))
    }

    /// Replaces the job queue with what this frame asked for.
    pub fn end_frame(&mut self) {
        let inflight = self.shared.inflight.lock().unwrap();
        // Workers pop from the end, so the first request goes last.
        let jobs: Vec<Job> = self
            .wanted
            .drain(..)
            .rev()
            .filter(|j| !inflight.contains(&j.key))
            .collect();
        drop(inflight);
        self.wanted_set.clear();
        *self.shared.queue.lock().unwrap() = jobs;
        self.shared.cv.notify_all();
    }

    /// Drops everything; face indices changed with a new snapshot.
    pub fn clear(&mut self) {
        self.epoch += 1;
        self.cache.clear();
        self.recent.clear();
        self.bytes = 0;
        self.shared.queue.lock().unwrap().clear();
    }

    /// Puts a thumbnail in as the stand-in for a face until its real line is
    /// rendered. `scale` enlarges it to the size of the real line.
    pub fn put_stand_in(
        &mut self,
        ctx: &egui::Context,
        face: u32,
        px: u16,
        thumb: (usize, usize, &[u8]),
        scale: f32,
    ) -> Shown {
        let (w, h, alpha) = thumb;
        let key = Key { face, px, text: Arc::from("\u{1}thumbnail"), opts: Arc::from(""), fg: [0, 0, 0], wrap: 0, leading: 0 };
        self.serial += 1;
        let pixels = alpha.iter().map(|a| Color32::from_rgba_premultiplied(*a, *a, *a, *a)).collect();
        let tex = ctx.load_texture(format!("thumb{}", self.serial), ColorImage::new([w, h], pixels), TextureOptions::LINEAR);
        let bytes = w * h * 4;
        let entry = Entry {
            tex,
            size: [(w as f32 * scale) as usize, (h as f32 * scale) as usize],
            glyphs: 1,
            missing: 0,
            colored: false,
            last_frame: self.frame,
            bytes,
        };
        let out = shown(&entry, false);
        self.bytes += bytes;
        self.recent.insert((face, px), key.clone());
        if let Some(old) = self.cache.insert(key, entry) {
            self.bytes -= old.bytes;
        }
        out
    }

    /// Changes the memory limit of the cache.
    pub fn set_limit(&mut self, bytes: usize) {
        self.limit_bytes = bytes;
    }

    pub fn cached_lines(&self) -> usize {
        self.cache.len()
    }

    pub fn cached_bytes(&self) -> usize {
        self.bytes
    }
}

impl Drop for Previews {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Relaxed);
        self.shared.cv.notify_all();
    }
}

fn shown(e: &Entry, fresh: bool) -> Shown {
    Shown {
        tex: e.tex.id(),
        size: e.size,
        glyphs: e.glyphs,
        missing: e.missing,
        colored: e.colored,
        fresh,
    }
}

fn worker(shared: Arc<Shared>, tx: mpsc::Sender<Done>, ctx: egui::Context) {
    let mut shape = ShapeContext::new();
    let mut scale = ScaleContext::new();
    loop {
        let job = {
            let mut q = shared.queue.lock().unwrap();
            loop {
                if shared.quit.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(j) = q.pop() {
                    shared.inflight.lock().unwrap().insert(j.key.clone());
                    break j;
                }
                q = shared.cv.wait(q).unwrap();
            }
        };
        let started = Instant::now();
        let line = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            load_and_render(&mut shape, &mut scale, &job)
        }))
        .ok()
        .flatten();
        let line = line.unwrap_or_else(|| Line {
            w: 1,
            h: line_height_px(job.key.px),
            pixels: vec![Color32::TRANSPARENT; line_height_px(job.key.px)],
            glyphs: 0,
            missing: UNREADABLE,
            colored: false,
        });
        shared.inflight.lock().unwrap().remove(&job.key);
        let sent = tx.send(Done {
            key: job.key,
            epoch: job.epoch,
            w: line.w,
            h: line.h,
            pixels: line.pixels,
            glyphs: line.glyphs,
            missing: line.missing,
            colored: line.colored,
            render_us: started.elapsed().as_micros() as u32,
        });
        if sent.is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

/// Renders one line as an alpha map, for thumbnails: width, height, pixels.
pub fn render_alpha(path: &str, index: u32, text: &str, px: u16) -> Option<(usize, usize, Vec<u8>)> {
    thread_local! {
        static CTX: std::cell::RefCell<(ShapeContext, ScaleContext)> =
            std::cell::RefCell::new((ShapeContext::new(), ScaleContext::new()));
    }
    let job = Job {
        key: Key { face: 0, px, text: Arc::from(text), opts: Arc::from(""), fg: [0, 0, 0], wrap: 0, leading: 0 },
        path: Arc::from(path),
        index,
        epoch: 0,
    };
    let line = CTX.with(|c| {
        let (shape, scale) = &mut *c.borrow_mut();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_and_render(shape, scale, &job))).ok().flatten()
    })?;
    // A color font's line is not a mask; it gets no thumbnail.
    if line.colored || line.glyphs == 0 {
        return None;
    }
    Some((line.w, line.h, line.pixels.iter().map(|p| p.a()).collect()))
}

pub fn line_height_px(px: u16) -> usize {
    (px as f32 * LINE_BOX).ceil() as usize
}

struct Line {
    w: usize,
    h: usize,
    pixels: Vec<Color32>,
    glyphs: u16,
    missing: u16,
    colored: bool,
}

fn load_and_render(shape: &mut ShapeContext, scale: &mut ScaleContext, job: &Job) -> Option<Line> {
    let file = std::fs::File::open(&*job.path).ok()?;
    // SAFETY: read-only map; Typothek never writes font files.
    let map = unsafe { memmap2::Mmap::map(&file).ok()? };
    // swash reads sfnt data only, so web fonts are unpacked first.
    let unpacked;
    let data: &[u8] = match map.get(..4)? {
        b"wOFF" => {
            unpacked = wuff::decompress_woff1(&map).ok()?;
            &unpacked
        }
        b"wOF2" => {
            unpacked = wuff::decompress_woff2(&map).ok()?;
            &unpacked
        }
        _ => &map,
    };
    render_line(shape, scale, data, job.index, &job.key)
}

/// Splits `wght=700;+smcp;-liga` into variations and features.
fn parse_opts(opts: &str) -> (Vec<(String, f32)>, Vec<(String, u16)>) {
    let (mut vars, mut feats) = (Vec::new(), Vec::new());
    for part in opts.split(';').filter(|p| !p.is_empty()) {
        if let Some(tag) = part.strip_prefix('+') {
            feats.push((tag.to_string(), 1));
        } else if let Some(tag) = part.strip_prefix('-') {
            feats.push((tag.to_string(), 0));
        } else if let Some((tag, value)) = part.split_once('=') {
            if let Ok(v) = value.parse::<f32>() {
                vars.push((tag.to_string(), v));
            }
        }
    }
    (vars, feats)
}

fn render_line(
    shape: &mut ShapeContext,
    scale: &mut ScaleContext,
    data: &[u8],
    index: u32,
    key: &Key,
) -> Option<Line> {
    use swash::shape::Direction;
    use swash::text::{Codepoint, Script};

    let font = FontRef::from_index(data, index as usize)?;
    let px = key.px as f32;
    let (vars, feats) = parse_opts(&key.opts);
    let var_refs = || vars.iter().map(|(t, v)| (t.as_str(), *v));

    // Split the text into runs of one script; each run is shaped with its
    // own rules and direction. Spaces and punctuation stay with the run
    // before them.
    let is_rtl = |s: Script| {
        matches!(s, Script::Arabic | Script::Hebrew | Script::Syriac | Script::Thaana | Script::Nko | Script::Adlam)
    };
    let text: &str = &key.text;
    let mut runs: Vec<(usize, usize, Script)> = Vec::new();
    for (i, ch) in text.char_indices() {
        let sc = ch.script();
        let neutral = matches!(sc, Script::Common | Script::Inherited | Script::Unknown);
        match runs.last_mut() {
            Some(run) if neutral || run.2 == sc => run.1 = i + ch.len_utf8(),
            Some(run) if matches!(run.2, Script::Common) => {
                run.1 = i + ch.len_utf8();
                run.2 = sc;
            }
            _ => runs.push((i, i + ch.len_utf8(), if neutral { Script::Common } else { sc })),
        }
    }
    // The first run with a direction sets the direction of the line.
    let rtl = runs.iter().find(|r| !matches!(r.2, Script::Common)).is_some_and(|r| is_rtl(r.2));
    if rtl {
        runs.reverse();
    } else {
        // In a left-to-right line, neighbouring right-to-left runs read as
        // one right-to-left stretch: the later run stands to the left.
        let mut i = 0;
        while i < runs.len() {
            let mut j = i;
            while j < runs.len() && is_rtl(runs[j].2) {
                j += 1;
            }
            if j > i + 1 {
                runs[i..j].reverse();
            }
            i = j.max(i + 1);
        }
    }

    // One entry per cluster: its glyphs (id, x offset, y offset), its
    // advance and whether it is a space.
    struct Cluster {
        glyphs: Vec<(u16, f32, f32)>,
        advance: f32,
        space: bool,
    }
    let mut clusters: Vec<Cluster> = Vec::new();
    let mut missing = 0usize;
    let mut count = 0usize;
    let mut m = font.metrics(&[]).scale(px);
    for (start, end, script) in runs {
        let script = if matches!(script, Script::Common) { Script::Latin } else { script };
        let run_rtl = is_rtl(script);
        let mut shaper = shape
            .builder(font)
            .size(px)
            .script(script)
            .direction(if run_rtl { Direction::RightToLeft } else { Direction::LeftToRight })
            .variations(var_refs())
            .features(feats.iter().map(|(t, v)| (t.as_str(), *v)))
            .build();
        m = shaper.metrics();
        let part = &text[start..end];
        shaper.add_str(part);
        let first = clusters.len();
        shaper.shape_with(|c| {
            let mut cl = Cluster { glyphs: Vec::new(), advance: 0.0, space: false };
            cl.space =
                part.get(c.source.start as usize..).and_then(|t| t.chars().next()).is_some_and(|ch| ch.is_whitespace());
            for g in c.glyphs {
                cl.glyphs.push((g.id, cl.advance + g.x, g.y));
                cl.advance += g.advance;
                count += 1;
                if g.id == 0 && !cl.space {
                    missing += 1;
                }
            }
            clusters.push(cl);
        });
        if run_rtl {
            clusters[first..].reverse();
        }
    }

    // Break into lines at spaces when a wrap width is set.
    let wrap = key.wrap as f32;
    let mut lines: Vec<Vec<usize>> = vec![Vec::new()];
    if wrap > 0.0 {
        let mut pen = 0.0f32;
        let mut i = 0;
        while i < clusters.len() {
            // A word is a run of clusters up to and including one space.
            let mut j = i;
            let mut word = 0.0f32;
            while j < clusters.len() {
                word += clusters[j].advance;
                j += 1;
                if clusters[j - 1].space {
                    break;
                }
            }
            if pen > 0.0 && pen + word > wrap && lines.len() < 40 {
                lines.push(Vec::new());
                pen = 0.0;
            }
            lines.last_mut().unwrap().extend(i..j);
            pen += word;
            i = j;
        }
    } else {
        lines[0].extend(0..clusters.len());
    }

    let line_px = if key.leading > 0 && wrap > 0.0 {
        (px * key.leading as f32 / 10.0).ceil() as usize
    } else {
        line_height_px(key.px)
    }
    .max(1);
    let widest = lines
        .iter()
        .map(|l| l.iter().map(|i| clusters[*i].advance).sum::<f32>())
        .fold(0.0f32, f32::max);
    let h = line_px * lines.len();
    let w = (widest.ceil() as usize + 4).clamp(1, MAX_LINE_PX);
    let first_baseline = ((line_px as f32 - (m.ascent + m.descent)) / 2.0 + m.ascent).round() as i32;
    // Color fonts get the text color baked in, because a tint would also
    // recolor their color glyphs.
    let colored = key.fg != [0, 0, 0] || has_color_tables(&font);
    let ink = if colored { key.fg } else { [255, 255, 255] };
    // Premultiplied RGBA.
    let mut buf = vec![[0u8; 4]; w * h];

    let mut scaler = scale.builder(font).size(px).hint(false).variations(var_refs()).build();
    let sources: &[Source] = if colored {
        &[Source::ColorOutline(0), Source::ColorBitmap(StrikeWith::BestFit), Source::Outline]
    } else {
        &[Source::Outline]
    };
    let mut render = Render::new(sources);
    render.format(Format::Alpha);
    let mut svg = SvgGlyphs::new(&font, px / font.metrics(&[]).units_per_em.max(1) as f32);

    for (li, line) in lines.iter().enumerate() {
        let baseline = first_baseline + (li * line_px) as i32;
        let line_w: f32 = line.iter().map(|i| clusters[*i].advance).sum();
        // Right-to-left text is set flush right when it wraps.
        let mut pen = if rtl && wrap > 0.0 { (w as f32 - 4.0 - line_w).max(0.0) } else { 0.0 };
        for ci in line {
            let cl = &clusters[*ci];
            for (id, gx0, gy0) in &cl.glyphs {
                // The font's "missing glyph" box is not drawn; the row gets a marker.
                if *id == 0 {
                    continue;
                }
                let x = pen + gx0;
                if x as usize >= w {
                    break;
                }
                // An SVG glyph comes first where the font has one.
                if let Some(g) = svg.as_mut().and_then(|s| s.render(*id)) {
                    let gx = x.round() as i32 + 2 + g.left;
                    let gy = baseline - gy0.round() as i32 - g.top;
                    for row in 0..g.h {
                        let dy = gy + row;
                        if dy < 0 || dy >= h as i32 {
                            continue;
                        }
                        for col in 0..g.w {
                            let dx = gx + col;
                            if dx < 0 || dx >= w as i32 {
                                continue;
                            }
                            let src = &g.data[(row * g.w + col) as usize * 4..][..4];
                            if src[3] == 0 {
                                continue;
                            }
                            let d = &mut buf[dy as usize * w + dx as usize];
                            let inv = 255 - src[3] as u32;
                            for c in 0..4 {
                                d[c] = (src[c] as u32 + d[c] as u32 * inv / 255).min(255) as u8;
                            }
                        }
                    }
                    continue;
                }
                let Some(img) = render.render(&mut scaler, *id) else { continue };
                let (gw, gh) = (img.placement.width as i32, img.placement.height as i32);
                let gx = x.round() as i32 + 2 + img.placement.left;
                let gy = baseline - gy0.round() as i32 - img.placement.top;
                for row in 0..gh {
                    let dy = gy + row;
                    if dy < 0 || dy >= h as i32 {
                        continue;
                    }
                    for col in 0..gw {
                        let dx = gx + col;
                        if dx < 0 || dx >= w as i32 {
                            continue;
                        }
                        let i = (row * gw + col) as usize;
                        // Source pixel, premultiplied.
                        let src: [u8; 4] = match img.content {
                            Content::Mask => {
                                let a = img.data[i] as u32;
                                [
                                    (ink[0] as u32 * a / 255) as u8,
                                    (ink[1] as u32 * a / 255) as u8,
                                    (ink[2] as u32 * a / 255) as u8,
                                    a as u8,
                                ]
                            }
                            Content::Color => {
                                let p = &img.data[i * 4..i * 4 + 4];
                                let a = p[3] as u32;
                                [
                                    (p[0] as u32 * a / 255) as u8,
                                    (p[1] as u32 * a / 255) as u8,
                                    (p[2] as u32 * a / 255) as u8,
                                    a as u8,
                                ]
                            }
                            Content::SubpixelMask => continue,
                        };
                        if src[3] == 0 {
                            continue;
                        }
                        let d = &mut buf[dy as usize * w + dx as usize];
                        let inv = 255 - src[3] as u32;
                        for c in 0..4 {
                            d[c] = (src[c] as u32 + d[c] as u32 * inv / 255).min(255) as u8;
                        }
                    }
                }
            }
            pen += cl.advance;
        }
    }

    let pixels = buf.iter().map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])).collect();
    Some(Line {
        w,
        h,
        pixels,
        glyphs: count.min(u16::MAX as usize) as u16,
        missing: missing.min(u16::MAX as usize) as u16,
        colored,
    })
}

fn has_color_tables(font: &FontRef) -> bool {
    use swash::tag_from_bytes;
    [b"COLR", b"SVG ", b"CBDT", b"sbix"]
        .iter()
        .any(|t| font.table(tag_from_bytes(t)).is_some())
}

/// Color glyphs kept as SVG documents in the font's `SVG ` table.
struct SvgGlyphs<'a> {
    table: &'a [u8],
    /// First glyph, last glyph, offset and length of the document.
    records: Vec<(u16, u16, usize, usize)>,
    /// Parsed documents by record; `None` if one could not be read.
    trees: HashMap<usize, Option<resvg::usvg::Tree>>,
    /// Glyphs of large documents, each parsed on its own.
    single: HashMap<u16, Option<resvg::usvg::Tree>>,
    /// Pixels per font unit.
    scale: f32,
}

/// A drawn glyph: size, offset of its left edge from the pen, height of its
/// top edge above the baseline, premultiplied RGBA.
struct SvgImage {
    w: i32,
    h: i32,
    left: i32,
    top: i32,
    data: Vec<u8>,
}

impl<'a> SvgGlyphs<'a> {
    fn new(font: &FontRef<'a>, scale: f32) -> Option<SvgGlyphs<'a>> {
        let table = font.table(swash::tag_from_bytes(b"SVG "))?;
        let u16_at = |at: usize| table.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
        let u32_at = |at: usize| table.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let list = u32_at(2)?;
        let count = u16_at(list)? as usize;
        let mut records = Vec::new();
        for i in 0..count.min(4096) {
            let rec = list + 2 + i * 12;
            let (start, end) = (u16_at(rec)?, u16_at(rec + 2)?);
            let (offset, len) = (list.checked_add(u32_at(rec + 4)?)?, u32_at(rec + 8)?);
            if offset.checked_add(len)? <= table.len() && len <= MAX_SVG_BYTES {
                records.push((start, end, offset, len));
            }
        }
        Some(SvgGlyphs { table, records, trees: HashMap::new(), single: HashMap::new(), scale })
    }

    fn render(&mut self, glyph: u16) -> Option<SvgImage> {
        use resvg::{tiny_skia, usvg};
        let rec = self.records.iter().position(|r| r.0 <= glyph && glyph <= r.1)?;
        let (_, _, offset, len) = self.records[rec];
        let table = self.table;
        let raw_doc = &table[offset..offset + len];
        let big = len > BIG_SVG_BYTES && !raw_doc.starts_with(&[0x1f, 0x8b]);
        let tree = if big {
            // One document for thousands of glyphs (Noto Color Emoji has
            // 14 MB for 2,664): only this glyph and what it refers to is parsed.
            self.single.entry(glyph).or_insert_with(|| {
                let doc = single_glyph_doc(raw_doc, offset, glyph)?;
                usvg::Tree::from_data(&doc, &usvg::Options::default(), &closed_resolvers()).ok()
            })
        } else {
            self.trees.entry(rec).or_insert_with(|| {
                let raw = raw_doc;
                // Documents may be gzip-compressed.
                let mut text = Vec::new();
                let data: &[u8] = if raw.starts_with(&[0x1f, 0x8b]) {
                    use std::io::Read;
                    flate2::read::GzDecoder::new(raw).take(MAX_SVG_BYTES as u64 * 8).read_to_end(&mut text).ok()?;
                    &text
                } else {
                    raw
                };
                usvg::Tree::from_data(data, &usvg::Options::default(), &closed_resolvers()).ok()
            })
        }
        .as_ref()?;
        let node = tree.node_by_id(&format!("glyph{glyph}"))?;
        let bbox = node.abs_layer_bounding_box()?;
        // The document's origin is the glyph's origin on the baseline, y down.
        let (x0, y0) = ((bbox.x() * self.scale).floor(), (bbox.y() * self.scale).floor());
        let w = ((bbox.right() * self.scale).ceil() - x0) as i32;
        let h = ((bbox.bottom() * self.scale).ceil() - y0) as i32;
        if w <= 0 || h <= 0 || w > 4096 || h > 4096 {
            return None;
        }
        let mut pixmap = tiny_skia::Pixmap::new(w as u32, h as u32)?;
        // render_node puts the node's top-left corner at the origin; shift by
        // the part of a pixel that flooring took away.
        let shift = tiny_skia::Transform::from_translate(bbox.x() * self.scale - x0, bbox.y() * self.scale - y0);
        resvg::render_node(node, shift.pre_scale(self.scale, self.scale), &mut pixmap.as_mut())?;
        Some(SvgImage { w, h, left: x0 as i32, top: -(y0 as i32), data: pixmap.take() })
    }
}

/// Largest SVG document read from a font.
const MAX_SVG_BYTES: usize = 64 << 20;
/// From this size up a document is not parsed whole.
const BIG_SVG_BYTES: usize = 256 << 10;

/// A font's SVG must not make Typothek open other files.
fn closed_resolvers() -> resvg::usvg::Resolvers<'static> {
    resvg::usvg::Resolvers {
        image_href: resvg::usvg::ImageHrefResolver {
            resolve_data: resvg::usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _, _| None),
        },
    }
}

fn find_bytes(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

/// End of the element that starts at `start` (a `<`), one past its last byte.
fn element_end(doc: &[u8], start: usize) -> Option<usize> {
    let name_end = start + 1 + doc.get(start + 1..)?.iter().position(|c| matches!(c, b' ' | b'>' | b'/' | b'\n' | b'\t' | b'\r'))?;
    let name = &doc[start + 1..name_end];
    let open_end = find_bytes(doc, b">", name_end)?;
    if doc[open_end - 1] == b'/' {
        return Some(open_end + 1);
    }
    let mut depth = 1;
    let mut at = open_end + 1;
    loop {
        let lt = find_bytes(doc, b"<", at)?;
        let rest = &doc[lt + 1..];
        let gt = find_bytes(doc, b">", lt)?;
        if rest.starts_with(b"/") && rest[1..].starts_with(name) {
            depth -= 1;
            if depth == 0 {
                return Some(gt + 1);
            }
        } else if rest.starts_with(name)
            && rest.get(name.len()).is_some_and(|c| matches!(c, b' ' | b'>' | b'/' | b'\n' | b'\t' | b'\r'))
            && doc[gt - 1] != b'/'
        {
            depth += 1;
        }
        at = gt + 1;
    }
}

thread_local! {
    /// Where each element with an id starts, per large document. Keyed by
    /// the document's place and size in its font and its first bytes.
    static SVG_IDS: std::cell::RefCell<HashMap<(usize, usize, u64), std::rc::Rc<HashMap<Box<[u8]>, u32>>>> =
        std::cell::RefCell::new(HashMap::new());
}

fn id_index(doc: &[u8], offset: usize) -> std::rc::Rc<HashMap<Box<[u8]>, u32>> {
    let head = doc.iter().take(256).fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(*b as u64));
    SVG_IDS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 8 {
            cache.clear();
        }
        cache
            .entry((offset, doc.len(), head))
            .or_insert_with(|| {
                let mut ids = HashMap::new();
                let mut at = 0;
                while let Some(i) = find_bytes(doc, b" id=\"", at) {
                    let id_start = i + 5;
                    let Some(len) = doc[id_start..].iter().position(|c| *c == b'"') else { break };
                    if let Some(tag) = doc[..i].iter().rposition(|c| *c == b'<') {
                        ids.insert(doc[id_start..id_start + len].into(), tag as u32);
                    }
                    at = id_start + len;
                }
                std::rc::Rc::new(ids)
            })
            .clone()
    })
}

/// A small document with one glyph of a large one and everything it refers to.
fn single_glyph_doc(doc: &[u8], offset: usize, glyph: u16) -> Option<Vec<u8>> {
    let ids = id_index(doc, offset);
    let element = |id: &[u8]| -> Option<&[u8]> {
        let start = *ids.get(id)? as usize;
        Some(&doc[start..element_end(doc, start)?])
    };
    let root = element(format!("glyph{glyph}").as_bytes())?;
    // Follow href="#id" and url(#id), also inside what they point to.
    let mut wanted: Vec<Box<[u8]>> = Vec::new();
    let mut seen: HashSet<Box<[u8]>> = HashSet::new();
    let mut defs: Vec<&[u8]> = Vec::new();
    let scan = |text: &[u8], wanted: &mut Vec<Box<[u8]>>| {
        for (mark, close) in [(&b"href=\"#"[..], b'"'), (&b"url(#"[..], b')')] {
            let mut at = 0;
            while let Some(i) = find_bytes(text, mark, at) {
                let start = i + mark.len();
                let Some(len) = text[start..].iter().position(|c| *c == close) else { break };
                wanted.push(text[start..start + len].into());
                at = start + len;
            }
        }
    };
    scan(root, &mut wanted);
    while let Some(id) = wanted.pop() {
        if seen.len() > 4000 || !seen.insert(id.clone()) {
            continue;
        }
        if let Some(e) = element(&id) {
            scan(e, &mut wanted);
            defs.push(e);
        }
    }
    let mut out = Vec::with_capacity(root.len() + defs.iter().map(|d| d.len()).sum::<usize>() + 160);
    out.extend_from_slice(b"<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"><defs>");
    for d in &defs {
        out.extend_from_slice(d);
    }
    out.extend_from_slice(b"</defs>");
    out.extend_from_slice(root);
    out.extend_from_slice(b"</svg>");
    Some(out)
}
