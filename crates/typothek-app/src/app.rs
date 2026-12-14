//! The Typothek window: state, toolbar, font list and grid, compare strip,
//! status bar. Side panel, detail panel, dialogs and actions live in their
//! own modules.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::Instant;

use eframe::egui::{self, Align2, Color32, FontId, Key as K, Pos2, Rect, Sense, Vec2};
use typothek_core::activate::Mode;
use typothek_core::db::{Db, Source};
use typothek_core::facets::LANGUAGES;
use typothek_core::index::{Filter, Index, Outcome, Sort};
use typothek_core::scan::{Progress, ScanSummary};
use typothek_core::snapshot::{Snapshot, FLAG_COLOR, FLAG_MONOSPACE, FLAG_VARIABLE};
use typothek_core::user::{self, UserData};

use crate::bench::{Bench, Shot};
use crate::detail::DetailState;
use crate::dialogs::Dialogs;
use crate::preview::{line_height_px, Key, Previews, Shown};

pub const PANGRAM: &str = "The quick brown fox jumps over the lazy dog";
pub const ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz";
pub const NUMERALS: &str = "0123456789 ½ ¼ € $ £ % & @ # ! ?";
pub const PARAGRAPH: &str = "Typography is the craft of arranging type so that written language is \
legible, readable and appealing when it is displayed.";

/// Short license labels for the badge in rows, by class index.
pub const LICENSE_SHORT: [&str; 8] =
    ["license ?", "OFL", "Apache", "UFL", "public domain", "personal use", "commercial", "bundled"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    List,
    Grid,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Preset {
    Pangram,
    Alphabet,
    Numerals,
    FontName,
    Paragraph,
    /// Sample sentence of the language chosen in the filter.
    Language,
    Custom,
}

impl Preset {
    fn label(&self) -> &'static str {
        match self {
            Preset::Pangram => "Pangram",
            Preset::Alphabet => "Alphabet",
            Preset::Numerals => "Numerals",
            Preset::FontName => "Font name",
            Preset::Paragraph => "Paragraph",
            Preset::Language => "Language sample",
            Preset::Custom => "Custom",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    /// Index into the snapshot's families.
    Family(u32),
    /// Index into the snapshot's faces.
    Face(u32),
}

pub enum BgMsg {
    Progress(Progress),
    Done(ScanSummary),
    Error(String),
    /// The per-user font list in the registry changed, by any program.
    FontsChanged,
    /// An activation that ran in the background has finished.
    Activated(String),
}

pub enum BgCmd {
    /// Sources changed: watch them again and scan.
    Rescan,
}

/// What a dragged selection carries.
pub struct DragFonts;

pub struct StartOptions {
    pub t0: Instant,
    pub db_path: PathBuf,
    pub threads: usize,
    pub bench: Option<PathBuf>,
    pub screenshot: Option<PathBuf>,
    /// Scripted input to play, see `script.rs`.
    pub script: Option<PathBuf>,
    pub select: Option<String>,
    pub view: Option<View>,
    pub expand_all: bool,
    pub light: bool,
    pub text: Option<String>,
    pub filter: Option<String>,
}

pub struct App {
    pub(crate) t0: Instant,
    pub(crate) db: Db,
    pub(crate) data_dir: PathBuf,
    pub(crate) snap: Arc<Snapshot>,
    pub(crate) user: UserData,
    pub(crate) index: Index,
    pub(crate) sources: Vec<Source>,
    /// Face shown for a collapsed family.
    pub(crate) rep_face: Vec<u32>,
    /// Faces per family without duplicates.
    pub(crate) style_count: Vec<u16>,
    /// License class of the family's shown face, after corrections.
    pub(crate) fam_license: Vec<u8>,
    pub(crate) family_by_id: HashMap<i64, u32>,
    pub(crate) family_by_name: HashMap<String, u32>,
    pub(crate) face_by_id: HashMap<i64, u32>,
    /// A face that carries each tag, to draw the tag's button in.
    pub(crate) tag_face: HashMap<u32, u32>,
    pub(crate) previews: Previews,
    pub(crate) thumbs: crate::thumbs::Thumbs,
    ctx: egui::Context,
    bg_rx: mpsc::Receiver<BgMsg>,
    pub(crate) bg_tx: mpsc::Sender<BgMsg>,
    pub(crate) db_path: PathBuf,
    pub(crate) busy: bool,
    pub(crate) bg_cmd: mpsc::Sender<BgCmd>,
    pub(crate) status: String,
    scanning: bool,
    last_reload: Instant,
    parsed_at_reload: usize,

    pub(crate) view: View,
    pub(crate) filter: Filter,
    pub(crate) sort: Sort,
    pub(crate) outcome: Outcome,
    pub(crate) filter_ms: f32,
    rows: Vec<Row>,
    expanded: HashSet<i64>,
    /// Families selected for tagging, lists and activation.
    pub(crate) selection: BTreeSet<i64>,
    anchor: Option<i64>,
    /// The family the detail panel shows.
    pub(crate) selected_family: Option<i64>,
    pub(crate) selected_face: Option<i64>,
    pub(crate) pinned: Vec<i64>,
    pub(crate) detail: DetailState,
    pub(crate) dialogs: Dialogs,

    pub(crate) preset: Preset,
    pub(crate) text: String,
    pub(crate) default_text: String,
    custom_presets: Vec<String>,
    pub(crate) size_pt: f32,
    pub(crate) dark: bool,
    /// Families rated with one star are left out of every view.
    pub(crate) hide_one_star: bool,
    pub(crate) fg: Color32,
    pub(crate) bg: Color32,
    pub(crate) mode: Mode,
    pub(crate) deactivate_previous: bool,
    pub(crate) cache_mb: u32,
    pub(crate) ui_scale: f32,

    pub(crate) ppp: f32,
    frame_no: u64,
    last_frame: Option<Instant>,
    pub(crate) frame_ms: f32,
    /// Time the previous frame spent inside `ui`, the app's own share of `frame_ms`.
    pub(crate) ui_ms: f32,
    first_frame_ms: Option<f64>,
    visible: Range<usize>,
    last_first_row: usize,
    scroll_down: bool,
    list_height: f32,
    force_offset: Option<f32>,
    reveal_selection: bool,
    grid_cols: usize,
    /// Every visible preview is current.
    pub(crate) all_ready: bool,
    /// `all_ready` of the frame before.
    pub(crate) was_ready: bool,
    pub(crate) row_frames: u64,
    pub(crate) empty_row_frames: u64,
    pub(crate) stale_row_frames: u64,
    bench: Option<Bench>,
    shot: Option<Shot>,
    script: Option<crate::script::Script>,
    pub(crate) threads: usize,
    pub(crate) creator_ms: f64,
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        opts: StartOptions,
        db: Db,
        bg_rx: mpsc::Receiver<BgMsg>,
        bg_tx: mpsc::Sender<BgMsg>,
        bg_cmd: mpsc::Sender<BgCmd>,
    ) -> App {
        let data_dir = opts.db_path.parent().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let custom_presets = std::fs::read_to_string(data_dir.join("presets.txt"))
            .map(|s| s.lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect())
            .unwrap_or_default();
        let get = |k: &str| user::setting(&db, k);
        let default_text = get("default_text").filter(|t| !t.trim().is_empty()).unwrap_or_else(|| PANGRAM.into());
        let dark = if opts.light { false } else { get("theme").as_deref() != Some("light") };
        let mode = if get("activation_mode").as_deref() == Some("permanent") { Mode::Permanent } else { Mode::Session };
        let cache_mb = get("cache_mb").and_then(|v| v.parse().ok()).unwrap_or(128u32).clamp(32, 1024);
        let ui_scale = get("ui_scale").and_then(|v| v.parse().ok()).unwrap_or(1.0f32).clamp(0.75, 2.0);
        let hide_one_star = get("hide_one_star").as_deref() == Some("1");
        let size_pt = get("size_pt").and_then(|v| v.parse().ok()).unwrap_or(32.0f32).clamp(8.0, 120.0);
        let view = opts.view.unwrap_or(if get("view").as_deref() == Some("grid") { View::Grid } else { View::List });
        let deactivate_previous = get("deactivate_previous").as_deref() == Some("1");
        let first_run = get("first_run_done").is_none() && opts.bench.is_none() && opts.screenshot.is_none() && opts.script.is_none();
        let now = Instant::now();
        cc.egui_ctx.set_zoom_factor(ui_scale);
        let mut app = App {
            t0: opts.t0,
            db,
            data_dir: data_dir.clone(),
            snap: Arc::new(Snapshot::default()),
            user: UserData::default(),
            index: Index::default(),
            sources: Vec::new(),
            rep_face: Vec::new(),
            style_count: Vec::new(),
            fam_license: Vec::new(),
            family_by_id: HashMap::new(),
            family_by_name: HashMap::new(),
            face_by_id: HashMap::new(),
            tag_face: HashMap::new(),
            previews: Previews::new(&cc.egui_ctx, opts.threads, cache_mb as usize * 1024 * 1024),
            thumbs: crate::thumbs::Thumbs::load(&data_dir.join("thumbs.bin"), &default_text),
            ctx: cc.egui_ctx.clone(),
            bg_rx,
            bg_tx,
            db_path: opts.db_path.clone(),
            busy: false,
            bg_cmd,
            status: String::new(),
            scanning: true,
            last_reload: now,
            parsed_at_reload: 0,
            view,
            filter: Filter::default(),
            sort: Sort::Name,
            outcome: Outcome::default(),
            filter_ms: 0.0,
            rows: Vec::new(),
            expanded: HashSet::new(),
            selection: BTreeSet::new(),
            anchor: None,
            selected_family: None,
            selected_face: None,
            pinned: Vec::new(),
            detail: DetailState::default(),
            dialogs: Dialogs { first_run, ..Default::default() },
            preset: if opts.text.is_some() { Preset::Custom } else { Preset::Pangram },
            text: opts.text.clone().unwrap_or_else(|| default_text.clone()),
            default_text,
            custom_presets,
            size_pt,
            dark,
            hide_one_star,
            fg: Color32::WHITE,
            bg: Color32::BLACK,
            mode,
            deactivate_previous,
            cache_mb,
            ui_scale,
            ppp: cc.egui_ctx.pixels_per_point(),
            frame_no: 0,
            last_frame: None,
            frame_ms: 0.0,
            ui_ms: 0.0,
            first_frame_ms: None,
            visible: 0..0,
            last_first_row: 0,
            scroll_down: true,
            list_height: 600.0,
            force_offset: None,
            reveal_selection: false,
            grid_cols: 1,
            all_ready: false,
            was_ready: false,
            row_frames: 0,
            empty_row_frames: 0,
            stale_row_frames: 0,
            bench: opts.bench.map(Bench::new),
            shot: opts.screenshot.map(Shot::new),
            script: opts.script.as_ref().map(crate::script::Script::load),
            threads: opts.threads,
            creator_ms: opts.t0.elapsed().as_secs_f64() * 1e3,
        };
        app.apply_theme(&cc.egui_ctx);
        app.reconcile_activations();
        app.reload_snapshot();
        if let Some(text) = &opts.filter {
            app.filter = app.index.filter_from_text(&text.replace(';', "\n"));
            app.refilter();
        }
        if opts.expand_all {
            app.expanded = app.snap.families.iter().map(|f| f.id).collect();
            app.rebuild_rows();
        }
        if let Some(name) = opts.select {
            if let Some(&i) = app.family_by_name.get(&name.to_lowercase()) {
                let id = app.snap.families[i as usize].id;
                app.selected_family = Some(id);
                app.selection.insert(id);
                app.reveal_selection = true;
            }
        }
        app
    }

    pub(crate) fn apply_theme(&mut self, ctx: &egui::Context) {
        ctx.set_visuals(panel_visuals(self.dark));
        if self.dark {
            self.bg = Color32::from_rgb(17, 18, 20);
            self.fg = Color32::from_rgb(236, 236, 236);
        } else {
            self.bg = Color32::from_rgb(250, 250, 248);
            self.fg = Color32::from_rgb(20, 20, 20);
        }
    }

    /// Color of secondary text on the preview ground. Chosen so the
    /// contrast against the ground stays above 4.5 to 1 on both grounds
    /// (computed: 5.4 to 1 dark, 5.1 to 1 light).
    pub(crate) fn weak(&self) -> Color32 {
        mix(self.bg, self.fg, if self.dark { 0.55 } else { 0.62 })
    }

    pub(crate) fn save_setting(&self, key: &str, value: &str) {
        let _ = user::set_setting(&self.db, key, value);
    }

    /// Reads the library again after a scan.
    pub(crate) fn reload_snapshot(&mut self) {
        let snap = match Snapshot::load(&self.db) {
            Ok(s) => s,
            Err(e) => {
                self.status = format!("Cannot read the library: {e}");
                return;
            }
        };
        self.rep_face.clear();
        self.style_count.clear();
        for fam in &snap.families {
            let faces = &snap.faces[fam.faces.clone()];
            let best = faces
                .iter()
                .enumerate()
                .min_by_key(|(_, f)| {
                    (f.is_duplicate(), f.slant != 0, (f.width - 100.0).abs() as u32, (f.weight as i32 - 400).unsigned_abs())
                })
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.rep_face.push((fam.faces.start + best) as u32);
            self.style_count
                .push(faces.iter().filter(|f| !f.is_duplicate()).count().min(u16::MAX as usize) as u16);
        }
        self.family_by_id = snap.families.iter().enumerate().map(|(i, f)| (f.id, i as u32)).collect();
        self.family_by_name =
            snap.families.iter().enumerate().map(|(i, f)| (f.name.to_lowercase(), i as u32)).collect();
        self.face_by_id = snap.faces.iter().enumerate().map(|(i, f)| (f.face_id, i as u32)).collect();
        self.snap = Arc::new(snap);
        self.sources = self.db.sources().unwrap_or_default();
        self.previews.clear();
        self.detail = DetailState::default();
        self.refresh_user();
    }

    /// Reads the user's data again and rebuilds the facet index. Called after
    /// every change to tags, lists, corrections or activations.
    pub(crate) fn refresh_user(&mut self) {
        let saved = self.index.filter_to_text(&self.filter);
        self.user = UserData::load(&self.db).unwrap_or_default();
        let sources: Vec<(i64, String, String)> = self
            .sources
            .iter()
            .map(|s| (s.id, s.path.to_string_lossy().into_owned(), s.kind.clone()))
            .collect();
        self.index = Index::build(&self.snap, &self.user, &sources);
        self.filter = self.index.filter_from_text(&saved);

        self.tag_face.clear();
        self.fam_license.clear();
        for (fi, _) in self.snap.families.iter().enumerate() {
            let rep = &self.snap.faces[self.rep_face[fi] as usize];
            let (lic, _) = typothek_core::index::effective_license(
                rep.license,
                self.snap.hash(rep),
                self.snap.path(rep),
                &self.snap.strings[rep.foundry as usize],
                &self.user.license_overrides,
            );
            self.fam_license.push(lic);
        }
        for g in self.index.groups.iter().filter(|g| g.tag_group.is_some()) {
            for o in &g.options {
                if let Some(fi) = (0..self.snap.families.len() as u32).find(|fi| self.index.has(*fi, *o)) {
                    self.tag_face.insert(*o, self.rep_face[fi as usize]);
                }
            }
        }
        self.detail.stale = true;
        self.refilter();
    }

    /// Runs the filter again and rebuilds the rows.
    pub(crate) fn refilter(&mut self) {
        let t = Instant::now();
        self.filter.hide_one_star = self.hide_one_star;
        self.outcome = self.index.apply(&self.filter, self.sort, &self.snap);
        self.filter_ms = t.elapsed().as_secs_f32() * 1e3;
        self.rebuild_rows();
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        for &i in &self.outcome.families {
            self.rows.push(Row::Family(i));
            let fam = &self.snap.families[i as usize];
            if self.expanded.contains(&fam.id) {
                for a in fam.faces.clone() {
                    if !self.snap.faces[a].is_duplicate() {
                        self.rows.push(Row::Face(a as u32));
                    }
                }
            }
        }
    }

    pub(crate) fn px(&self) -> u16 {
        (self.size_pt * self.ppp).round().clamp(4.0, 400.0) as u16
    }

    pub(crate) fn px_for(&self, pt: f32) -> u16 {
        (pt * self.ppp).round().clamp(4.0, 400.0) as u16
    }

    /// The language whose sample the "Language sample" preset shows.
    fn chosen_language(&self) -> Option<usize> {
        let g = self.index.group("language")?;
        let o = g.options.iter().find(|o| self.filter.is_set(**o))?;
        LANGUAGES.iter().position(|l| l.name == self.index.options[*o as usize].key)
    }

    /// Preview text for a face: the toolbar text, or the family name.
    pub(crate) fn text_for(&self, face: u32) -> Arc<str> {
        match self.preset {
            Preset::FontName => {
                let f = &self.snap.faces[face as usize];
                Arc::from(&*self.snap.family(f).name)
            }
            Preset::Language => Arc::from(self.chosen_language().map(|i| LANGUAGES[i].sample).unwrap_or(PANGRAM)),
            _ => Arc::from(self.text.as_str()),
        }
    }

    pub(crate) fn key(&self, face: u32, px: u16, text: Arc<str>, opts: &Arc<str>) -> Key {
        let color = self.snap.faces[face as usize].flags & FLAG_COLOR != 0;
        Key {
            face,
            px,
            text,
            opts: opts.clone(),
            fg: if color { [self.fg.r(), self.fg.g(), self.fg.b()] } else { [0, 0, 0] },
            wrap: 0,
            leading: 0,
        }
    }

    /// Asks for a line and returns what can be drawn now.
    pub(crate) fn line(&mut self, key: &Key) -> Option<Shown> {
        let snap = self.snap.clone();
        let face = &snap.faces[key.face as usize];
        let mut shown = self.previews.get(key, snap.path(face), face.face_index);
        if shown.is_none() && key.wrap == 0 && key.opts.is_empty() {
            // Nothing rendered yet: the cached thumbnail stands in, enlarged.
            if let Some((w, h, alpha)) = snap.hash(face).and_then(|hash| self.thumbs.get(hash, face.face_index)) {
                let scale = key.px as f32 / crate::thumbs::THUMB_PX as f32;
                shown = Some(self.previews.put_stand_in(&self.ctx, key.face, key.px, (w, h, &alpha), scale));
            }
        }
        self.row_frames += 1;
        match shown {
            Some(s) if s.fresh => {}
            Some(_) => {
                self.stale_row_frames += 1;
                self.all_ready = false;
            }
            None => {
                self.empty_row_frames += 1;
                self.all_ready = false;
            }
        }
        shown
    }

    /// Draws a line with its top-left corner at `at`, clipped to `clip`.
    pub(crate) fn paint_line(&self, ui: &egui::Ui, at: Pos2, clip: Rect, s: &Shown) {
        if s.glyphs == 0 && s.missing == crate::preview::UNREADABLE {
            ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).text(
                at + Vec2::new(2.0, 6.0),
                egui::Align2::LEFT_TOP,
                "File not available or not readable",
                egui::FontId::proportional(13.0),
                self.weak(),
            );
            return;
        }
        let size = Vec2::new(s.size[0] as f32, s.size[1] as f32) / self.ppp;
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let mostly_missing = s.glyphs > 0 && s.missing as u32 * 2 > s.glyphs as u32;
        let tint = match (s.colored, mostly_missing) {
            (true, _) => Color32::WHITE,
            (false, true) => mix(self.bg, self.fg, 0.3),
            (false, false) => self.fg,
        };
        ui.painter()
            .with_clip_rect(clip.intersect(ui.clip_rect()))
            .image(s.tex, Rect::from_min_size(at, size), uv, tint);
    }

    fn row_height(&self) -> f32 {
        20.0 + line_height_px(self.px()) as f32 / self.ppp + 6.0
    }

    fn poll_background(&mut self) {
        while let Ok(msg) = self.bg_rx.try_recv() {
            match msg {
                BgMsg::Progress(p) => {
                    self.scanning = true;
                    if p.files_to_parse > 0 {
                        self.status = format!("Scanning: {} of {} files", p.files_parsed, p.files_to_parse);
                        // Show fonts as they arrive, not only at the end.
                        if p.files_parsed > self.parsed_at_reload && self.last_reload.elapsed().as_millis() > 1500 {
                            self.parsed_at_reload = p.files_parsed;
                            self.last_reload = Instant::now();
                            self.reload_snapshot();
                        }
                    }
                }
                BgMsg::Done(s) => {
                    self.scanning = false;
                    self.parsed_at_reload = 0;
                    let mut status = String::new();
                    if s.parsed() + s.removed > 0 {
                        status = format!("Scan: {} new, {} changed, {} removed", s.added, s.changed, s.removed);
                        if s.failed > 0 {
                            status.push_str(&format!(", {} not readable", s.failed));
                        }
                        self.reload_snapshot();
                    }
                    for m in &s.missing_sources {
                        status.push_str(&format!("  Source not available: {m}"));
                    }
                    if !status.is_empty() || self.status.starts_with("Scanning") {
                        self.status = status;
                    }
                    // Thumbnails for whatever is new, once the scan is over.
                    self.thumbs.generate(self.snap.clone(), &self.default_text, self.ctx.clone());
                }
                BgMsg::Error(e) => {
                    self.scanning = false;
                    self.status = format!("Scan failed: {e}");
                }
                BgMsg::Activated(status) => {
                    self.busy = false;
                    self.refresh_user();
                    self.status = status;
                }
                BgMsg::FontsChanged => {
                    self.reconcile_activations();
                    self.refresh_user();
                }
            }
        }
    }

    fn selected_row(&self) -> Option<usize> {
        let fam = *self.family_by_id.get(&self.selected_family?)?;
        if let Some(face) = self.selected_face.and_then(|id| self.face_by_id.get(&id)) {
            if let Some(i) = self.rows.iter().position(|r| *r == Row::Face(*face)) {
                return Some(i);
            }
        }
        self.rows.iter().position(|r| *r == Row::Family(fam))
    }

    /// Makes one family the selection, as a plain click does.
    pub(crate) fn select_family(&mut self, family: u32) {
        let id = self.snap.families[family as usize].id;
        self.selection.clear();
        self.selection.insert(id);
        self.anchor = Some(id);
        self.selected_family = Some(id);
        self.selected_face = None;
    }

    /// Click on a family with the modifier keys of a file manager.
    fn click_family(&mut self, family: u32, ctrl: bool, shift: bool) {
        let id = self.snap.families[family as usize].id;
        if shift {
            let order = &self.outcome.families;
            let pos = |id: i64| self.family_by_id.get(&id).and_then(|f| order.iter().position(|x| x == f));
            if let (Some(a), Some(b)) = (self.anchor.and_then(pos), pos(id)) {
                if !ctrl {
                    self.selection.clear();
                }
                for f in &order[a.min(b)..=a.max(b)] {
                    self.selection.insert(self.snap.families[*f as usize].id);
                }
            }
        } else if ctrl {
            if !self.selection.remove(&id) {
                self.selection.insert(id);
            }
            self.anchor = Some(id);
        } else {
            self.selection.clear();
            self.selection.insert(id);
            self.anchor = Some(id);
        }
        self.selected_family = Some(id);
        self.selected_face = None;
        let name = self.snap.families[family as usize].name.to_string();
        let _ = user::touch_recent(&self.db, &name);
    }

    fn select_row(&mut self, row: usize) {
        match self.rows.get(row).copied() {
            Some(Row::Family(f)) => self.select_family(f),
            Some(Row::Face(a)) => {
                let face = &self.snap.faces[a as usize];
                let fam = face.family;
                let id = face.face_id;
                self.select_family(fam);
                self.selected_face = Some(id);
            }
            None => {}
        }
        self.reveal_selection = true;
    }

    fn toggle_expand(&mut self, family: u32) {
        let id = self.snap.families[family as usize].id;
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        self.rebuild_rows();
    }

    pub(crate) fn toggle_pin(&mut self, face_id: i64) {
        if let Some(i) = self.pinned.iter().position(|p| *p == face_id) {
            self.pinned.remove(i);
        } else if self.pinned.len() < 4 {
            self.pinned.push(face_id);
        }
    }

    /// The face the detail panel and "pin" act on.
    pub(crate) fn current_face(&self) -> Option<u32> {
        if let Some(a) = self.selected_face.and_then(|id| self.face_by_id.get(&id)) {
            return Some(*a);
        }
        let fam = *self.family_by_id.get(&self.selected_family?)?;
        Some(self.rep_face[fam as usize])
    }

    /// Shift and the mouse wheel change the preview size instead of scrolling.
    fn wheel_size(&mut self, ctx: &egui::Context) {
        let turned = ctx.input_mut(|i| {
            if !i.modifiers.shift {
                return 0.0;
            }
            // With Shift held the wheel arrives as sideways scrolling.
            let d = i.smooth_scroll_delta;
            let v = if d.y != 0.0 { d.y } else { d.x };
            if v != 0.0 {
                i.smooth_scroll_delta = Vec2::ZERO;
            }
            v
        });
        if turned != 0.0 {
            // One notch of the wheel is about 4 pt.
            let size = (self.size_pt + turned * 0.1).clamp(8.0, 120.0);
            if size != self.size_pt {
                self.size_pt = size;
                self.save_setting("size_pt", &format!("{:.0}", self.size_pt));
            }
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() || self.dialogs.any_open() {
            return;
        }
        let pressed = |k: K| ctx.input(|i| i.key_pressed(k));
        let ctrl = ctx.input(|i| i.modifiers.command);
        if ctrl && pressed(K::A) {
            self.selection = self.outcome.families.iter().map(|f| self.snap.families[*f as usize].id).collect();
            return;
        }
        if self.dialogs.palette {
            // The palette owns the number keys.
            for (n, key) in [K::Num1, K::Num2, K::Num3, K::Num4, K::Num5, K::Num6, K::Num7, K::Num8, K::Num9, K::Num0]
                .into_iter()
                .enumerate()
            {
                if pressed(key) {
                    self.palette_key(n);
                }
            }
        }
        if !self.dialogs.palette && !ctrl {
            // 1 to 5 rate the selected families, 0 removes the rating.
            for (n, key) in [K::Num0, K::Num1, K::Num2, K::Num3, K::Num4, K::Num5].into_iter().enumerate() {
                if pressed(key) {
                    self.rate_selection(if n == 0 { None } else { Some(n as u8) });
                }
            }
        }
        if pressed(K::T) {
            self.dialogs.palette = !self.dialogs.palette;
        }
        if pressed(K::F) {
            self.toggle_favorite();
        }
        if pressed(K::Delete) && !self.selection.is_empty() {
            // Delete takes the selected families out of the open list. It
            // never touches font files.
            match self.current_list() {
                Some(list) => {
                    self.remove_selection_from_list(list);
                    // The removed families are gone from this view.
                    self.selection.clear();
                    self.selected_family = None;
                }
                None => self.status = "Open a list or project to remove fonts from it. Font files are never deleted.".into(),
            }
        }
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let cur = self.selected_row();
        let page = (self.visible.len().max(2) - 1) as isize;
        let cols = if self.view == View::Grid { self.grid_cols.max(1) as isize } else { 1 };
        let mut step: Option<isize> = None;
        if pressed(K::ArrowDown) {
            step = Some(cols);
        } else if pressed(K::ArrowUp) {
            step = Some(-cols);
        } else if pressed(K::PageDown) {
            step = Some(page * cols);
        } else if pressed(K::PageUp) {
            step = Some(-page * cols);
        } else if self.view == View::Grid && pressed(K::ArrowRight) {
            step = Some(1);
        } else if self.view == View::Grid && pressed(K::ArrowLeft) {
            step = Some(-1);
        }
        if self.view == View::Grid {
            // The grid shows families only.
            let fams = self.outcome.families.len() as isize;
            if fams == 0 {
                return;
            }
            let cur = self
                .selected_family
                .and_then(|id| self.family_by_id.get(&id))
                .and_then(|f| self.outcome.families.iter().position(|x| x == f))
                .map(|i| i as isize);
            let target = if pressed(K::Home) {
                Some(0)
            } else if pressed(K::End) {
                Some(fams - 1)
            } else {
                step.map(|s| cur.map_or(0, |c| (c + s).clamp(0, fams - 1)))
            };
            if let Some(t) = target {
                let fam = self.outcome.families[t as usize];
                self.select_family(fam);
                self.reveal_selection = true;
            }
        } else {
            let target = if pressed(K::Home) {
                Some(0)
            } else if pressed(K::End) {
                Some(n as isize - 1)
            } else {
                step.map(|s| cur.map_or(0, |c| (c as isize + s).clamp(0, n as isize - 1)))
            };
            if let Some(t) = target {
                self.select_row(t as usize);
            }
            if let Some(Row::Family(f)) = cur.and_then(|c| self.rows.get(c).copied()) {
                let open = self.expanded.contains(&self.snap.families[f as usize].id);
                if pressed(K::Enter) || (pressed(K::ArrowRight) && !open) || (pressed(K::ArrowLeft) && open) {
                    self.toggle_expand(f);
                }
            }
        }
        if pressed(K::P) {
            if let Some(a) = self.current_face() {
                self.toggle_pin(self.snap.faces[a as usize].face_id);
            }
        }
        if pressed(K::Escape) {
            self.selected_family = None;
            self.selected_face = None;
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            if ui
                .add(egui::TextEdit::singleline(&mut self.filter.text).hint_text("Search").desired_width(170.0))
                .on_hover_text("Family, style, foundry, designer or tag")
                .changed()
            {
                self.refilter();
            }
            ui.separator();
            let view = self.view;
            ui.selectable_value(&mut self.view, View::List, "List");
            ui.selectable_value(&mut self.view, View::Grid, "Grid");
            if self.view != view {
                self.save_setting("view", if self.view == View::Grid { "grid" } else { "list" });
            }
            let sort = self.sort;
            egui::ComboBox::from_id_salt("sort")
                .selected_text(format!("Sort: {}", self.sort.label()))
                .show_ui(ui, |ui| {
                    for s in Sort::ALL {
                        ui.selectable_value(&mut self.sort, s, s.label());
                    }
                });
            if self.sort != sort {
                self.refilter();
            }
            ui.separator();

            let before = self.preset.clone();
            egui::ComboBox::from_id_salt("preset").selected_text(self.preset.label()).show_ui(ui, |ui| {
                for p in [
                    Preset::Pangram,
                    Preset::Alphabet,
                    Preset::Numerals,
                    Preset::FontName,
                    Preset::Paragraph,
                    Preset::Language,
                ] {
                    let label = p.label();
                    ui.selectable_value(&mut self.preset, p, label);
                }
                if !self.custom_presets.is_empty() {
                    ui.separator();
                }
                let mut picked = None;
                for (i, text) in self.custom_presets.iter().enumerate() {
                    let short: String = text.chars().take(40).collect();
                    if ui.selectable_label(false, short).clicked() {
                        picked = Some(i);
                    }
                }
                if let Some(i) = picked {
                    self.text = self.custom_presets[i].clone();
                    self.preset = Preset::Custom;
                }
            });
            if self.preset != before {
                match self.preset {
                    Preset::Pangram => self.text = self.default_text.clone(),
                    Preset::Alphabet => self.text = ALPHABET.into(),
                    Preset::Numerals => self.text = NUMERALS.into(),
                    Preset::Paragraph => self.text = PARAGRAPH.into(),
                    Preset::FontName | Preset::Language | Preset::Custom => {}
                }
            }
            let fixed = matches!(self.preset, Preset::FontName | Preset::Language);
            let edit = ui.add_enabled(
                !fixed,
                egui::TextEdit::singleline(&mut self.text).hint_text("Preview text").desired_width(260.0),
            );
            if edit.changed() {
                self.preset = Preset::Custom;
            }
            let can_save = self.preset == Preset::Custom
                && !self.text.trim().is_empty()
                && !self.custom_presets.contains(&self.text);
            if ui
                .add_enabled(can_save, egui::Button::new("Save preset"))
                .on_hover_text("Keep this text in the preset list")
                .clicked()
            {
                self.custom_presets.push(self.text.clone());
                let _ = std::fs::write(self.data_dir.join("presets.txt"), self.custom_presets.join("\n"));
            }
            ui.separator();
            if ui
                .add(egui::Slider::new(&mut self.size_pt, 8.0..=120.0).suffix(" pt").fixed_decimals(0))
                .drag_stopped()
            {
                self.save_setting("size_pt", &format!("{:.0}", self.size_pt));
            }
            ui.color_edit_button_srgba(&mut self.fg).on_hover_text("Text color");
            ui.color_edit_button_srgba(&mut self.bg).on_hover_text("Background color");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                ui.menu_button("Menu", |ui| self.main_menu(ui));
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(format!(
                "{} of {} families",
                self.outcome.families.len(),
                self.index.fam.iter().filter(|f| f.styles > 0).count()
            ));
            if self.selection.len() > 1 {
                ui.separator();
                ui.label(format!("{} selected", self.selection.len()));
            }
            if !self.status.is_empty() {
                ui.separator();
                ui.add(egui::Label::new(&self.status).truncate());
            }
            if self.scanning || self.busy {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                ui.weak(format!(
                    "filter {:.1} ms · frame {:.1} ms · {} lines, {:.0} MB · {} thumbnails",
                    self.filter_ms,
                    self.frame_ms,
                    self.previews.cached_lines(),
                    self.previews.cached_bytes() as f64 / 1_048_576.0,
                    self.thumbs.len()
                ));
            });
        });
    }

    fn compare_strip(&mut self, ui: &mut egui::Ui) {
        let snap = self.snap.clone();
        let px = self.px();
        let line_h = line_height_px(px) as f32 / self.ppp;
        let none: Arc<str> = Arc::from("");
        let mut unpin = None;
        ui.add_space(2.0);
        for face_id in self.pinned.clone() {
            let Some(&a) = self.face_by_id.get(&face_id) else { continue };
            let face = &snap.faces[a as usize];
            ui.horizontal(|ui| {
                if ui.small_button("×").on_hover_text("Remove from compare").clicked() {
                    unpin = Some(face_id);
                }
                ui.add_sized(
                    [170.0, 18.0],
                    egui::Label::new(format!("{} {}", snap.family(face).name, face.style)).truncate(),
                );
                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), line_h), Sense::hover());
                let key = self.key(a, px, self.text_for(a), &none);
                if let Some(s) = self.line(&key) {
                    self.paint_line(ui, rect.min, rect, &s);
                }
            });
        }
        if let Some(id) = unpin {
            self.toggle_pin(id);
        }
    }

    fn badges(&self, family: u32, face: u32, missing: bool) -> String {
        let f = &self.snap.faces[face as usize];
        let mut parts: Vec<&str> = Vec::new();
        if missing {
            parts.push("missing glyphs");
        }
        if self.index.fam.get(family as usize).is_some_and(|a| a.active) {
            parts.push("active");
        }
        if f.flags & FLAG_VARIABLE != 0 {
            parts.push("variable");
        }
        if f.flags & FLAG_COLOR != 0 {
            parts.push("color");
        }
        if f.flags & FLAG_MONOSPACE != 0 {
            parts.push("monospaced");
        }
        if self.pinned.contains(&f.face_id) {
            parts.push("pinned");
        }
        parts.push(LICENSE_SHORT[self.fam_license.get(family as usize).copied().unwrap_or(0) as usize]);
        parts.join(" · ")
    }

    fn list_view(&mut self, ui: &mut egui::Ui) {
        let snap = self.snap.clone();
        let row_h = self.row_height();
        let px = self.px();
        let none: Arc<str> = Arc::from("");
        let weak = self.weak();
        let strong = mix(self.bg, self.fg, 0.85);
        let sel_row = self.selected_row();
        self.list_height = ui.available_height();

        if std::mem::take(&mut self.reveal_selection) {
            if let Some(r) = sel_row {
                if r < self.visible.start + 1 {
                    self.force_offset = Some(r as f32 * row_h);
                } else if r >= self.visible.end + self.visible.len().max(1) {
                    // A jump of more than a page: show the row near the top,
                    // with what follows it, not at the bottom edge.
                    self.force_offset = Some(r.saturating_sub(2) as f32 * row_h);
                } else if r + 1 >= self.visible.end {
                    self.force_offset = Some(((r + 1) as f32 * row_h - self.list_height).max(0.0));
                }
            }
        }

        // (row, toggle, ctrl, shift)
        let mut clicked: Option<(usize, bool, bool, bool)> = None;
        let mut context: Option<usize> = None;
        let mut visible = 0..0;
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical().id_salt("list").auto_shrink(false);
        if let Some(off) = self.force_offset.take() {
            area = area.vertical_scroll_offset(off);
        }
        let rows = self.rows.clone();
        if rows.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(if self.index.fam.is_empty() {
                    "No fonts yet. Add a folder under Menu → Settings."
                } else {
                    "No font matches the filter."
                });
            });
        }
        let mut heart: Option<u32> = None;
        area.show_rows(ui, row_h, rows.len(), |ui, range| {
            visible = range.clone();
            for r in range {
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click_and_drag());
                let (family, face, indent, label, has_children, open) = match rows[r] {
                    Row::Family(f) => {
                        let fam = &snap.families[f as usize];
                        let n = self.style_count[f as usize];
                        let label =
                            if n > 1 { format!("{}  ·  {} styles", fam.name, n) } else { fam.name.to_string() };
                        (f, self.rep_face[f as usize], 26.0, label, n > 1, self.expanded.contains(&fam.id))
                    }
                    Row::Face(a) => {
                        let face = &snap.faces[a as usize];
                        (face.family, a, 46.0, face.style.to_string(), false, false)
                    }
                };
                let fam_id = snap.families[family as usize].id;
                let in_selection = self.selection.contains(&fam_id) && matches!(rows[r], Row::Family(_));
                // The row is painted, not built from widgets: tell screen readers what it is.
                let spoken = match rows[r] {
                    Row::Family(_) => label.replace("  ·  ", ", "),
                    Row::Face(_) => format!("{} {}", snap.families[family as usize].name, label),
                };
                resp.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::ListItem, true, sel_row == Some(r) || in_selection, &spoken)
                });
                if sel_row == Some(r) {
                    ui.painter().rect_filled(rect, 0.0, mix(self.bg, self.fg, 0.12));
                } else if in_selection {
                    ui.painter().rect_filled(rect, 0.0, mix(self.bg, self.fg, 0.08));
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 0.0, mix(self.bg, self.fg, 0.04));
                }
                if has_children {
                    let c = rect.left_top() + Vec2::new(14.0, 11.0);
                    let pts = if open {
                        vec![c + Vec2::new(-4.0, -2.5), c + Vec2::new(4.0, -2.5), c + Vec2::new(0.0, 3.5)]
                    } else {
                        vec![c + Vec2::new(-2.5, -4.0), c + Vec2::new(3.5, 0.0), c + Vec2::new(-2.5, 4.0)]
                    };
                    ui.painter().add(egui::Shape::convex_polygon(pts, weak, egui::Stroke::NONE));
                }
                let name_rect = ui.painter().text(
                    rect.left_top() + Vec2::new(indent, 4.0),
                    Align2::LEFT_TOP,
                    label,
                    FontId::proportional(12.0),
                    if matches!(rows[r], Row::Family(_)) { strong } else { weak },
                );
                // A heart after the family's name: click it to favorite.
                let mut heart_clicked = false;
                if matches!(rows[r], Row::Family(_)) {
                    let fav = self.is_favorite(family);
                    let hr = Rect::from_center_size(Pos2::new(name_rect.right() + 14.0, name_rect.center().y + 0.5), Vec2::splat(18.0));
                    let hresp = ui
                        .interact(hr, ui.scope_id().with(("heart", family)), Sense::click())
                        .on_hover_text(if fav { "Remove from favorites" } else { "Add to favorites" });
                    hresp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, fav, "Favorite"));
                    let color = if fav || hresp.hovered() { HEART } else { weak };
                    paint_heart(ui.painter(), hr.center(), 12.0, fav, color);
                    if hresp.clicked() {
                        heart_clicked = true;
                        heart = Some(family);
                    }
                    let stars = self.index.fam.get(family as usize).map_or(0, |a| a.rating) as usize;
                    if stars > 0 {
                        ui.painter().text(
                            Pos2::new(hr.right() + 4.0, name_rect.top()),
                            Align2::LEFT_TOP,
                            "★".repeat(stars),
                            FontId::proportional(12.0),
                            STAR,
                        );
                    }
                }
                let key = self.key(face, px, self.text_for(face), &none);
                let shown = self.line(&key);
                if let Some(s) = &shown {
                    self.paint_line(ui, rect.left_top() + Vec2::new(indent, 20.0), rect, s);
                }
                let missing = shown.is_some_and(|s| s.fresh && s.missing > 0 && s.missing != crate::preview::UNREADABLE);
                let badges = self.badges(family, face, missing);
                ui.painter().text(
                    rect.right_top() + Vec2::new(-12.0, 4.0),
                    Align2::RIGHT_TOP,
                    badges,
                    FontId::proportional(11.0),
                    weak,
                );
                if resp.drag_started() {
                    if !self.selection.contains(&fam_id) {
                        self.select_family(family);
                    }
                    resp.dnd_set_drag_payload(DragFonts);
                }
                if resp.secondary_clicked() {
                    context = Some(r);
                }
                resp.context_menu(|ui| self.font_menu(ui));
                let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
                if heart_clicked {
                    // The heart took the click.
                } else if resp.double_clicked() {
                    clicked = Some((r, true, false, false));
                } else if resp.clicked() {
                    let on_arrow = resp.interact_pointer_pos().is_some_and(|p| p.x < rect.left() + 24.0);
                    clicked = Some((r, has_children && on_arrow, ctrl, shift));
                }
            }
        });

        if let Some(f) = heart {
            self.toggle_favorite_family(f);
        }
        // One screen ahead in the scroll direction, so rows arrive drawn.
        let n = visible.len().max(1);
        let ahead: Vec<usize> = if self.scroll_down {
            (visible.end..(visible.end + n).min(rows.len())).collect()
        } else {
            (visible.start.saturating_sub(n)..visible.start).rev().collect()
        };
        for r in ahead {
            let face = match rows[r] {
                Row::Family(f) => self.rep_face[f as usize],
                Row::Face(a) => a,
            };
            let key = self.key(face, px, self.text_for(face), &none);
            let f = &snap.faces[face as usize];
            self.previews.get(&key, snap.path(f), f.face_index);
        }

        self.scroll_down = visible.start >= self.last_first_row;
        self.last_first_row = visible.start;
        self.visible = visible;

        if let Some(r) = context {
            // A right-click on a row outside the selection selects it first.
            let fam = match rows[r] {
                Row::Family(f) => f,
                Row::Face(a) => snap.faces[a as usize].family,
            };
            if !self.selection.contains(&snap.families[fam as usize].id) {
                self.select_row(r);
                self.reveal_selection = false;
            }
        }
        if let Some((r, toggle, ctrl, shift)) = clicked {
            match rows[r] {
                Row::Family(f) if ctrl || shift => self.click_family(f, ctrl, shift),
                Row::Family(f) => {
                    self.click_family(f, false, false);
                    if toggle {
                        self.toggle_expand(f);
                    }
                }
                Row::Face(_) => {
                    self.select_row(r);
                    self.reveal_selection = false;
                }
            }
        }
    }

    fn grid_view(&mut self, ui: &mut egui::Ui) {
        let snap = self.snap.clone();
        let px = self.px_for(self.size_pt.min(44.0));
        let line_h = line_height_px(px) as f32 / self.ppp;
        let card_h = line_h + 34.0;
        let gap = 8.0;
        let width = ui.available_width() - 12.0;
        let cols = ((width + gap) / (280.0 + gap)).floor().max(1.0) as usize;
        let card_w = (width - gap * (cols - 1) as f32) / cols as f32;
        self.grid_cols = cols;
        let fams = self.outcome.families.clone();
        let n_rows = fams.len().div_ceil(cols);
        let none: Arc<str> = Arc::from("");
        let weak = self.weak();
        let strong = mix(self.bg, self.fg, 0.85);
        let card_bg = mix(self.bg, self.fg, 0.05);
        let sel = self.selected_family.and_then(|id| self.family_by_id.get(&id)).copied();
        let row_h = card_h + gap;
        self.list_height = ui.available_height();

        if std::mem::take(&mut self.reveal_selection) {
            if let Some(i) = sel.and_then(|s| fams.iter().position(|f| *f == s)) {
                let r = i / cols;
                if r < self.visible.start + 1 {
                    self.force_offset = Some(r as f32 * row_h);
                } else if r + 1 >= self.visible.end {
                    self.force_offset = Some(((r + 1) as f32 * row_h - self.list_height).max(0.0));
                }
            }
        }

        let mut clicked = None;
        let mut context = None;
        let mut heart: Option<u32> = None;
        let mut visible = 0..0;
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical().id_salt("grid").auto_shrink(false);
        if let Some(off) = self.force_offset.take() {
            area = area.vertical_scroll_offset(off);
        }
        area.show_rows(ui, row_h, n_rows, |ui, range| {
            visible = range.clone();
            for r in range {
                let (row_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
                for c in 0..cols {
                    let Some(&f) = fams.get(r * cols + c) else { break };
                    let min = row_rect.left_top() + Vec2::new(6.0 + c as f32 * (card_w + gap), gap / 2.0);
                    let rect = Rect::from_min_size(min, Vec2::new(card_w, card_h));
                    let resp = ui.interact(rect, ui.scope_id().with(("card", f)), Sense::click_and_drag());
                    let fam = &snap.families[f as usize];
                    resp.widget_info(|| {
                        let on = sel == Some(f) || self.selection.contains(&fam.id);
                        egui::WidgetInfo::selected(egui::Role::ListItem, true, on, &*fam.name)
                    });
                    let fill = if sel == Some(f) {
                        mix(self.bg, self.fg, 0.16)
                    } else if self.selection.contains(&fam.id) {
                        mix(self.bg, self.fg, 0.12)
                    } else if resp.hovered() {
                        mix(self.bg, self.fg, 0.09)
                    } else {
                        card_bg
                    };
                    ui.painter().rect_filled(rect, 4.0, fill);
                    let face = self.rep_face[f as usize];
                    let key = self.key(face, px, self.text_for(face), &none);
                    if let Some(s) = self.line(&key) {
                        let inner = rect.shrink2(Vec2::new(10.0, 0.0));
                        self.paint_line(ui, rect.left_top() + Vec2::new(10.0, 6.0), inner, &s);
                    }
                    let n = self.style_count[f as usize];
                    let name_rect = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).text(
                        rect.left_bottom() + Vec2::new(10.0, -8.0),
                        Align2::LEFT_BOTTOM,
                        &*fam.name,
                        FontId::proportional(12.0),
                        strong,
                    );
                    let fav = self.is_favorite(f);
                    let hr = Rect::from_center_size(Pos2::new(name_rect.right() + 14.0, name_rect.center().y + 0.5), Vec2::splat(18.0));
                    let hresp = ui
                        .interact(hr, ui.scope_id().with(("heart", f)), Sense::click())
                        .on_hover_text(if fav { "Remove from favorites" } else { "Add to favorites" });
                    hresp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, fav, "Favorite"));
                    paint_heart(ui.painter(), hr.center(), 12.0, fav, if fav || hresp.hovered() { HEART } else { weak });
                    let heart_clicked = hresp.clicked();
                    if heart_clicked {
                        heart = Some(f);
                    }
                    let mut corner = Vec::new();
                    if self.index.fam.get(f as usize).is_some_and(|a| a.active) {
                        corner.push("active".to_string());
                    }
                    let stars = self.index.fam.get(f as usize).map_or(0, |a| a.rating) as usize;
                    if stars > 0 {
                        corner.push("★".repeat(stars));
                    }
                    if n > 1 {
                        corner.push(format!("{n} styles"));
                    }
                    corner.push(LICENSE_SHORT[self.fam_license[f as usize] as usize].to_string());
                    ui.painter().text(
                        rect.right_bottom() + Vec2::new(-10.0, -8.0),
                        Align2::RIGHT_BOTTOM,
                        corner.join(" · "),
                        FontId::proportional(11.0),
                        weak,
                    );
                    if resp.drag_started() {
                        if !self.selection.contains(&fam.id) {
                            self.select_family(f);
                        }
                        resp.dnd_set_drag_payload(DragFonts);
                    }
                    if resp.secondary_clicked() {
                        context = Some(f);
                    }
                    resp.context_menu(|ui| self.font_menu(ui));
                    if resp.clicked() && !heart_clicked {
                        clicked = Some(f);
                    }
                }
            }
        });
        self.scroll_down = visible.start >= self.last_first_row;
        self.last_first_row = visible.start;
        self.visible = visible;
        if let Some(f) = context {
            if !self.selection.contains(&snap.families[f as usize].id) {
                self.select_family(f);
            }
        }
        if let Some(f) = clicked {
            let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
            self.click_family(f, ctrl, shift);
        }
        if let Some(f) = heart {
            self.toggle_favorite_family(f);
        }
    }

    // Used by the benchmark to drive the list.
    pub(crate) fn bench_scroll_to(&mut self, rows: f64) {
        self.force_offset = Some((rows as f32) * self.row_height());
    }

    pub(crate) fn bench_rows(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn bench_expand_all(&mut self) {
        self.expanded = self.snap.families.iter().map(|f| f.id).collect();
        self.rebuild_rows();
    }

    pub(crate) fn bench_type(&mut self, c: char) {
        self.text.push(c);
        self.preset = Preset::Custom;
    }

    pub(crate) fn first_frame_ms(&self) -> Option<f64> {
        self.first_frame_ms
    }

    pub(crate) fn visible_rows(&self) -> usize {
        self.visible.len()
    }

    pub(crate) fn is_scanning(&self) -> bool {
        self.scanning
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(mut script) = self.script.take() {
            let ready = self.all_ready && !self.scanning;
            if script.feed(ctx, raw, ready) {
                self.script = Some(script);
            } else {
                for e in &script.errors {
                    eprintln!("{e}");
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        self.frame_no += 1;
        if self.first_frame_ms.is_none() {
            self.first_frame_ms = Some(self.t0.elapsed().as_secs_f64() * 1e3);
        }
        if let Some(prev) = self.last_frame.replace(now) {
            self.frame_ms = now.duration_since(prev).as_secs_f32() * 1e3;
        }
        self.ppp = ctx.pixels_per_point();

        self.poll_background();
        self.thumbs.poll();
        self.previews.begin_frame(&ctx);
        self.was_ready = self.all_ready;
        self.all_ready = true;

        if let Some(mut b) = self.bench.take() {
            if b.tick(self, &ctx) {
                self.bench = Some(b);
            }
        }
        self.keyboard(&ctx);
        self.wheel_size(&ctx);

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(3.0);
            self.toolbar(ui);
            ui.add_space(3.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        if !self.pinned.is_empty() {
            egui::Panel::bottom("compare")
                .frame(egui::Frame::new().fill(self.bg).inner_margin(6.0))
                .show(ui, |ui| self.compare_strip(ui));
        }
        egui::Panel::left("side")
            .resizable(true)
            .default_size(250.0)
            .min_size(190.0)
            .show(ui, |ui| self.side_panel(ui));
        if self.selected_family.is_some() {
            egui::Panel::right("detail")
                .resizable(true)
                .default_size(430.0)
                .min_size(320.0)
                .frame(egui::Frame::new().fill(mix(self.bg, self.fg, 0.03)).inner_margin(10.0))
                .show(ui, |ui| self.detail_panel(ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.bg)).show(ui, |ui| match self.view {
            View::List => self.list_view(ui),
            View::Grid => self.grid_view(ui),
        });
        self.show_dialogs(&ctx);

        self.previews.end_frame();

        if let Some(shot) = &mut self.shot {
            if shot.tick(&ctx, self.all_ready && !self.scanning) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if self.bench.is_some() || self.shot.is_some() || self.script.is_some() || !self.all_ready {
            ctx.request_repaint();
        }
        self.ui_ms = now.elapsed().as_secs_f32() * 1e3;
    }
}

/// Color of rating stars.
pub(crate) const STAR: Color32 = Color32::from_rgb(214, 150, 20);

/// Color of a filled heart.
pub(crate) const HEART: Color32 = Color32::from_rgb(226, 61, 88);

/// Draws a heart `size` points wide around `center`: filled, or as an outline.
pub(crate) fn paint_heart(painter: &egui::Painter, center: Pos2, size: f32, filled: bool, color: Color32) {
    const N: usize = 36;
    let k = size / 32.0;
    let pts: Vec<Pos2> = (0..N)
        .map(|i| {
            let t = i as f32 / N as f32 * std::f32::consts::TAU;
            let x = 16.0 * t.sin().powi(3);
            let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
            Pos2::new(center.x + x * k, center.y - (y + 2.25) * k)
        })
        .collect();
    if filled {
        // The shape is not convex; a fan around a point inside it fills it.
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(Pos2::new(center.x, center.y - 2.25 * k), color);
        for p in &pts {
            mesh.colored_vertex(*p, color);
        }
        for i in 0..N as u32 {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % N as u32);
        }
        painter.add(egui::Shape::mesh(mesh));
        painter.add(egui::Shape::closed_line(pts, egui::Stroke::new(1.0, color)));
    } else {
        painter.add(egui::Shape::closed_line(pts, egui::Stroke::new(1.2, color)));
    }
}

/// The interface library's colors with the low-contrast ones replaced, so
/// every text in the panels reaches 4.5 to 1 against its ground (the test
/// below checks it).
pub(crate) fn panel_visuals(dark: bool) -> egui::Visuals {
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    if dark {
        v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(200);
        v.weak_text_color = Some(Color32::from_gray(142));
        v.error_fg_color = Color32::from_rgb(255, 96, 96);
    } else {
        v.weak_text_color = Some(Color32::from_gray(104));
        v.hyperlink_color = Color32::from_rgb(0, 98, 196);
        v.warn_fg_color = Color32::from_rgb(170, 68, 0);
        v.error_fg_color = Color32::from_rgb(196, 0, 0);
    }
    v
}

/// Contrast ratio of two opaque colors as WCAG 2 defines it.
#[cfg(test)]
fn contrast(a: Color32, b: Color32) -> f32 {
    fn lum(c: Color32) -> f32 {
        let f = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_text_has_enough_contrast() {
        for (name, v) in [("dark", panel_visuals(true)), ("light", panel_visuals(false))] {
            let panel = v.panel_fill;
            let over = |c: Color32| -> Color32 {
                // Colors with transparency are laid over the panel first.
                let a = c.a() as f32 / 255.0;
                let m = |x: u8, p: u8| (x as f32 + p as f32 * (1.0 - a)).round().min(255.0) as u8;
                Color32::from_rgb(m(c.r(), panel.r()), m(c.g(), panel.g()), m(c.b(), panel.b()))
            };
            let rows = [
                ("text on panel", v.text_color(), panel),
                ("weak text on panel", over(v.weak_text_color()), panel),
                ("button text on button", v.widgets.inactive.fg_stroke.color, over(v.widgets.inactive.weak_bg_fill)),
                ("hovered button", v.widgets.hovered.fg_stroke.color, over(v.widgets.hovered.weak_bg_fill)),
                ("selected text on selection", v.selection.stroke.color, over(v.selection.bg_fill)),
                ("link on panel", v.hyperlink_color, panel),
                ("warning on panel", v.warn_fg_color, panel),
                ("text in text field", v.text_color(), v.extreme_bg_color),
                ("weak text in text field", over(v.weak_text_color()), v.extreme_bg_color),
                ("error on panel", v.error_fg_color, panel),
            ];
            for (what, fg, bg) in rows {
                let ratio = contrast(fg, bg);
                println!("{name:5} {what:28} {ratio:.1}:1");
                assert!(ratio >= 4.5, "{name}: {what} has only {ratio:.1}:1");
            }
        }
    }
}
