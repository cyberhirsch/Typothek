//! The side panel: the library (favorites, lists, projects, smart lists)
//! on top, the filter panel below.

use std::sync::Arc;

use eframe::egui::{self, Sense, Vec2};
use typothek_core::user;

use crate::app::{mix, App, DragFonts, Preset};
use crate::dialogs::{NameAction, NameDialog, ProjectDialog};

/// Groups with more options than this get a search field and hide options
/// that would match nothing.
const LONG_GROUP: usize = 24;

impl App {
    pub(crate) fn side_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().id_salt("side").auto_shrink(false).show(ui, |ui| {
            self.library_section(ui);
            ui.add_space(6.0);
            ui.separator();
            self.filter_section(ui);
            ui.add_space(12.0);
        });
    }

    /// Chooses exactly one list in the filter, or none.
    fn choose_list(&mut self, list: Option<i64>) {
        if let Some(g) = self.index.group("list") {
            for o in g.options.clone() {
                self.filter.set(o, false);
            }
        }
        if let Some(o) = list.and_then(|l| self.index.list_option(l)) {
            self.filter.set(o, true);
        }
        self.refilter();
    }

    fn library_section(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let current = self.current_list();
        let total = self.index.fam.iter().filter(|f| f.styles > 0).count();
        if ui.selectable_label(self.filter.is_empty(), format!("All fonts  ·  {total}")).clicked() {
            self.filter.clear();
            self.refilter();
        }
        for (kind, title) in [("favorites", ""), ("list", "Lists"), ("project", "Projects")] {
            if !title.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.weak(title);
                    if ui.small_button("+").on_hover_text(format!("New {kind}")).clicked() {
                        let t = if kind == "list" { "New list" } else { "New project" };
                        self.dialogs.name = Some(NameDialog::new(t, "", NameAction::NewList(kind.to_string(), false)));
                    }
                });
            }
            let lists: Vec<(i64, String)> =
                self.user.lists.iter().filter(|l| l.kind == kind).map(|l| (l.id, l.name.clone())).collect();
            for (id, name) in lists {
                let n = self.user.list_items.get(&id).map_or(0, Vec::len);
                // Room for the heart in front of the favorites.
                let label = if kind == "favorites" { format!("      {name}  ·  {n}") } else { format!("{name}  ·  {n}") };
                let resp = ui.selectable_label(current == Some(id), label);
                if kind == "favorites" {
                    let at = egui::Pos2::new(resp.rect.left() + 14.0, resp.rect.center().y + 0.5);
                    crate::app::paint_heart(ui.painter(), at, 11.0, true, crate::app::HEART);
                }
                // Fonts dragged from the list land here.
                if resp.dnd_hover_payload::<DragFonts>().is_some() {
                    ui.painter().rect_stroke(
                        resp.rect,
                        2.0,
                        egui::Stroke::new(1.5, ui.visuals().selection.bg_fill),
                        egui::StrokeKind::Inside,
                    );
                }
                if resp.dnd_release_payload::<DragFonts>().is_some() {
                    self.add_selection_to_list(id);
                }
                if resp.clicked() {
                    self.choose_list(if current == Some(id) { None } else { Some(id) });
                }
                resp.context_menu(|ui| self.list_menu(ui, id, kind));
            }
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.weak("Smart lists");
            if ui
                .add_enabled(!self.filter.is_empty(), egui::Button::new("+").small())
                .on_hover_text("Save the current filter as a smart list")
                .clicked()
            {
                self.dialogs.name = Some(NameDialog::new("New smart list", "", NameAction::SmartList));
            }
        });
        let smart: Vec<(i64, String, String)> = self
            .user
            .lists
            .iter()
            .filter(|l| l.kind == "smart")
            .map(|l| (l.id, l.name.clone(), l.filter.clone()))
            .collect();
        let now = self.index.filter_to_text(&self.filter);
        for (id, name, filter) in smart {
            let resp = ui.selectable_label(now == filter, &name);
            if resp.clicked() {
                self.filter = self.index.filter_from_text(&filter);
                self.refilter();
            }
            resp.context_menu(|ui| self.list_menu(ui, id, "smart"));
        }
    }

    fn list_menu(&mut self, ui: &mut egui::Ui, id: i64, kind: &str) {
        let name = self.user.lists.iter().find(|l| l.id == id).map(|l| l.name.clone()).unwrap_or_default();
        if kind == "project" {
            if ui.button("Activate project").clicked() {
                self.switch_project(id);
                ui.close();
            }
            if ui.button("Deactivate project").clicked() {
                let fams = self.list_families(id);
                self.deactivate_families(&fams);
                ui.close();
            }
            if ui.button("Notes and folder…").clicked() {
                if let Some(l) = self.user.lists.iter().find(|l| l.id == id) {
                    self.dialogs.project =
                        Some(ProjectDialog { id, name: l.name.clone(), notes: l.notes.clone(), folder: l.folder.clone() });
                }
                ui.close();
            }
            if ui.button("Export font files…").clicked() {
                self.begin_export(id);
                ui.close();
            }
            ui.separator();
        }
        if kind == "list" {
            if ui.button("Activate all").clicked() {
                let fams = self.list_families(id);
                self.activate_families(&fams);
                ui.close();
            }
            if ui.button("Deactivate all").clicked() {
                let fams = self.list_families(id);
                self.deactivate_families(&fams);
                ui.close();
            }
            ui.separator();
        }
        if kind != "favorites" {
            if ui.button("Rename…").clicked() {
                self.dialogs.name = Some(NameDialog::new("Rename", &name, NameAction::RenameList(id)));
                ui.close();
            }
            if ui.button("Move up").clicked() {
                let _ = user::move_list(&self.db, id, -1);
                self.refresh_user();
                ui.close();
            }
            if ui.button("Move down").clicked() {
                let _ = user::move_list(&self.db, id, 1);
                self.refresh_user();
                ui.close();
            }
            if ui.button("Delete").clicked() {
                let _ = user::delete_list(&self.db, id);
                self.refresh_user();
                ui.close();
            }
        } else {
            ui.weak("Favorites cannot be renamed or deleted");
        }
    }

    fn filter_section(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Filters");
            if ui.add_enabled(!self.filter.is_empty(), egui::Button::new("Clear").small()).clicked() {
                self.filter.clear();
                self.refilter();
            }
        });

        if ui
            .checkbox(&mut self.hide_one_star, "Hide 1-star fonts")
            .on_hover_text("Fonts you rated with one star are left out of every view, also of lists and projects.")
            .changed()
        {
            self.save_setting("hide_one_star", if self.hide_one_star { "1" } else { "0" });
            self.refilter();
        }

        // Number of styles and weight range.
        let mut changed = false;
        let max_styles = self.index.fam.iter().map(|f| f.styles).max().unwrap_or(1).max(2);
        let mut hi = if self.filter.styles_max == 0 { max_styles } else { self.filter.styles_max.min(max_styles) };
        ui.horizontal(|ui| {
            ui.label("Styles");
            changed |= ui.add(egui::DragValue::new(&mut self.filter.styles_min).range(1..=hi)).changed();
            ui.label("to");
            changed |= ui.add(egui::DragValue::new(&mut hi).range(self.filter.styles_min..=max_styles)).changed();
        });
        self.filter.styles_max = if hi >= max_styles { 0 } else { hi };
        ui.horizontal(|ui| {
            ui.label("Weight");
            changed |= ui
                .add(egui::DragValue::new(&mut self.filter.weight_min).range(1..=self.filter.weight_max).speed(10))
                .changed();
            ui.label("to");
            changed |= ui
                .add(egui::DragValue::new(&mut self.filter.weight_max).range(self.filter.weight_min..=1000).speed(10))
                .changed();
        });
        if changed {
            self.refilter();
        }

        let order = [
            "script", "language", "*tags", "class", "technology", "format", "axes", "italic", "width", "x-height",
            "contrast", "license", "license-use", "status", "rating", "source", "foundry", "designer",
        ];
        let mut groups: Vec<usize> = Vec::new();
        for key in order {
            for (gi, g) in self.index.groups.iter().enumerate() {
                let is_tags = g.tag_group.is_some();
                if (key == "*tags" && is_tags) || (!is_tags && g.key == key) {
                    groups.push(gi);
                }
            }
        }
        let mut toggled: Option<u32> = None;
        let mut dropped: Option<i64> = None;
        for gi in groups {
            let g = self.index.groups[gi].clone();
            if g.options.is_empty() {
                continue;
            }
            let chosen = g.options.iter().filter(|o| self.filter.is_set(**o)).count();
            let title = if chosen > 0 { format!("{}  ({chosen})", g.label) } else { g.label.clone() };
            let open_default = matches!(g.key.as_str(), "tags:Feeling" | "tags:Appearance" | "class");
            egui::CollapsingHeader::new(title)
                .id_salt(("facet", &g.key))
                .default_open(open_default)
                .show(ui, |ui| {
                    let long = g.options.len() > LONG_GROUP;
                    let mut query = String::new();
                    if long {
                        let q = self.dialogs.group_filter.entry(g.key.clone()).or_default();
                        ui.add(egui::TextEdit::singleline(q).hint_text("Find").desired_width(f32::INFINITY));
                        query = q.to_lowercase();
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                        let mut shown = 0;
                        for &o in &g.options {
                            let info = &self.index.options[o as usize];
                            let count = self.outcome.counts[o as usize];
                            let on = self.filter.is_set(o);
                            if !on {
                                if long && count == 0 {
                                    continue;
                                }
                                if !query.is_empty() && !info.label.to_lowercase().contains(&query) {
                                    continue;
                                }
                                if long && query.is_empty() && shown >= 40 {
                                    continue;
                                }
                            }
                            shown += 1;
                            let resp = self.facet_button(ui, o, on, count);
                            if resp.clicked() {
                                toggled = Some(o);
                            }
                            if let Some(tag) = self.index.options[o as usize].tag {
                                if resp.dnd_hover_payload::<DragFonts>().is_some() {
                                    ui.painter().rect_stroke(
                                        resp.rect,
                                        3.0,
                                        egui::Stroke::new(1.5, ui.visuals().selection.bg_fill),
                                        egui::StrokeKind::Outside,
                                    );
                                }
                                if resp.dnd_release_payload::<DragFonts>().is_some() {
                                    dropped = Some(tag);
                                }
                            }
                        }
                        if long && query.is_empty() && g.options.len() > shown {
                            ui.weak("… type to find more");
                        }
                    });
                });
        }
        if let Some(o) = toggled {
            self.filter.toggle(o);
            // Choosing a language shows a sample in that language.
            let is_language = self.index.groups[self.index.options[o as usize].group as usize].key == "language";
            if is_language && self.filter.is_set(o) && !matches!(self.preset, Preset::Custom | Preset::FontName) {
                self.preset = Preset::Language;
            }
            self.refilter();
        }
        if let Some(tag) = dropped {
            self.tag_selection(tag, Some(true));
        }
    }

    /// One filter option as a button with its live count. A tag is drawn in
    /// a font that carries it.
    fn facet_button(&mut self, ui: &mut egui::Ui, o: u32, on: bool, count: u32) -> egui::Response {
        let info = self.index.options[o as usize].clone();
        let weak = ui.visuals().weak_text_color();
        if info.tag.is_some() {
            if let Some(&face) = self.tag_face.get(&o) {
                let px = self.px_for(13.0);
                let none: Arc<str> = Arc::from("");
                let mut key = self.key(face, px, Arc::from(info.label.as_str()), &none);
                // Tag buttons sit on the panel, not on the preview ground.
                let text = ui.visuals().text_color();
                if key.fg != [0, 0, 0] {
                    key.fg = [text.r(), text.g(), text.b()];
                }
                let snap = self.snap.clone();
                let f = &snap.faces[face as usize];
                // Not counted as a row: a tag button must not hold up "ready".
                if let Some(s) = self.previews.get(&key, snap.path(f), f.face_index).filter(|s| s.missing == 0) {
                    let size = Vec2::new(s.size[0] as f32, s.size[1] as f32) / self.ppp;
                    let count_text = format!("{count}");
                    let total = Vec2::new(size.x + 12.0 + count_text.len() as f32 * 6.5 + 6.0, size.y.max(20.0));
                    let (rect, resp) = ui.allocate_exact_size(total, Sense::click());
                    let fill = if on {
                        ui.visuals().selection.bg_fill
                    } else if resp.hovered() {
                        ui.visuals().widgets.hovered.weak_bg_fill
                    } else {
                        ui.visuals().widgets.inactive.weak_bg_fill
                    };
                    ui.painter().rect_filled(rect, 3.0, fill);
                    let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                    let tint = if s.colored { egui::Color32::WHITE } else if on { ui.visuals().selection.stroke.color } else { text };
                    ui.painter().image(
                        s.tex,
                        egui::Rect::from_min_size(rect.min + Vec2::new(4.0, (rect.height() - size.y) / 2.0), size),
                        uv,
                        tint,
                    );
                    ui.painter().text(
                        rect.right_center() - Vec2::new(5.0, 0.0),
                        egui::Align2::RIGHT_CENTER,
                        count_text,
                        egui::FontId::proportional(10.5),
                        if on { tint } else { weak },
                    );
                    return resp.on_hover_text(format!("{} — drawn in a font tagged with it", info.label));
                }
            }
        }
        let mut job = egui::text::LayoutJob::default();
        let color = if count == 0 && !on { weak } else { ui.visuals().text_color() };
        job.append(&info.label, 0.0, egui::TextFormat { color, ..Default::default() });
        job.append(
            &format!("  {count}"),
            0.0,
            egui::TextFormat { color: mix(ui.visuals().panel_fill, color, 0.55), font_id: egui::FontId::proportional(10.5), ..Default::default() },
        );
        ui.add(egui::Button::selectable(on, job))
    }
}
