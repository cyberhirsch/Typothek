//! Typothek render spike A: native Rust, egui + wgpu, own rasterization (swash).
//!
//! Question it answers: can a virtualized list of 10,000 fonts scroll and
//! re-render previews inside the budget in PRD section 4?
//!
//! Fonts are never loaded into Windows. Each preview line is shaped and
//! rasterized on worker threads from the memory-mapped file, uploaded as one
//! texture per row and cached.
//!
//! Usage:
//!   typothek-spike-native [--dir <folder>]... [--repeat-to N] [--threads N]
//!                         [--index-cache <file>] [--bench --out <file.json>]

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, RwLock};
use std::time::Instant;
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source};
use swash::shape::ShapeContext;
use swash::zeno::Format;
use swash::{FontDataRef, FontRef, StringId};

const CACHE_CAP: usize = 600;
const MAX_LINE_PX: usize = 1600;

// ---------------------------------------------------------------- index

#[derive(Clone, Serialize, Deserialize)]
struct Face {
    path: String,
    index: u32,
    family: String,
    style: String,
}

struct ScanResult {
    faces: Vec<Face>,
    files: usize,
    failed: usize,
    failed_paths: Vec<String>,
    ms: f64,
    from_cache: bool,
}

fn name(font: &FontRef, id: StringId) -> Option<String> {
    font.localized_strings()
        .find_by_id(id, None)
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
}

fn parse_file(path: &PathBuf) -> Option<Vec<Face>> {
    let file = std::fs::File::open(path).ok()?;
    let map = unsafe { memmap2::Mmap::map(&file).ok()? };
    let data = FontDataRef::new(&map)?;
    let mut out = Vec::new();
    for i in 0..data.len() {
        let Some(font) = data.get(i) else { continue };
        let family = name(&font, StringId::Family).unwrap_or_else(|| {
            path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
        });
        let style = name(&font, StringId::SubFamily).unwrap_or_else(|| "Regular".into());
        out.push(Face { path: path.to_string_lossy().into_owned(), index: i as u32, family, style });
    }
    (!out.is_empty()).then_some(out)
}

fn scan(dirs: &[PathBuf], threads: usize, cache: Option<&PathBuf>) -> ScanResult {
    let t = Instant::now();
    if let Some(c) = cache {
        if let Ok(bytes) = std::fs::read(c) {
            if let Ok(faces) = serde_json::from_slice::<Vec<Face>>(&bytes) {
                let files = faces.iter().map(|f| f.path.as_str()).collect::<HashSet<_>>().len();
                return ScanResult { faces, files, failed: 0, failed_paths: Vec::new(), ms: t.elapsed().as_secs_f64() * 1e3, from_cache: true };
            }
        }
    }
    let mut paths = Vec::new();
    for d in dirs {
        for e in walkdir::WalkDir::new(d).into_iter().flatten() {
            let p = e.path();
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            if e.file_type().is_file() && matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "otc") {
                paths.push(p.to_path_buf());
            }
        }
    }
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
    let parsed: Vec<Option<Vec<Face>>> = pool.install(|| paths.par_iter().map(parse_file).collect());
    let failed_paths: Vec<String> = paths.iter().zip(&parsed).filter(|(_, r)| r.is_none()).map(|(p, _)| p.to_string_lossy().into_owned()).collect();
    let failed = failed_paths.len();
    let mut faces: Vec<Face> = parsed.into_iter().flatten().flatten().collect();
    faces.sort_by(|a, b| (a.family.to_lowercase(), &a.style).cmp(&(b.family.to_lowercase(), &b.style)));
    let ms = t.elapsed().as_secs_f64() * 1e3;
    if let Some(c) = cache {
        if let Ok(json) = serde_json::to_vec(&faces) {
            let _ = std::fs::write(c, json);
        }
    }
    ScanResult { faces, files: paths.len(), failed, failed_paths, ms, from_cache: false }
}

// ---------------------------------------------------------------- render workers

#[derive(Clone)]
struct TextState {
    generation: u64,
    text: Arc<str>,
    px: f32,
    h_px: usize,
}

#[derive(Clone, Copy)]
struct Job {
    face_id: u32,
    generation: u64,
}

struct Done {
    face_id: u32,
    generation: u64,
    w: usize,
    h: usize,
    pixels: Vec<Color32>,
    missing: bool,
    render_us: u32,
}

struct Shared {
    faces: RwLock<Arc<Vec<Face>>>,
    text: RwLock<TextState>,
    queue: Mutex<Vec<Job>>,
    cv: Condvar,
    inflight: Mutex<HashSet<u32>>,
    quit: AtomicBool,
}

fn render_line(
    shape: &mut ShapeContext,
    scale: &mut ScaleContext,
    data: &[u8],
    index: u32,
    ts: &TextState,
) -> Option<(usize, Vec<Color32>, bool)> {
    let font = FontRef::from_index(data, index as usize)?;
    let m = font.metrics(&[]).scale(ts.px);
    let mut shaper = shape.builder(font).size(ts.px).build();
    shaper.add_str(&ts.text);
    let mut glyphs: Vec<(u16, f32, f32)> = Vec::with_capacity(ts.text.len());
    let (mut pen, mut missing) = (0.0f32, 0usize);
    shaper.shape_with(|c| {
        for g in c.glyphs {
            glyphs.push((g.id, pen + g.x, g.y));
            pen += g.advance;
            if g.id == 0 {
                missing += 1;
            }
        }
    });
    let h = ts.h_px;
    let w = (pen.ceil() as usize + 4).clamp(1, MAX_LINE_PX);
    let baseline = ((h as f32 - (m.ascent + m.descent)) / 2.0 + m.ascent).round() as i32;
    let mut alpha = vec![0u8; w * h];
    let mut scaler = scale.builder(font).size(ts.px).hint(false).build();
    let mut render = Render::new(&[Source::Outline]);
    render.format(Format::Alpha);
    for (id, x, y) in &glyphs {
        if *x as usize >= w {
            break;
        }
        let Some(img) = render.render(&mut scaler, *id) else { continue };
        if img.content != Content::Mask {
            continue;
        }
        let (gw, gh) = (img.placement.width as i32, img.placement.height as i32);
        let gx = x.round() as i32 + 2 + img.placement.left;
        let gy = baseline - y.round() as i32 - img.placement.top;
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
                let a = img.data[(row * gw + col) as usize];
                let d = &mut alpha[dy as usize * w + dx as usize];
                *d = (*d).max(a);
            }
        }
    }
    let pixels = alpha.iter().map(|&a| Color32::from_rgba_premultiplied(a, a, a, a)).collect();
    Some((w, pixels, !glyphs.is_empty() && missing * 2 > glyphs.len()))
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
                    shared.inflight.lock().unwrap().insert(j.face_id);
                    break j;
                }
                q = shared.cv.wait(q).unwrap();
            }
        };
        let ts = shared.text.read().unwrap().clone();
        if job.generation == ts.generation {
            let faces = shared.faces.read().unwrap().clone();
            let face = &faces[job.face_id as usize];
            let t = Instant::now();
            let rendered = std::fs::File::open(&face.path)
                .ok()
                .and_then(|f| unsafe { memmap2::Mmap::map(&f).ok() })
                .and_then(|map| render_line(&mut shape, &mut scale, &map, face.index, &ts));
            let (w, pixels, missing) =
                rendered.unwrap_or_else(|| (1, vec![Color32::TRANSPARENT; ts.h_px], true));
            let _ = tx.send(Done {
                face_id: job.face_id,
                generation: job.generation,
                w,
                h: ts.h_px,
                pixels,
                missing,
                render_us: t.elapsed().as_micros() as u32,
            });
            ctx.request_repaint();
        }
        shared.inflight.lock().unwrap().remove(&job.face_id);
    }
}

// ---------------------------------------------------------------- benchmark

fn stats(v: &[f32]) -> serde_json::Value {
    if v.is_empty() {
        return serde_json::json!(null);
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f32| s[((s.len() - 1) as f32 * q).round() as usize];
    let r = |x: f32| (x as f64 * 100.0).round() / 100.0;
    serde_json::json!({ "n": s.len(), "p50": r(p(0.5)), "p95": r(p(0.95)), "p99": r(p(0.99)), "max": r(s[s.len() - 1]) })
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Phase {
    WaitScan,
    Settle,
    SlowScroll,
    FastScroll,
    Jumps,
    Typing,
    Filter,
    Finished,
}

#[derive(Default)]
struct Samples {
    frame_ms: Vec<f32>,
    ui_ms: Vec<f32>,
    total_cpu_ms: Vec<f32>,
    latency_ms: Vec<f32>,
    row_frames: u64,
    empty_row_frames: u64,
    stale_row_frames: u64,
    left_before_ready: u64,
    section_max_ms: [f32; 5],
}

impl Samples {
    fn json(&self) -> serde_json::Value {
        let budget = 25.0;
        serde_json::json!({
            "frame_interval_ms": stats(&self.frame_ms),
            "frames_over_25ms": self.frame_ms.iter().filter(|&&f| f > budget).count(),
            "frames_over_33ms": self.frame_ms.iter().filter(|&&f| f > 33.4).count(),
            "app_ui_ms": stats(&self.ui_ms),
            "total_cpu_ms_egui_reported": stats(&self.total_cpu_ms),
            "row_visible_to_drawn_ms": stats(&self.latency_ms),
            "row_frames": self.row_frames,
            "empty_row_frames": self.empty_row_frames,
            "stale_row_frames": self.stale_row_frames,
            "rows_left_before_ready": self.left_before_ready,
            "worst_ms_by_section": { "scan_and_uploads": self.section_max_ms[0], "bench_driver": self.section_max_ms[1], "toolbar": self.section_max_ms[2], "list": self.section_max_ms[3], "scheduling": self.section_max_ms[4] },
        })
    }
}

struct Bench {
    out: PathBuf,
    phase: Phase,
    phase_start: Instant,
    step: usize,
    step_start: Instant,
    step_ready_at: Option<Instant>,
    pos_rows: f64,
    report: serde_json::Map<String, serde_json::Value>,
    step_ms: Vec<f32>,
}

// ---------------------------------------------------------------- app

struct Entry {
    tex: TextureHandle,
    generation: u64,
    size: [usize; 2],
    missing: bool,
    last_frame: u64,
}

struct App {
    t0: Instant,
    shared: Arc<Shared>,
    rx: mpsc::Receiver<Done>,
    scan_rx: mpsc::Receiver<ScanResult>,
    scan: Option<(usize, usize, f64, bool, usize)>, // files, failed, ms, from_cache, real faces
    failed_paths: Vec<String>,
    creator_ms: f64,
    repeat_to: usize,
    faces: Arc<Vec<Face>>,
    rows: Vec<u32>,
    cache: HashMap<u32, Entry>,
    wanted: HashSet<u32>,
    first_seen: HashMap<u32, Instant>,
    text: String,
    size_pt: f32,
    filter: String,
    filter_us: f64,
    generation: u64,
    ppp: f32,
    frame_no: u64,
    last_frame: Option<Instant>,
    last_first_row: usize,
    scroll_down: bool,
    force_offset: Option<f32>,
    all_ready: bool,
    visible: std::ops::Range<usize>,
    first_frame_ms: Option<f64>,
    render_us: Vec<f32>,
    samples: Samples,
    bench: Option<Bench>,
    threads: usize,
}

impl App {
    fn push_text_state(&mut self) {
        self.generation += 1;
        let px = (self.size_pt * self.ppp).round();
        *self.shared.text.write().unwrap() = TextState {
            generation: self.generation,
            text: Arc::from(self.text.as_str()),
            px,
            h_px: (px * 1.6).ceil() as usize,
        };
    }

    fn row_height(&self) -> f32 {
        16.0 + (self.size_pt * self.ppp).round() * 1.6 / self.ppp + 6.0
    }

    fn apply_filter(&mut self) -> f64 {
        let t = Instant::now();
        let q = self.filter.to_lowercase();
        self.rows = if q.is_empty() {
            (0..self.faces.len() as u32).collect()
        } else {
            self.faces
                .iter()
                .enumerate()
                .filter(|(_, f)| f.family.to_lowercase().contains(&q))
                .map(|(i, _)| i as u32)
                .collect()
        };
        t.elapsed().as_secs_f64() * 1e6
    }

    fn poll_scan(&mut self) {
        if let Ok(r) = self.scan_rx.try_recv() {
            let real = r.faces.len();
            let mut faces = r.faces;
            if self.repeat_to > real && real > 0 {
                let base = faces.clone();
                while faces.len() < self.repeat_to {
                    let take = (self.repeat_to - faces.len()).min(base.len());
                    faces.extend_from_slice(&base[..take]);
                }
            }
            self.faces = Arc::new(faces);
            *self.shared.faces.write().unwrap() = self.faces.clone();
            self.scan = Some((r.files, r.failed, r.ms, r.from_cache, real));
            self.failed_paths = r.failed_paths;
            self.filter_us = self.apply_filter();
        }
    }

    fn drain_results(&mut self, ctx: &egui::Context) {
        while let Ok(d) = self.rx.try_recv() {
            self.render_us.push(d.render_us as f32);
            if !self.wanted.contains(&d.face_id) {
                continue;
            }
            if self.cache.get(&d.face_id).is_some_and(|e| e.generation >= d.generation) {
                continue;
            }
            let img = ColorImage::new([d.w, d.h], d.pixels);
            let tex = ctx.load_texture(format!("f{}", d.face_id), img, TextureOptions::LINEAR);
            self.cache.insert(
                d.face_id,
                Entry { tex, generation: d.generation, size: [d.w, d.h], missing: d.missing, last_frame: self.frame_no },
            );
        }
        if self.cache.len() > CACHE_CAP {
            // A few per frame, never a burst: freeing hundreds of textures at once costs a frame.
            let cutoff = self.frame_no.saturating_sub(2);
            let victims: Vec<u32> =
                self.cache.iter().filter(|(_, e)| e.last_frame < cutoff).map(|(k, _)| *k).take(32).collect();
            for v in victims {
                self.cache.remove(&v);
            }
        }
    }

    fn schedule(&mut self) {
        let n = self.visible.len().max(1);
        let ahead = if self.scroll_down {
            self.visible.end..(self.visible.end + n).min(self.rows.len())
        } else {
            self.visible.start.saturating_sub(n)..self.visible.start
        };
        let inflight = self.shared.inflight.lock().unwrap().clone();
        let cur = self.generation;
        let mut jobs = Vec::new();
        self.wanted.clear();
        let mut ahead_rows: Vec<usize> = ahead.collect();
        if self.scroll_down {
            ahead_rows.reverse(); // farthest first, so the nearest is popped first
        }
        for r in ahead_rows.into_iter().chain(self.visible.clone().rev()) {
            let Some(&id) = self.rows.get(r) else { continue };
            self.wanted.insert(id);
            let ready = self.cache.get(&id).is_some_and(|e| e.generation == cur);
            if !ready && !inflight.contains(&id) {
                jobs.push(Job { face_id: id, generation: cur });
            }
        }
        *self.shared.queue.lock().unwrap() = jobs;
        self.shared.cv.notify_all();
    }

    fn take_samples(&mut self) -> serde_json::Value {
        let j = self.samples.json();
        self.samples = Samples::default();
        j
    }

    fn bench_tick(&mut self, ctx: &egui::Context) {
        let Some(mut b) = self.bench.take() else { return };
        let now = Instant::now();
        let row_h = self.row_height();
        let dt = self.samples.frame_ms.last().copied().unwrap_or(0.0) as f64 / 1e3;
        let next = |b: &mut Bench, p: Phase| {
            b.phase = p;
            b.phase_start = now;
            b.step = 0;
            b.step_start = now;
            b.step_ready_at = None;
            b.step_ms.clear();
        };
        match b.phase {
            Phase::WaitScan => {
                if let Some((files, failed, ms, from_cache, real)) = self.scan {
                    b.report.insert(
                        "index".into(),
                        serde_json::json!({
                            "font_files": files, "failed": failed, "failed_files": self.failed_paths, "faces_on_disk": real,
                            "rows_after_repeat": self.faces.len(), "ms": (ms * 10.0).round() / 10.0,
                            "from_cache": from_cache,
                            "files_per_second": if from_cache { serde_json::json!(null) } else { serde_json::json!((files as f64 / (ms / 1e3)).round()) },
                        }),
                    );
                    next(&mut b, Phase::Settle);
                }
            }
            Phase::Settle => {
                if self.all_ready && !self.visible.is_empty() {
                    b.report.insert(
                        "start".into(),
                        serde_json::json!({
                            "gpu_and_window_ready_ms": self.creator_ms.round(),
                            "first_frame_ms": self.first_frame_ms.map(|m| m.round()),
                            "first_full_view_ms": (self.t0.elapsed().as_secs_f64() * 1e3).round(),
                            "visible_rows": self.visible.len(),
                        }),
                    );
                    self.samples = Samples::default();
                    b.pos_rows = 0.0;
                    next(&mut b, Phase::SlowScroll);
                }
            }
            Phase::SlowScroll | Phase::FastScroll => {
                let speed = if b.phase == Phase::SlowScroll { 30.0 } else { 400.0 };
                b.pos_rows += speed * dt;
                self.force_offset = Some((b.pos_rows as f32) * row_h);
                if now.duration_since(b.phase_start).as_secs_f32() > 6.0 {
                    let key = if b.phase == Phase::SlowScroll { "scroll_30_rows_per_s" } else { "scroll_400_rows_per_s" };
                    let s = self.take_samples();
                    b.report.insert(key.into(), s);
                    let p = if b.phase == Phase::SlowScroll { Phase::FastScroll } else { Phase::Jumps };
                    next(&mut b, p);
                }
            }
            Phase::Jumps | Phase::Typing => {
                // A step: change something, wait until every visible row is current, pause, repeat.
                let begin = b.step_ready_at.is_some_and(|t| now.duration_since(t).as_millis() > 150)
                    || (b.step == 0 && b.step_ready_at.is_none() && b.step_start == b.phase_start);
                if begin && b.step < 20 {
                    b.step += 1;
                    b.step_start = now;
                    b.step_ready_at = None;
                    if b.phase == Phase::Jumps {
                        let n = self.rows.len().max(1);
                        let row = (b.step * 7919 + 13) % n;
                        self.force_offset = Some(row as f32 * row_h);
                    } else {
                        let c = (b'a' + (b.step % 26) as u8) as char;
                        self.text.push(c);
                        self.push_text_state();
                    }
                    self.all_ready = false;
                } else if b.step > 0 && b.step_ready_at.is_none() && self.all_ready {
                    b.step_ready_at = Some(now);
                    b.step_ms.push(now.duration_since(b.step_start).as_secs_f32() * 1e3);
                } else if begin && b.step >= 20 {
                    let key = if b.phase == Phase::Jumps { "jump_to_all_visible_drawn_ms" } else { "keystroke_to_all_visible_updated_ms" };
                    b.report.insert(key.into(), stats(&b.step_ms));
                    let s = self.take_samples();
                    b.report.insert(format!("{key}_frames"), s);
                    let p = if b.phase == Phase::Jumps { Phase::Typing } else { Phase::Filter };
                    if b.phase == Phase::Jumps {
                        self.force_offset = Some(0.0);
                    }
                    next(&mut b, p);
                    b.step_start = now; // keeps `begin` true for step 0 of the next phase
                }
            }
            Phase::Filter => {
                let saved = self.filter.clone();
                let mut us = Vec::new();
                for q in ["a", "sans", "mono", "ar", "bold", "x", "segoe", "no", "ti", "zzz"] {
                    self.filter = q.into();
                    us.push(self.apply_filter() as f32 / 1e3);
                }
                self.filter = saved;
                self.apply_filter();
                b.report.insert("name_filter_ms".into(), stats(&us));
                next(&mut b, Phase::Finished);
            }
            Phase::Finished => {
                let (ws, peak) = memory_mb();
                b.report.insert("memory_mb".into(), serde_json::json!({ "working_set": ws, "peak_working_set": peak }));
                b.report.insert("line_render_us_per_row".into(), stats(&self.render_us));
                b.report.insert(
                    "setup".into(),
                    serde_json::json!({
                        "worker_threads": self.threads, "pixels_per_point": self.ppp,
                        "preview_size_pt": self.size_pt, "texture_cache_rows": CACHE_CAP,
                    }),
                );
                let _ = std::fs::write(&b.out, serde_json::to_string_pretty(&b.report).unwrap());
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }
        self.bench = Some(b);
    }
}

fn lap(s: &mut Samples, i: usize, mark: &mut Instant) {
    let n = Instant::now();
    let ms = n.duration_since(*mark).as_secs_f32() * 1e3;
    if ms > s.section_max_ms[i] {
        s.section_max_ms[i] = ms;
    }
    *mark = n;
}

fn memory_mb() -> (u64, u64) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, cb) != 0 {
            return ((c.WorkingSetSize >> 20) as u64, (c.PeakWorkingSetSize >> 20) as u64);
        }
    }
    (0, 0)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ui_start = Instant::now();
        let ctx = ui.ctx().clone();
        self.frame_no += 1;
        if self.first_frame_ms.is_none() {
            self.first_frame_ms = Some(self.t0.elapsed().as_secs_f64() * 1e3);
        }
        if let Some(prev) = self.last_frame.replace(ui_start) {
            self.samples.frame_ms.push(ui_start.duration_since(prev).as_secs_f32() * 1e3);
        }
        if let Some(cpu) = frame.info().cpu_usage {
            self.samples.total_cpu_ms.push(cpu * 1e3);
        }
        let ppp = ctx.pixels_per_point();
        if (ppp - self.ppp).abs() > 0.001 {
            self.ppp = ppp;
            self.push_text_state();
        }

        let mut mark = Instant::now();
        self.poll_scan();
        self.drain_results(&ctx);
        lap(&mut self.samples, 0, &mut mark);
        self.force_offset = None;
        self.bench_tick(&ctx);
        lap(&mut self.samples, 1, &mut mark);

        egui::Panel::top("bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Preview");
                if ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(380.0)).changed() {
                    self.push_text_state();
                }
                if ui.add(egui::Slider::new(&mut self.size_pt, 10.0..=96.0).text("pt")).changed() {
                    self.push_text_state();
                }
                ui.label("Filter");
                if ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(160.0)).changed() {
                    self.filter_us = self.apply_filter();
                }
                let fps = self.samples.frame_ms.last().map_or(0.0, |ms| 1000.0 / ms);
                ui.label(format!(
                    "{} rows · filter {:.0} µs · {:.0} fps · cache {}",
                    self.rows.len(), self.filter_us, fps, self.cache.len()
                ));
                if let Some(b) = &self.bench {
                    ui.label(format!("· bench: {:?}", b.phase));
                }
            });
        });

        lap(&mut self.samples, 2, &mut mark);
        let row_h = self.row_height();
        let cur = self.generation;
        let now = Instant::now();
        let mut visible = 0..0;
        let mut all_ready = true;
        egui::CentralPanel::default().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::vertical().auto_shrink(false);
            if let Some(off) = self.force_offset {
                area = area.vertical_scroll_offset(off);
            }
            area.show_rows(ui, row_h, self.rows.len(), |ui, range| {
                visible = range.clone();
                for r in range {
                    let id = self.rows[r];
                    let face = &self.faces[id as usize];
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::hover());
                    let p = ui.painter();
                    p.text(
                        rect.left_top() + egui::vec2(8.0, 2.0),
                        egui::Align2::LEFT_TOP,
                        format!("{} — {}", face.family, face.style),
                        egui::FontId::proportional(11.0),
                        Color32::from_gray(130),
                    );
                    self.samples.row_frames += 1;
                    match self.cache.get_mut(&id) {
                        Some(e) => {
                            e.last_frame = self.frame_no;
                            let size = egui::vec2(e.size[0] as f32, e.size[1] as f32) / self.ppp;
                            let at = rect.left_top() + egui::vec2(8.0, 16.0);
                            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                            let tint = if e.missing { Color32::from_gray(90) } else { Color32::from_gray(235) };
                            p.image(e.tex.id(), egui::Rect::from_min_size(at, size), uv, tint);
                            if e.generation == cur {
                                if let Some(t) = self.first_seen.remove(&id) {
                                    self.samples.latency_ms.push(now.duration_since(t).as_secs_f32() * 1e3);
                                }
                            } else {
                                all_ready = false;
                                self.samples.stale_row_frames += 1;
                                self.first_seen.entry(id).or_insert(now);
                            }
                        }
                        None => {
                            all_ready = false;
                            self.samples.empty_row_frames += 1;
                            self.first_seen.entry(id).or_insert(now);
                        }
                    }
                }
            });
        });

        lap(&mut self.samples, 3, &mut mark);
        // Rows that scrolled away before their preview arrived.
        let vis_ids: HashSet<u32> = visible.clone().filter_map(|r| self.rows.get(r).copied()).collect();
        let before = self.first_seen.len();
        self.first_seen.retain(|id, _| vis_ids.contains(id));
        self.samples.left_before_ready += (before - self.first_seen.len()) as u64;

        self.scroll_down = visible.start >= self.last_first_row;
        self.last_first_row = visible.start;
        self.visible = visible;
        self.all_ready = all_ready && self.scan.is_some();
        self.schedule();
        lap(&mut self.samples, 4, &mut mark);

        self.samples.ui_ms.push(ui_start.elapsed().as_secs_f32() * 1e3);
        if self.bench.is_some() || !self.all_ready {
            ctx.request_repaint();
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Relaxed);
        self.shared.cv.notify_all();
    }
}

fn main() -> eframe::Result {
    let t0 = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut dirs: Vec<PathBuf> = Vec::new();
    let (mut repeat_to, mut bench, mut out, mut index_cache) = (0usize, false, PathBuf::from("bench.json"), None);
    let mut threads = std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(2, 8);
    let mut i = 0;
    while i < args.len() {
        let val = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--dir" => { dirs.push(val.into()); i += 1; }
            "--repeat-to" => { repeat_to = val.parse().unwrap_or(0); i += 1; }
            "--threads" => { threads = val.parse().unwrap_or(threads); i += 1; }
            "--out" => { out = val.into(); i += 1; }
            "--index-cache" => { index_cache = Some(PathBuf::from(val)); i += 1; }
            "--bench" => bench = true,
            other => eprintln!("unknown argument: {other}"),
        }
        i += 1;
    }
    if dirs.is_empty() {
        dirs.push("C:\\Windows\\Fonts".into());
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
        }
    }

    let (scan_tx, scan_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = scan_tx.send(scan(&dirs, threads, index_cache.as_ref()));
    });

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1400.0, 900.0]).with_title("Typothek render spike A"),
        ..Default::default()
    };
    eframe::run_native(
        "Typothek render spike A",
        options,
        Box::new(move |cc| {
            let shared = Arc::new(Shared {
                faces: RwLock::new(Arc::new(Vec::new())),
                text: RwLock::new(TextState { generation: 0, text: Arc::from(""), px: 32.0, h_px: 52 }),
                queue: Mutex::new(Vec::new()),
                cv: Condvar::new(),
                inflight: Mutex::new(HashSet::new()),
                quit: AtomicBool::new(false),
            });
            let (tx, rx) = mpsc::channel();
            for _ in 0..threads {
                let (s, t, c) = (shared.clone(), tx.clone(), cc.egui_ctx.clone());
                std::thread::spawn(move || worker(s, t, c));
            }
            let now = Instant::now();
            let mut app = App {
                t0,
                shared,
                rx,
                scan_rx,
                scan: None,
                failed_paths: Vec::new(),
                creator_ms: t0.elapsed().as_secs_f64() * 1e3,
                repeat_to,
                faces: Arc::new(Vec::new()),
                rows: Vec::new(),
                cache: HashMap::new(),
                wanted: HashSet::new(),
                first_seen: HashMap::new(),
                text: "Typothek — Hamburgefonstiv 0123".into(),
                size_pt: 32.0,
                filter: String::new(),
                filter_us: 0.0,
                generation: 0,
                ppp: cc.egui_ctx.pixels_per_point(),
                frame_no: 0,
                last_frame: None,
                last_first_row: 0,
                scroll_down: true,
                force_offset: None,
                all_ready: false,
                visible: 0..0,
                first_frame_ms: None,
                render_us: Vec::new(),
                samples: Samples::default(),
                bench: bench.then(|| Bench {
                    out,
                    phase: Phase::WaitScan,
                    phase_start: now,
                    step: 0,
                    step_start: now,
                    step_ready_at: None,
                    pos_rows: 0.0,
                    report: serde_json::Map::new(),
                    step_ms: Vec::new(),
                }),
                threads,
            };
            app.push_text_state();
            Ok(Box::new(app))
        }),
    )
}
