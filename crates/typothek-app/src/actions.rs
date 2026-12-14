//! What the user can do to fonts: favorite, tag, list, activate, export.
//! Every action writes to the database and then refreshes the index.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui;
use typothek_core::activate::{self, Item, Mode};
use typothek_core::license;
use typothek_core::user;

use crate::app::{App, BgCmd};
use crate::dialogs::{ExportDialog, NameAction, NameDialog};

/// One file of a project export.
#[derive(Clone)]
pub struct ExportItem {
    pub family: String,
    pub path: String,
    pub license: u8,
    pub origin: String,
}

impl App {
    pub(crate) fn reconcile_activations(&mut self) {
        match activate::reconcile(&self.db) {
            Ok(r) if !r.unavailable.is_empty() => {
                self.status = format!(
                    "{} active fonts are not available (drive missing?): {}",
                    r.unavailable.len(),
                    r.unavailable[0]
                );
            }
            Ok(_) => {}
            Err(e) => self.status = format!("Cannot check activated fonts: {e}"),
        }
    }

    /// Names of the selected families.
    pub(crate) fn sel_names(&self) -> Vec<String> {
        self.selection
            .iter()
            .filter_map(|id| self.family_by_id.get(id))
            .map(|f| self.snap.families[*f as usize].name.to_string())
            .collect()
    }

    pub(crate) fn is_favorite(&self, family: u32) -> bool {
        self.index.option("status", "favorite").is_some_and(|o| self.index.has(family, o))
    }

    /// Favorites all selected families, or removes them if all already are.
    pub(crate) fn toggle_favorite(&mut self) {
        let Some(fav) = self.user.favorites_id() else { return };
        let names = self.sel_names();
        if names.is_empty() {
            return;
        }
        let all = self
            .selection
            .iter()
            .filter_map(|id| self.family_by_id.get(id))
            .all(|f| self.is_favorite(*f));
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let r = if all { user::remove_from_list(&self.db, fav, &refs) } else { user::add_to_list(&self.db, fav, &refs) };
        self.after_change(r, "");
    }

    /// Rates the selected families with 1 to 5 stars; `None` removes the rating.
    pub(crate) fn rate_selection(&mut self, stars: Option<u8>) {
        let names = self.sel_names();
        if names.is_empty() {
            return;
        }
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let r = user::set_rating(&self.db, &refs, stars);
        let done = match stars {
            Some(1) if self.hide_one_star => format!("Rated {} with 1 star: hidden now", families_text(names.len())),
            Some(n) => format!("Rated {} with {n} {}", families_text(names.len()), if n == 1 { "star" } else { "stars" }),
            None => format!("Removed the rating of {}", families_text(names.len())),
        };
        self.after_change(r, &done);
    }

    /// Favorites one family, or removes it from the favorites; the selection stays.
    pub(crate) fn toggle_favorite_family(&mut self, family: u32) {
        let Some(fav) = self.user.favorites_id() else { return };
        let name = self.snap.families[family as usize].name.to_string();
        let r = if self.is_favorite(family) {
            user::remove_from_list(&self.db, fav, &[&name])
        } else {
            user::add_to_list(&self.db, fav, &[&name])
        };
        self.after_change(r, "");
    }

    fn after_change<T>(&mut self, result: typothek_core::Result<T>, done: &str) {
        match result {
            Ok(_) => {
                if !done.is_empty() {
                    self.status = done.to_string();
                }
                self.refresh_user();
            }
            Err(e) => self.status = format!("That did not work: {e}"),
        }
    }

    /// How many selected families carry the tag, and how many are selected.
    pub(crate) fn tag_state(&self, tag: i64) -> (usize, usize) {
        let Some(o) = self.index.tag_option(tag) else { return (0, self.selection.len()) };
        let have = self
            .selection
            .iter()
            .filter_map(|id| self.family_by_id.get(id))
            .filter(|f| self.index.has(**f, o))
            .count();
        (have, self.selection.len())
    }

    /// Tags the selection. `on` None toggles: on unless all have it.
    pub(crate) fn tag_selection(&mut self, tag: i64, on: Option<bool>) {
        let names = self.sel_names();
        if names.is_empty() {
            self.status = "Select fonts first, then choose a tag.".into();
            return;
        }
        let (have, total) = self.tag_state(tag);
        let on = on.unwrap_or(have < total);
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let t = Instant::now();
        let r = user::set_family_tag(&self.db, &refs, tag, on);
        let label = self.user.tag_name(tag).unwrap_or("tag").to_string();
        self.after_change(r, "");
        self.status = format!(
            "{} \"{}\" {} {} families in {:.1} ms",
            if on { "Tagged" } else { "Removed" },
            label,
            if on { "on" } else { "from" },
            names.len(),
            t.elapsed().as_secs_f64() * 1e3
        );
    }

    /// Tags of the palette's group, in order.
    pub(crate) fn palette_tags(&self) -> Vec<(i64, String)> {
        let Some(group) = self.user.groups.get(self.dialogs.palette_group) else { return Vec::new() };
        self.user
            .tags
            .iter()
            .filter(|t| t.group_id == Some(group.id))
            .map(|t| (t.id, t.name.clone()))
            .collect()
    }

    /// Number key `n` (0 = key 1) pressed while the palette is open.
    pub(crate) fn palette_key(&mut self, n: usize) {
        if let Some((id, _)) = self.palette_tags().get(n).cloned() {
            self.tag_selection(id, None);
        }
    }

    pub(crate) fn add_selection_to_list(&mut self, list: i64) {
        let names = self.sel_names();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let label = self.user.lists.iter().find(|l| l.id == list).map(|l| l.name.clone()).unwrap_or_default();
        let r = user::add_to_list(&self.db, list, &refs);
        self.after_change(r, &format!("Added {} to {}", families_text(names.len()), label));
    }

    pub(crate) fn remove_selection_from_list(&mut self, list: i64) {
        let names = self.sel_names();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let label = self.user.lists.iter().find(|l| l.id == list).map(|l| l.name.clone()).unwrap_or_default();
        let r = user::remove_from_list(&self.db, list, &refs);
        self.after_change(r, &format!("Removed {} from {}", families_text(names.len()), label));
    }

    /// The list the side panel has chosen, if exactly one.
    pub(crate) fn current_list(&self) -> Option<i64> {
        let g = self.index.group("list")?;
        let mut chosen = g.options.iter().filter(|o| self.filter.is_set(**o));
        let first = chosen.next()?;
        if chosen.next().is_some() {
            return None;
        }
        self.index.options[*first as usize].list
    }

    /// Font files of the families that Typothek may activate: path, content
    /// hash and a name. Fonts in Windows' own folders are left out; they are
    /// active already.
    fn activatable(&self, names: &[String]) -> Vec<(String, Option<Vec<u8>>, String)> {
        let windows: BTreeSet<i64> = self.sources.iter().filter(|s| s.kind != "folder").map(|s| s.id).collect();
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for name in names {
            let Some(&fi) = self.family_by_name.get(&name.to_lowercase()) else { continue };
            let fam = &self.snap.families[fi as usize];
            for face in &self.snap.faces[fam.faces.clone()] {
                if face.is_duplicate() || windows.contains(&face.source_id) {
                    continue;
                }
                let path = self.snap.path(face).to_string();
                if seen.insert(path.clone()) {
                    out.push((path, self.snap.hash(face).map(|h| h.to_vec()), format!("{} {}", fam.name, face.style)));
                }
            }
        }
        out
    }

    /// Activates on a background thread: Windows can take a third of a
    /// second per font, and the window must stay usable meanwhile.
    pub(crate) fn activate_families(&mut self, names: &[String]) {
        let files = self.activatable(names);
        if files.is_empty() {
            self.status = "Nothing to activate: these fonts are installed in Windows already.".into();
            return;
        }
        self.run_activation(files, Some(self.mode));
    }

    pub(crate) fn deactivate_families(&mut self, names: &[String]) {
        let files = self.activatable(names);
        self.run_activation(files, None);
    }

    /// `mode` None deactivates.
    fn run_activation(&mut self, files: Vec<(String, Option<Vec<u8>>, String)>, mode: Option<Mode>) {
        if self.busy {
            self.status = "Still working on the last activation…".into();
            return;
        }
        self.busy = true;
        self.status = format!("{} {} font files…", if mode.is_some() { "Activating" } else { "Deactivating" }, files.len());
        let (path, tx) = (self.db_path.clone(), self.bg_tx.clone());
        let _ = std::thread::Builder::new().name("typothek-activate".into()).spawn(move || {
            let t = Instant::now();
            let status = match typothek_core::db::Db::open(&path) {
                Err(e) => format!("Activation failed: {e}"),
                Ok(db) => match mode {
                    Some(mode) => {
                        let items: Vec<Item> =
                            files.iter().map(|(p, h, n)| Item { path: p, hash: h.as_deref(), name: n }).collect();
                        match activate::activate(&db, &items, mode) {
                            Ok((done, errors)) => {
                                let mut s = format!(
                                    "Activated {} font files in {:.0} ms ({})",
                                    done,
                                    t.elapsed().as_secs_f64() * 1e3,
                                    if mode == Mode::Permanent { "permanent" } else { "until sign-out" }
                                );
                                if let Some(e) = errors.first() {
                                    s.push_str(&format!("; {} failed: {}", errors.len(), e));
                                }
                                s
                            }
                            Err(e) => format!("Activation failed: {e}"),
                        }
                    }
                    None => {
                        let paths: Vec<&str> = files.iter().map(|(p, _, _)| p.as_str()).collect();
                        match activate::deactivate(&db, &paths) {
                            Ok(done) => format!("Deactivated {} font files in {:.0} ms", done, t.elapsed().as_secs_f64() * 1e3),
                            Err(e) => format!("Deactivation failed: {e}"),
                        }
                    }
                },
            };
            let _ = tx.send(crate::app::BgMsg::Activated(status));
        });
    }

    pub(crate) fn list_families(&self, list: i64) -> Vec<String> {
        self.user.list_items.get(&list).cloned().unwrap_or_default()
    }

    /// Activates a project. If the setting says so, the project activated
    /// before is deactivated first, except for fonts both share.
    pub(crate) fn switch_project(&mut self, list: i64) {
        let now = self.list_families(list);
        if self.deactivate_previous {
            let previous: Option<i64> = user::setting(&self.db, "current_project").and_then(|v| v.parse().ok());
            if let Some(prev) = previous.filter(|p| *p != list) {
                let keep: BTreeSet<&String> = now.iter().collect();
                let drop: Vec<String> = self.list_families(prev).into_iter().filter(|f| !keep.contains(f)).collect();
                if !drop.is_empty() {
                    self.deactivate_families(&drop);
                }
            }
        }
        self.save_setting("current_project", &list.to_string());
        self.activate_families(&now);
    }

    pub(crate) fn rescan(&mut self) {
        self.sources = self.db.sources().unwrap_or_default();
        let _ = self.bg_cmd.send(BgCmd::Rescan);
        self.status = "Scanning…".into();
    }

    pub(crate) fn add_source_folder(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().set_title("Add a font folder").pick_folder() {
            match self.db.add_source(&dir, "folder", false) {
                Ok(_) => self.rescan(),
                Err(e) => self.status = format!("Cannot add the folder: {e}"),
            }
        }
    }

    pub(crate) fn remove_source(&mut self, id: i64) {
        match self.db.remove_source(id) {
            Ok(()) => {
                self.reload_snapshot();
                self.rescan();
            }
            Err(e) => self.status = format!("Cannot remove the folder: {e}"),
        }
    }

    // --- export and import ---------------------------------------------------

    pub(crate) fn export_user_data(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Export tags, lists and projects")
            .set_file_name("typothek-export.json")
            .add_filter("JSON", &["json"])
            .save_file()
        else {
            return;
        };
        let r = user::export_json(&self.db).and_then(|json| Ok(std::fs::write(&path, json)?));
        self.status = match r {
            Ok(()) => format!("Exported to {}", path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    pub(crate) fn import_user_data(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Import tags, lists and projects")
            .add_filter("JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        let r = std::fs::read_to_string(&path)
            .map_err(typothek_core::Error::Io)
            .and_then(|text| user::import_json(&self.db, &text));
        match r {
            Ok(s) => {
                self.refresh_user();
                self.status = format!(
                    "Imported {} new tags, {} family tags, {} lists, {} list entries",
                    s.tags_created, s.family_tags, s.lists, s.list_items
                );
            }
            Err(e) => self.status = format!("Import failed: {e}"),
        }
    }

    /// Tags families from the Google Fonts tag data (`families.csv`).
    pub(crate) fn import_seed_tags(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Google Fonts tag data: tags/all/families.csv")
            .add_filter("CSV", &["csv"])
            .pick_file()
        else {
            return;
        };
        let r = std::fs::read_to_string(&path)
            .map_err(typothek_core::Error::Io)
            .and_then(|text| user::import_google_tags(&self.db, &text, 50.0));
        match r {
            Ok(s) => {
                self.refresh_user();
                self.status =
                    format!("Added {} tags to {} families, {} new tags", s.family_tags, s.families, s.tags_created);
            }
            Err(e) => self.status = format!("Import failed: {e}"),
        }
    }

    /// The files a project export would copy, with their licenses.
    pub(crate) fn export_plan(&self, list: i64) -> Vec<ExportItem> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for name in self.list_families(list) {
            let Some(&fi) = self.family_by_name.get(&name.to_lowercase()) else { continue };
            let fam = &self.snap.families[fi as usize];
            for face in &self.snap.faces[fam.faces.clone()] {
                let path = self.snap.path(face).to_string();
                if face.is_duplicate() || !seen.insert(path.clone()) {
                    continue;
                }
                let (lic, corrected) = typothek_core::index::effective_license(
                    face.license,
                    self.snap.hash(face),
                    &path,
                    &self.snap.strings[face.foundry as usize],
                    &self.user.license_overrides,
                );
                let origin = if corrected {
                    "your correction".to_string()
                } else {
                    self.db.file_license(face.file_id).map(|l| l.1).unwrap_or_default()
                };
                out.push(ExportItem { family: fam.name.to_string(), path, license: lic, origin });
            }
        }
        out
    }

    /// Copies the files and writes the license report beside them.
    pub(crate) fn run_export(&mut self, name: &str, items: &[ExportItem], dest: &Path, only_open: bool) {
        let mut copied = 0;
        let mut failed = 0;
        let mut report = format!(
            "Fonts of the project \"{name}\", exported by Typothek.\n\
             The license of each font was detected automatically. It is a hint, not legal advice:\n\
             check the license of every font before you pass it on.\n\n"
        );
        for item in items {
            let open = license::is_open(item.license);
            let file = Path::new(&item.path).file_name().map(PathBuf::from).unwrap_or_default();
            let label = license::CLASSES[item.license as usize].1;
            if only_open && !open {
                report.push_str(&format!("NOT COPIED  {}  ({}) - {}\n", file.display(), item.family, label));
                continue;
            }
            match std::fs::copy(&item.path, dest.join(&file)) {
                Ok(_) => {
                    copied += 1;
                    report.push_str(&format!(
                        "{}  {}  ({}) - {}{}{}\n",
                        if open { "ok        " } else { "CHECK     " },
                        file.display(),
                        item.family,
                        label,
                        if item.origin.is_empty() { "" } else { ", from: " },
                        item.origin
                    ));
                }
                Err(e) => {
                    failed += 1;
                    report.push_str(&format!("FAILED     {}: {e}\n", file.display()));
                }
            }
        }
        let _ = std::fs::write(dest.join("LICENSES.txt"), report);
        self.status = format!("Exported {copied} files to {}{}", dest.display(), if failed > 0 { format!(", {failed} failed") } else { String::new() });
    }

    // --- menus ---------------------------------------------------------------

    /// Context menu of the selected fonts.
    pub(crate) fn font_menu(&mut self, ui: &mut egui::Ui) {
        let names = self.sel_names();
        if names.is_empty() {
            ui.weak("No font selected");
            return;
        }
        ui.weak(if names.len() == 1 { names[0].clone() } else { format!("{} families", names.len()) });
        ui.separator();
        let all_fav = self.selection.iter().filter_map(|id| self.family_by_id.get(id)).all(|f| self.is_favorite(*f));
        if ui.button(if all_fav { "Remove from favorites   F" } else { "Add to favorites   F" }).clicked() {
            self.toggle_favorite();
            ui.close();
        }
        for (kind, title, new) in [("list", "Add to list", "New list…"), ("project", "Add to project", "New project…")] {
            ui.menu_button(title, |ui| {
                let lists: Vec<(i64, String)> =
                    self.user.lists.iter().filter(|l| l.kind == kind).map(|l| (l.id, l.name.clone())).collect();
                for (id, name) in lists {
                    if ui.button(name).clicked() {
                        self.add_selection_to_list(id);
                        ui.close();
                    }
                }
                if ui.button(new).clicked() {
                    self.dialogs.name =
                        Some(NameDialog::new(new.trim_end_matches('…'), "", NameAction::NewList(kind.to_string(), true)));
                    ui.close();
                }
            });
        }
        if let Some(list) = self.current_list() {
            if ui.button("Remove from this list").clicked() {
                self.remove_selection_from_list(list);
                ui.close();
            }
        }
        ui.menu_button("Rate", |ui| {
            for n in (1..=5u8).rev() {
                if ui.button("★".repeat(n as usize)).clicked() {
                    self.rate_selection(Some(n));
                    ui.close();
                }
            }
            if ui.button("No rating").clicked() {
                self.rate_selection(None);
                ui.close();
            }
        });
        ui.menu_button("Tag", |ui| {
            for group in self.user.groups.clone() {
                ui.menu_button(&group.name, |ui| {
                    let tags: Vec<(i64, String)> = self
                        .user
                        .tags
                        .iter()
                        .filter(|t| t.group_id == Some(group.id))
                        .map(|t| (t.id, t.name.clone()))
                        .collect();
                    for (id, name) in tags {
                        let (have, total) = self.tag_state(id);
                        let mark = if have == 0 { "   " } else if have == total { "✔ " } else { "– " };
                        if ui.button(format!("{mark}{name}")).clicked() {
                            self.tag_selection(id, None);
                            ui.close();
                        }
                    }
                });
            }
        });
        ui.separator();
        if ui.button("Activate").clicked() {
            self.activate_families(&names);
            ui.close();
        }
        if ui.button("Deactivate").clicked() {
            self.deactivate_families(&names);
            ui.close();
        }
        ui.separator();
        if ui.button("Pin to compare   P").clicked() {
            if let Some(a) = self.current_face() {
                self.toggle_pin(self.snap.faces[a as usize].face_id);
            }
            ui.close();
        }
    }

    pub(crate) fn main_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Settings…").clicked() {
            self.dialogs.settings = true;
            self.dialogs.default_text_edit = self.default_text.clone();
            ui.close();
        }
        if ui.button("Tags…").clicked() {
            self.dialogs.tags = true;
            ui.close();
        }
        if ui.button("Tag palette   T").clicked() {
            self.dialogs.palette = !self.dialogs.palette;
            ui.close();
        }
        if ui.button("Activated fonts…").clicked() {
            self.dialogs.activated = true;
            ui.close();
        }
        if ui.button("Unreadable files…").clicked() {
            self.dialogs.failed_list = self.db.failed_files().unwrap_or_default();
            self.dialogs.failed = true;
            ui.close();
        }
        ui.separator();
        if ui.button("Export tags and lists…").clicked() {
            ui.close();
            self.export_user_data();
        }
        if ui.button("Import tags and lists…").clicked() {
            ui.close();
            self.import_user_data();
        }
        if ui
            .button("Import Google Fonts tags…")
            .on_hover_text("Reads tags/all/families.csv from a copy of github.com/google/fonts and tags the families it names.")
            .clicked()
        {
            ui.close();
            self.import_seed_tags();
        }
        ui.separator();
        if ui.button("Scan again").clicked() {
            self.rescan();
            ui.close();
        }
        if ui.button(if self.dark { "Light ground" } else { "Dark ground" }).clicked() {
            self.dark = !self.dark;
            let ctx = ui.ctx().clone();
            self.apply_theme(&ctx);
            self.save_setting("theme", if self.dark { "dark" } else { "light" });
            ui.close();
        }
        if ui.button("About Typothek").clicked() {
            self.dialogs.about = true;
            ui.close();
        }
    }

    /// Opens the export dialog for a project.
    pub(crate) fn begin_export(&mut self, list: i64) {
        let items = self.export_plan(list);
        let name = self.user.lists.iter().find(|l| l.id == list).map(|l| l.name.clone()).unwrap_or_default();
        self.dialogs.export = Some(ExportDialog { name, items });
    }
}

/// "1 family" or "3 families".
fn families_text(n: usize) -> String {
    if n == 1 { "1 family".to_string() } else { format!("{n} families") }
}
