//! The detail panel for the selected family: actions, styles, tags,
//! license, variable axes, OpenType features, a waterfall of sizes, a
//! paragraph, the glyph grid, metadata and file locations.

use std::collections::BTreeMap;
use std::sync::Arc;

use eframe::egui::{self, Align2, FontId, Rect, Sense, Vec2};
use typothek_core::db::FaceDetails;
use typothek_core::facets::CLASS_NAMES;
use typothek_core::license;
use typothek_core::user;

use crate::app::{mix, App, PARAGRAPH};
use crate::preview::line_height_px;

const WATERFALL_PT: [f32; 8] = [12.0, 16.0, 20.0, 24.0, 32.0, 48.0, 64.0, 96.0];

pub struct DetailState {
    face_id: Option<i64>,
    /// User data changed: read the license and tags again.
    pub stale: bool,
    details: Option<FaceDetails>,
    locations: Vec<String>,
    /// Detected license: class key, origin, confidence.
    license: (String, String, f32),
    /// Current value per axis, in the order of `details.axes`.
    axis: Vec<f32>,
    /// Features switched on (true) or off (false); absent = font default.
    feats: BTreeMap<String, bool>,
    glyph_query: String,
    /// Code points found for `hits_for`.
    hits: Vec<u32>,
    hits_for: String,
    /// Running total of code points before each coverage range.
    cp_before: Vec<u32>,
    cp_total: u32,
    /// Line height of the paragraph, as a multiple of the size.
    leading: f32,
    /// 0 file, 1 folder, 2 foundry.
    license_scope: usize,
}

impl Default for DetailState {
    fn default() -> Self {
        DetailState {
            face_id: None,
            stale: false,
            details: None,
            locations: Vec::new(),
            license: ("unknown".into(), String::new(), 0.0),
            axis: Vec::new(),
            feats: BTreeMap::new(),
            glyph_query: String::new(),
            hits: Vec::new(),
            hits_for: "\u{0}".into(),
            cp_before: Vec::new(),
            cp_total: 0,
            leading: 1.4,
            license_scope: 0,
        }
    }
}

impl DetailState {
    fn load(&mut self, db: &typothek_core::db::Db, face_id: i64, file_id: i64) {
        self.face_id = Some(face_id);
        self.stale = false;
        self.details = db.face_details(face_id).ok().flatten();
        self.locations = db.file_locations(file_id).unwrap_or_default();
        self.license = db.file_license(file_id).unwrap_or(("unknown".into(), String::new(), 0.0));
        self.feats.clear();
        self.axis = self.details.as_ref().map(|d| d.axes.iter().map(|a| a.default).collect()).unwrap_or_default();
        self.cp_before.clear();
        self.cp_total = 0;
        self.hits_for = "\u{0}".into();
        if let Some(d) = &self.details {
            for (a, b) in &d.coverage {
                self.cp_before.push(self.cp_total);
                self.cp_total += b - a + 1;
            }
        }
    }

    /// Settings string for the preview renderer.
    fn opts(&self) -> Arc<str> {
        let mut parts = Vec::new();
        if let Some(d) = &self.details {
            for (axis, value) in d.axes.iter().zip(&self.axis) {
                if (value - axis.default).abs() > 0.01 {
                    parts.push(format!("{}={:.1}", axis.tag, value));
                }
            }
        }
        for (tag, on) in &self.feats {
            parts.push(format!("{}{}", if *on { '+' } else { '-' }, tag));
        }
        Arc::from(parts.join(";"))
    }

    /// The n-th supported code point.
    fn codepoint(&self, n: u32) -> Option<u32> {
        let d = self.details.as_ref()?;
        let i = self.cp_before.partition_point(|before| *before <= n).checked_sub(1)?;
        Some(d.coverage[i].0 + (n - self.cp_before[i]))
    }

    fn supports(&self, cp: u32) -> bool {
        self.details.as_ref().is_some_and(|d| d.coverage.iter().any(|(a, b)| *a <= cp && cp <= *b))
    }

    /// Runs the glyph search: `U+0041`, a Unicode name ("arrow"), or the
    /// characters themselves. Returns how many asked-for characters the font
    /// lacks.
    fn search(&mut self) -> usize {
        let q = self.glyph_query.trim().to_string();
        if q == self.hits_for {
            return 0;
        }
        self.hits_for = q.clone();
        self.hits.clear();
        if q.is_empty() {
            return 0;
        }
        let hex = q.strip_prefix("U+").or_else(|| q.strip_prefix("u+")).or_else(|| q.strip_prefix("0x"));
        if let Some(cp) = hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
            if self.supports(cp) {
                self.hits.push(cp);
            }
            return 1 - self.hits.len();
        }
        // Two letters or more are a name search; a single one is itself.
        if q.chars().count() >= 3 && q.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-') {
            let needle = q.to_uppercase();
            for n in 0..self.cp_total.min(200_000) {
                let Some(ch) = self.codepoint(n).and_then(char::from_u32) else { continue };
                if unicode_names2::name(ch).is_some_and(|name| name.to_string().contains(&needle)) {
                    self.hits.push(ch as u32);
                    if self.hits.len() >= 2000 {
                        break;
                    }
                }
            }
            if !self.hits.is_empty() {
                return 0;
            }
        }
        let wanted: Vec<u32> = q.chars().filter(|c| !c.is_whitespace()).map(|c| c as u32).collect();
        self.hits = wanted.iter().copied().filter(|cp| self.supports(*cp)).collect();
        wanted.len() - self.hits.len()
    }
}

fn embedding(fs_type: u16) -> String {
    let mut parts = Vec::new();
    match fs_type & 0x000E {
        0 => parts.push("Installable"),
        x if x & 0x2 != 0 => parts.push("Restricted license"),
        x if x & 0x4 != 0 => parts.push("Preview and print"),
        _ => parts.push("Editable"),
    }
    if fs_type & 0x0100 != 0 {
        parts.push("no subsetting");
    }
    if fs_type & 0x0200 != 0 {
        parts.push("bitmaps only");
    }
    parts.join(", ")
}

impl App {
    pub(crate) fn detail_panel(&mut self, ui: &mut egui::Ui) {
        let snap = self.snap.clone();
        let Some(a) = self.current_face() else { return };
        let face = &snap.faces[a as usize];
        let family = snap.family(face);
        let fam_index = face.family;
        let fam_name = family.name.to_string();
        if self.detail.face_id != Some(face.face_id) || self.detail.stale {
            let same = self.detail.face_id == Some(face.face_id);
            let mut d = std::mem::take(&mut self.detail);
            let (axis, feats) = (d.axis.clone(), d.feats.clone());
            d.load(&self.db, face.face_id, face.file_id);
            if same {
                // Only user data changed: keep the sliders where they are.
                d.axis = axis;
                d.feats = feats;
            }
            self.detail = d;
        }
        let weak = self.weak();
        let none: Arc<str> = Arc::from("");

        ui.horizontal(|ui| {
            ui.heading(&fam_name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    self.selected_family = None;
                    self.selected_face = None;
                }
            });
        });
        ui.horizontal(|ui| {
            // Click a star to rate; click the current rating again to remove it.
            let rating = self.index.fam.get(fam_index as usize).map_or(0, |a| a.rating);
            ui.spacing_mut().item_spacing.x = 1.0;
            let mut set: Option<Option<u8>> = None;
            for n in 1..=5u8 {
                let on = n <= rating;
                let text = egui::RichText::new(if on { "★" } else { "☆" })
                    .size(17.0)
                    .color(if on { crate::app::STAR } else { ui.visuals().weak_text_color() });
                let star = ui
                    .add(egui::Label::new(text).sense(egui::Sense::click()))
                    .on_hover_text(format!("{n} of 5 (key {n}); 0 removes the rating"));
                if star.clicked() {
                    set = Some(if n == rating { None } else { Some(n) });
                }
            }
            if let Some(stars) = set {
                self.select_family(fam_index);
                self.rate_selection(stars);
            }
        });
        ui.horizontal_wrapped(|ui| {
            let fav = self.is_favorite(fam_index);
            let fav_button = ui.button("      Favorite").on_hover_text("F");
            let at = egui::Pos2::new(fav_button.rect.left() + 13.0, fav_button.rect.center().y + 0.5);
            let heart_color = if fav { crate::app::HEART } else { ui.visuals().text_color() };
            crate::app::paint_heart(ui.painter(), at, 11.0, fav, heart_color);
            if fav_button.clicked() {
                self.select_family(fam_index);
                self.toggle_favorite();
            }
            let windows = self.sources.iter().any(|s| s.id == face.source_id && s.kind != "folder");
            let active = self.index.fam.get(fam_index as usize).is_some_and(|x| x.active);
            if windows {
                ui.weak("Installed in Windows");
            } else if active {
                if ui.button("Deactivate").clicked() {
                    self.deactivate_families(std::slice::from_ref(&fam_name));
                }
                ui.weak("active");
            } else if ui.button("Activate").clicked() {
                self.activate_families(std::slice::from_ref(&fam_name));
            }
            let pinned = self.pinned.contains(&face.face_id);
            if ui
                .add_enabled(pinned || self.pinned.len() < 4, egui::Button::new(if pinned { "Unpin" } else { "Pin to compare" }))
                .on_hover_text("Compare up to four fonts with the same text (P)")
                .clicked()
            {
                self.toggle_pin(face.face_id);
            }
        });
        ui.separator();

        egui::ScrollArea::vertical().id_salt("detail").auto_shrink(false).show(ui, |ui| {
            // --- styles -------------------------------------------------
            let px = self.px_for(20.0);
            let line_h = line_height_px(px) as f32 / self.ppp;
            let mut pick = None;
            for i in family.faces.clone() {
                let f = &snap.faces[i];
                if f.is_duplicate() {
                    continue;
                }
                ui.horizontal(|ui| {
                    let selected = i as u32 == a;
                    if ui.add_sized([150.0, line_h], egui::Button::selectable(selected, &*f.style)).clicked() {
                        pick = Some(f.face_id);
                    }
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), line_h), Sense::hover());
                    let key = self.key(i as u32, px, self.text_for(i as u32), &none);
                    if let Some(s) = self.line(&key) {
                        self.paint_line(ui, rect.min, rect, &s);
                    }
                });
            }
            if let Some(id) = pick {
                self.selected_face = Some(id);
            }

            self.tags_block(ui, fam_index, &fam_name, a);
            self.license_block(ui, a);

            // --- variable axes and named instances -----------------------
            let axes = self.detail.details.as_ref().map(|d| d.axes.clone()).unwrap_or_default();
            if !axes.is_empty() {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.strong("Variable axes");
                    if ui.small_button("Reset").clicked() {
                        self.detail.axis = axes.iter().map(|x| x.default).collect();
                    }
                });
                let instances = self.detail.details.as_ref().map(|d| d.instances.clone()).unwrap_or_default();
                if !instances.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for (name, coords) in &instances {
                            let current = coords.len() == self.detail.axis.len()
                                && coords.iter().zip(&self.detail.axis).all(|(x, y)| (x - y).abs() < 0.01);
                            if ui.add(egui::Button::selectable(current, name)).clicked() && coords.len() == axes.len() {
                                self.detail.axis = coords.clone();
                            }
                        }
                    });
                }
                for (i, axis) in axes.iter().enumerate() {
                    if let Some(v) = self.detail.axis.get_mut(i) {
                        ui.add(egui::Slider::new(v, axis.min..=axis.max).text(axis.tag.as_str()));
                    }
                }
            }

            // --- OpenType features ---------------------------------------
            let features = self.detail.details.as_ref().map(|d| d.features.clone()).unwrap_or_default();
            if !features.is_empty() {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.strong("OpenType features");
                    if ui.small_button("Reset").clicked() {
                        self.detail.feats.clear();
                    }
                })
                .response
                .on_hover_text("Click a feature: on, off, then back to the font's default");
                ui.horizontal_wrapped(|ui| {
                    for tag in &features {
                        let state = self.detail.feats.get(tag).copied();
                        let label = match state {
                            Some(true) => format!("+{tag}"),
                            Some(false) => format!("−{tag}"),
                            None => tag.clone(),
                        };
                        if ui.add(egui::Button::selectable(state.is_some(), label)).clicked() {
                            match state {
                                None => self.detail.feats.insert(tag.clone(), true),
                                Some(true) => self.detail.feats.insert(tag.clone(), false),
                                Some(false) => self.detail.feats.remove(tag),
                            };
                        }
                    }
                });
            }
            let opts = self.detail.opts();

            // --- waterfall -----------------------------------------------
            ui.add_space(8.0);
            ui.strong("Sizes");
            let text = self.text_for(a);
            for pt in WATERFALL_PT {
                let px = self.px_for(pt);
                let h = line_height_px(px) as f32 / self.ppp;
                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
                ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, format!("{pt:.0}"), FontId::proportional(10.0), weak);
                let key = self.key(a, px, text.clone(), &opts);
                if let Some(s) = self.line(&key) {
                    self.paint_line(ui, rect.min + Vec2::new(26.0, 0.0), rect, &s);
                }
            }

            // --- paragraph -----------------------------------------------
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.strong("Paragraph");
                ui.add(egui::Slider::new(&mut self.detail.leading, 0.9..=2.2).step_by(0.1).text("line height"));
            });
            {
                let px = self.px_for(16.0);
                let width = (ui.available_width() - 8.0).max(120.0);
                let mut key = self.key(a, px, Arc::from(format!("{PARAGRAPH} {PARAGRAPH}")), &opts);
                key.wrap = (width * self.ppp).min(2300.0) as u16;
                key.leading = (self.detail.leading * 10.0).round() as u8;
                match self.line(&key) {
                    Some(s) => {
                        let size = Vec2::new(s.size[0] as f32, s.size[1] as f32) / self.ppp;
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, size.y), Sense::hover());
                        self.paint_line(ui, rect.min, rect, &s);
                    }
                    None => {
                        ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::hover());
                    }
                }
            }

            // --- glyphs --------------------------------------------------
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.strong("Glyphs");
                ui.add(
                    egui::TextEdit::singleline(&mut self.detail.glyph_query)
                        .hint_text("Characters, U+0041 or a name")
                        .desired_width(180.0),
                )
                .on_hover_text("For example: € or U+20AC or \"arrow\"");
                ui.weak(format!("{} code points", self.detail.cp_total));
            });
            let lacking = self.detail.search();
            let searching = !self.detail.glyph_query.trim().is_empty();
            if searching && lacking > 0 {
                ui.weak(format!("{lacking} of the characters are not in this font"));
            } else if searching && self.detail.hits.is_empty() {
                ui.weak("Nothing found");
            }
            let count = if searching { self.detail.hits.len() } else { self.detail.cp_total as usize };
            let cell = Vec2::new(46.0, 56.0);
            let cols = ((ui.available_width() - 14.0) / cell.x).floor().max(1.0) as usize;
            let gpx = self.px_for(24.0);
            // A fixed height: left to shrink by itself, the grid collapsed to one row.
            let grid_rows = count.div_ceil(cols);
            let grid_height = (grid_rows as f32 * (cell.y + ui.spacing().item_spacing.y)).min(280.0);
            egui::ScrollArea::vertical()
                .id_salt("glyphs")
                .max_height(grid_height)
                .min_scrolled_height(grid_height)
                .auto_shrink([false, false])
                .show_rows(ui, cell.y, count.div_ceil(cols), |ui, range| {
                    for r in range {
                        let (row_rect, _) = ui.allocate_exact_size(Vec2::new(cols as f32 * cell.x, cell.y), Sense::hover());
                        for c in 0..cols {
                            let n = r * cols + c;
                            if n >= count {
                                break;
                            }
                            let cp = if searching { self.detail.hits.get(n).copied() } else { self.detail.codepoint(n as u32) };
                            let Some(ch) = cp.and_then(char::from_u32) else { continue };
                            let rect = Rect::from_min_size(row_rect.min + Vec2::new(c as f32 * cell.x, 0.0), cell - Vec2::splat(2.0));
                            ui.painter().rect_filled(rect, 2.0, mix(self.bg, self.fg, 0.06));
                            let key = self.key(a, gpx, Arc::from(ch.to_string()), &opts);
                            if let Some(s) = self.line(&key) {
                                let w = s.size[0] as f32 / self.ppp;
                                let at = rect.min + Vec2::new(((rect.width() - w) / 2.0).max(0.0), 1.0);
                                self.paint_line(ui, at, rect, &s);
                            }
                            ui.painter().text(
                                rect.center_bottom() + Vec2::new(0.0, -2.0),
                                Align2::CENTER_BOTTOM,
                                format!("{:04X}", ch as u32),
                                FontId::monospace(8.5),
                                weak,
                            );
                            let resp = ui.interact(rect, ui.scope_id().with(("glyph", n)), Sense::click());
                            let name = unicode_names2::name(ch).map(|n| n.to_string()).unwrap_or_default();
                            if resp.on_hover_text(format!("U+{:04X}  {}\n{}\nClick to copy", ch as u32, ch, name)).clicked() {
                                ui.ctx().copy_text(ch.to_string());
                            }
                        }
                    }
                });

            // --- metadata ------------------------------------------------
            ui.add_space(8.0);
            ui.strong("Information");
            if let Some(d) = &self.detail.details {
                let rows: Vec<(&str, String)> = vec![
                    ("Full name", d.full_name.clone()),
                    ("PostScript name", d.postscript_name.clone()),
                    ("Version", d.version.clone()),
                    ("Designer", d.designer.clone()),
                    ("Manufacturer", d.manufacturer.clone()),
                    ("Vendor", d.vendor.clone()),
                    ("Format", face.format.as_str().to_uppercase()),
                    ("Weight / width", format!("{} / {:.0}%", face.weight, face.width)),
                    ("Glyphs", d.glyph_count.to_string()),
                    ("Units per em", d.units_per_em.to_string()),
                    ("Named instances", if d.instance_count > 0 { d.instance_count.to_string() } else { String::new() }),
                    ("Embedding", embedding(face.fs_type)),
                    ("Copyright", d.copyright.clone()),
                ];
                egui::Grid::new("meta").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                    for (label, value) in rows {
                        if value.is_empty() {
                            continue;
                        }
                        ui.weak(label);
                        ui.add(egui::Label::new(value).wrap());
                        ui.end_row();
                    }
                });
            } else {
                ui.weak("No details stored for this font.");
            }

            ui.add_space(8.0);
            ui.strong(if self.detail.locations.len() > 1 { "Files (identical copies)" } else { "File" });
            for path in &self.detail.locations {
                ui.add(egui::Label::new(path).wrap());
            }
            ui.add_space(12.0);
        });
    }

    /// Tags of the family, with a menu to add more, the tags of this style
    /// only, and the appearance class with its correction.
    fn tags_block(&mut self, ui: &mut egui::Ui, fam_index: u32, fam_name: &str, face: u32) {
        ui.add_space(8.0);
        ui.strong("Tags");
        let own: Vec<i64> = self.user.family_tags.get(fam_name).cloned().unwrap_or_default();
        let mut toggle: Option<(i64, bool)> = None;
        ui.horizontal_wrapped(|ui| {
            for g in self.index.groups.iter().filter(|g| g.tag_group.is_some()) {
                for &o in &g.options {
                    if !self.index.has(fam_index, o) {
                        continue;
                    }
                    let info = &self.index.options[o as usize];
                    let Some(tag) = info.tag else { continue };
                    let label = format!("{}: {}", g.label, info.label);
                    if own.contains(&tag) {
                        if ui.button(format!("{label}  ×")).on_hover_text("Remove this tag").clicked() {
                            toggle = Some((tag, false));
                        }
                    } else {
                        ui.add_enabled(false, egui::Button::new(label))
                            .on_disabled_hover_text("Set from the font's data or for one style. Change the classification below to correct it.");
                    }
                }
            }
            ui.menu_button("+ Tag", |ui| {
                for group in self.user.groups.clone() {
                    ui.menu_button(&group.name, |ui| {
                        for t in self.user.tags.iter().filter(|t| t.group_id == Some(group.id)) {
                            if !own.contains(&t.id) && ui.button(&t.name).clicked() {
                                toggle = Some((t.id, true));
                                ui.close();
                            }
                        }
                    });
                }
            });
        });
        if let Some((tag, on)) = toggle {
            let _ = user::set_family_tag(&self.db, &[fam_name], tag, on);
            self.refresh_user();
        }

        // Tags for this style only.
        let snap = self.snap.clone();
        let f = &snap.faces[face as usize];
        if let Some(hash) = snap.hash(f) {
            let overrides = self.user.face_tags.get(&(hash.to_vec(), f.face_index)).cloned().unwrap_or_default();
            let mut change: Option<(i64, Option<bool>)> = None;
            ui.horizontal_wrapped(|ui| {
                ui.weak(format!("Only {}:", f.style));
                for (tag, present) in &overrides {
                    let name = self.user.tag_name(*tag).unwrap_or("?").to_string();
                    let label = if *present { format!("{name}  ×") } else { format!("not {name}  ×") };
                    if ui.small_button(label).clicked() {
                        change = Some((*tag, None));
                    }
                }
                ui.menu_button("+", |ui| {
                    for group in self.user.groups.clone() {
                        ui.menu_button(&group.name, |ui| {
                            for t in self.user.tags.iter().filter(|t| t.group_id == Some(group.id)) {
                                if ui.button(&t.name).clicked() {
                                    // A family tag is switched off for this style; any other is added.
                                    change = Some((t.id, Some(!own.contains(&t.id))));
                                    ui.close();
                                }
                            }
                        });
                    }
                })
                .response
                .on_hover_text("Add a tag to this style only, or switch a family tag off for it");
            });
            if let Some((tag, present)) = change {
                let _ = user::set_face_tag(&self.db, hash, f.face_index, tag, present);
                self.refresh_user();
            }
        }

        // Classification, computed and correctable.
        let corrected = self.user.class_overrides.get(fam_name).copied();
        let detected = typothek_core::index::majority_class(&snap.faces[snap.family(f).faces.clone()]);
        let mut class = corrected.unwrap_or(detected);
        let before = class;
        ui.horizontal(|ui| {
            ui.weak("Classification");
            egui::ComboBox::from_id_salt("class").selected_text(CLASS_NAMES[class as usize % CLASS_NAMES.len()]).show_ui(ui, |ui| {
                for (i, name) in CLASS_NAMES.iter().enumerate() {
                    ui.selectable_value(&mut class, i as u8, *name);
                }
            });
            if corrected.is_some() {
                if ui.small_button("Use detected").on_hover_text(CLASS_NAMES[detected as usize % CLASS_NAMES.len()]).clicked() {
                    let _ = user::set_family_class(&self.db, fam_name, None);
                    self.refresh_user();
                }
            } else {
                ui.weak("detected");
            }
        });
        if class != before {
            let _ = user::set_family_class(&self.db, fam_name, Some(class));
            self.refresh_user();
        }
    }

    fn license_block(&mut self, ui: &mut egui::Ui, face: u32) {
        let snap = self.snap.clone();
        let f = &snap.faces[face as usize];
        let path = snap.path(f).to_string();
        let foundry = snap.strings[f.foundry as usize].to_string();
        let (class, corrected) =
            typothek_core::index::effective_license(f.license, snap.hash(f), &path, &foundry, &self.user.license_overrides);
        ui.add_space(8.0);
        ui.strong("License");
        ui.horizontal_wrapped(|ui| {
            ui.label(license::CLASSES[class as usize].1);
            if corrected {
                ui.weak("— your correction");
            } else if self.detail.license.1.is_empty() {
                ui.weak("— nothing in the font or its folder says which license applies");
            } else {
                ui.weak(format!("— found in: {} ({:.0}% sure)", self.detail.license.1, self.detail.license.2 * 100.0));
            }
        });
        let folder = std::path::Path::new(&path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let hash_hex = snap.hash(f).map(|h| user::hex(h)).unwrap_or_default();
        let mut set: Option<Option<&'static str>> = None;
        ui.horizontal(|ui| {
            ui.menu_button("Correct…", |ui| {
                ui.radio_value(&mut self.detail.license_scope, 0, "This file");
                ui.radio_value(&mut self.detail.license_scope, 1, "All fonts in this folder");
                ui.add_enabled_ui(!foundry.is_empty(), |ui| {
                    ui.radio_value(&mut self.detail.license_scope, 2, format!("All fonts by {foundry}"));
                });
                ui.separator();
                for (key, label) in license::CLASSES {
                    if ui.button(label).clicked() {
                        set = Some(Some(key));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Remove the correction").clicked() {
                    set = Some(None);
                    ui.close();
                }
            });
            if let Some(d) = &self.detail.details {
                if d.license_url.starts_with("http") {
                    ui.hyperlink_to("License page", &d.license_url);
                }
            }
        });
        if let Some(class) = set {
            let (scope, value) = match self.detail.license_scope {
                1 => ("folder", folder),
                2 => ("foundry", foundry),
                _ => ("file", hash_hex),
            };
            if !value.is_empty() {
                let _ = user::set_license_override(&self.db, scope, &value, class);
                self.refresh_user();
            }
        }
        if let Some(d) = &self.detail.details {
            if !d.license_text.is_empty() {
                ui.collapsing("License text in the font", |ui| {
                    ui.add(egui::Label::new(&d.license_text).wrap());
                });
            }
        }
        ui.weak("Detected automatically. A hint, not legal advice.");
    }
}
