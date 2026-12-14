//! Windows that open over the main view: settings, tag editor, tag palette,
//! activated fonts, project details, export, first run.

use std::collections::HashMap;

use eframe::egui;
use typothek_core::activate::{self, Mode};
use typothek_core::license;
use typothek_core::user;

use crate::actions::ExportItem;
use crate::app::App;

pub enum NameAction {
    /// Kind, and whether the selection goes into the new list.
    NewList(String, bool),
    RenameList(i64),
    SmartList,
    NewGroup,
    RenameGroup(i64),
    NewTag(i64),
    RenameTag(i64),
}

pub struct NameDialog {
    pub title: String,
    pub value: String,
    pub action: NameAction,
    focus: bool,
}

impl NameDialog {
    pub fn new(title: &str, value: &str, action: NameAction) -> NameDialog {
        NameDialog { title: title.to_string(), value: value.to_string(), action, focus: true }
    }
}

pub struct ProjectDialog {
    pub id: i64,
    pub name: String,
    pub notes: String,
    pub folder: String,
}

pub struct ExportDialog {
    pub name: String,
    pub items: Vec<ExportItem>,
}

#[derive(Default)]
pub struct Dialogs {
    pub first_run: bool,
    pub palette: bool,
    pub palette_group: usize,
    pub settings: bool,
    pub tags: bool,
    pub activated: bool,
    pub failed: bool,
    pub about: bool,
    pub name: Option<NameDialog>,
    pub project: Option<ProjectDialog>,
    pub export: Option<ExportDialog>,
    pub failed_list: Vec<(String, String)>,
    pub default_text_edit: String,
    /// Text typed into the "Find" field of a long filter group.
    pub group_filter: HashMap<String, String>,
}

impl Dialogs {
    /// A window that takes the keyboard is open.
    pub fn any_open(&self) -> bool {
        self.first_run || self.settings || self.tags || self.name.is_some() || self.project.is_some() || self.export.is_some()
    }
}

impl App {
    pub(crate) fn show_dialogs(&mut self, ctx: &egui::Context) {
        self.name_dialog(ctx);
        self.project_dialog(ctx);
        self.export_dialog(ctx);
        self.settings_dialog(ctx);
        self.tags_dialog(ctx);
        self.palette_window(ctx);
        self.activated_dialog(ctx);
        self.simple_dialogs(ctx);
        self.first_run_dialog(ctx);
    }

    fn name_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialogs.name.take() else { return };
        let mut open = true;
        let mut done = false;
        egui::Window::new(d.title.clone())
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -80.0])
            .open(&mut open)
            .show(ctx, |ui| {
                let edit = ui.add(egui::TextEdit::singleline(&mut d.value).hint_text("Name").desired_width(260.0));
                if std::mem::take(&mut d.focus) {
                    edit.request_focus();
                }
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    if (ui.add_enabled(!d.value.trim().is_empty(), egui::Button::new("OK")).clicked() || enter)
                        && !d.value.trim().is_empty()
                    {
                        done = true;
                    }
                });
            });
        if done {
            let name = d.value.trim().to_string();
            let result = match &d.action {
                NameAction::NewList(kind, add) => user::create_list(&self.db, kind, &name, "").and_then(|id| {
                    if *add {
                        let names = self.sel_names();
                        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                        user::add_to_list(&self.db, id, &refs)?;
                    }
                    Ok(())
                }),
                NameAction::RenameList(id) => user::rename_list(&self.db, *id, &name),
                NameAction::SmartList => {
                    let filter = self.index.filter_to_text(&self.filter);
                    user::create_list(&self.db, "smart", &name, &filter).map(|_| ())
                }
                NameAction::NewGroup => user::create_group(&self.db, &name).map(|_| ()),
                NameAction::RenameGroup(id) => user::rename_group(&self.db, *id, &name),
                NameAction::NewTag(group) => user::create_tag(&self.db, *group, &name).map(|_| ()),
                NameAction::RenameTag(id) => user::rename_tag(&self.db, *id, &name),
            };
            match result {
                Ok(()) => self.refresh_user(),
                Err(e) => self.status = format!("That did not work: {e}"),
            }
        } else if open {
            self.dialogs.name = Some(d);
        }
    }

    fn project_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialogs.project.take() else { return };
        let mut open = true;
        let mut save = false;
        egui::Window::new(format!("Project: {}", d.name)).collapsible(false).open(&mut open).default_width(420.0).show(
            ctx,
            |ui| {
                ui.label("Notes");
                ui.add(egui::TextEdit::multiline(&mut d.notes).desired_rows(5).desired_width(f32::INFINITY));
                ui.label("Project folder");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut d.folder).desired_width(300.0));
                    if ui.button("Browse…").clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            d.folder = dir.to_string_lossy().into_owned();
                        }
                    }
                });
                ui.add_space(6.0);
                if ui.button("Save").clicked() {
                    save = true;
                }
            },
        );
        if save {
            let _ = user::set_list_details(&self.db, d.id, &d.notes, &d.folder);
            self.refresh_user();
        } else if open {
            self.dialogs.project = Some(d);
        }
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dialogs.export.take() else { return };
        let mut open = true;
        let mut choice: Option<bool> = None;
        let flagged: Vec<&ExportItem> = d.items.iter().filter(|i| !license::is_open(i.license)).collect();
        egui::Window::new(format!("Export fonts of \"{}\"", d.name)).collapsible(false).open(&mut open).default_width(520.0).show(
            ctx,
            |ui| {
                ui.label(format!("{} font files will be copied, with a license report (LICENSES.txt).", d.items.len()));
                if !flagged.is_empty() {
                    ui.add_space(6.0);
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("{} files have no license that clearly allows passing them on:", flagged.len()),
                    );
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        for item in &flagged {
                            ui.label(format!(
                                "{} — {} — {}",
                                item.family,
                                license::CLASSES[item.license as usize].1,
                                std::path::Path::new(&item.path).file_name().unwrap_or_default().to_string_lossy()
                            ));
                        }
                    });
                }
                ui.add_space(6.0);
                ui.weak("The license shown is detected automatically. It is a hint, not legal advice.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(!d.items.is_empty(), egui::Button::new("Copy all…")).clicked() {
                        choice = Some(false);
                    }
                    if !flagged.is_empty() && ui.button("Copy only fonts with an open license…").clicked() {
                        choice = Some(true);
                    }
                });
            },
        );
        if let Some(only_open) = choice {
            if let Some(dest) = rfd::FileDialog::new().set_title("Copy the fonts to").pick_folder() {
                self.run_export(&d.name, &d.items, &dest, only_open);
                return;
            }
        }
        if open {
            self.dialogs.export = Some(d);
        }
    }

    fn settings_dialog(&mut self, ctx: &egui::Context) {
        if !self.dialogs.settings {
            return;
        }
        let mut open = true;
        let mut remove = None;
        let mut add = false;
        egui::Window::new("Settings").collapsible(false).open(&mut open).default_width(560.0).show(ctx, |ui| {
            ui.strong("Font folders");
            for s in &self.sources {
                ui.horizontal(|ui| {
                    ui.label(s.path.to_string_lossy());
                    match s.kind.as_str() {
                        "system" => {
                            ui.weak("Windows, read-only");
                        }
                        "user" => {
                            ui.weak("installed for you, read-only");
                        }
                        _ => {
                            if !s.path.is_dir() {
                                ui.colored_label(ui.visuals().warn_fg_color, "not available");
                            }
                            if ui.small_button("Remove").on_hover_text("Takes the folder out of the library. No file is deleted.").clicked() {
                                remove = Some(s.id);
                            }
                        }
                    }
                });
            }
            ui.horizontal(|ui| {
                if ui.button("Add folder…").clicked() {
                    add = true;
                }
                if ui.button("Scan again").clicked() {
                    let _ = self.bg_cmd.send(crate::app::BgCmd::Rescan);
                }
            });
            ui.weak("Typothek reads font files where they are. It never moves, changes or deletes them.");

            ui.add_space(10.0);
            ui.strong("Preview");
            ui.horizontal(|ui| {
                ui.label("Default text");
                if ui
                    .add(egui::TextEdit::singleline(&mut self.dialogs.default_text_edit).desired_width(340.0))
                    .lost_focus()
                    && !self.dialogs.default_text_edit.trim().is_empty()
                {
                    self.default_text = self.dialogs.default_text_edit.clone();
                    self.save_setting("default_text", &self.default_text);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Memory for previews");
                if ui.add(egui::Slider::new(&mut self.cache_mb, 32..=1024).suffix(" MB")).drag_stopped() {
                    self.previews.set_limit(self.cache_mb as usize * 1024 * 1024);
                    self.save_setting("cache_mb", &self.cache_mb.to_string());
                }
            });

            ui.add_space(10.0);
            ui.strong("Activation");
            let mode = self.mode;
            ui.radio_value(&mut self.mode, Mode::Session, "Until sign-out — the fonts are gone after you sign out or restart");
            ui.radio_value(&mut self.mode, Mode::Permanent, "Permanent — the fonts stay until you deactivate them");
            if self.mode != mode {
                self.save_setting("activation_mode", self.mode.as_str());
            }
            if ui
                .checkbox(&mut self.deactivate_previous, "Activating a project deactivates the project activated before")
                .changed()
            {
                self.save_setting("deactivate_previous", if self.deactivate_previous { "1" } else { "0" });
            }

            ui.add_space(10.0);
            ui.strong("Appearance");
            ui.horizontal(|ui| {
                let dark = self.dark;
                ui.radio_value(&mut self.dark, true, "Dark");
                ui.radio_value(&mut self.dark, false, "Light");
                if self.dark != dark {
                    let ctx = ui.ctx().clone();
                    self.apply_theme(&ctx);
                    self.save_setting("theme", if self.dark { "dark" } else { "light" });
                }
            });
            ui.horizontal(|ui| {
                ui.label("Size of the interface");
                if ui
                    .add(egui::Slider::new(&mut self.ui_scale, 0.75..=2.0).step_by(0.05).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)))
                    .drag_stopped()
                {
                    ui.ctx().set_zoom_factor(self.ui_scale);
                    self.save_setting("ui_scale", &format!("{:.2}", self.ui_scale));
                }
            });
        });
        self.dialogs.settings = open;
        if add {
            self.add_source_folder();
        }
        if let Some(id) = remove {
            self.remove_source(id);
        }
    }

    fn tags_dialog(&mut self, ctx: &egui::Context) {
        if !self.dialogs.tags {
            return;
        }
        let mut open = true;
        let mut act: Option<Box<dyn FnOnce(&mut App)>> = None;
        let groups = self.user.groups.clone();
        let tags = self.user.tags.clone();
        egui::Window::new("Tags").collapsible(false).open(&mut open).default_width(560.0).default_height(560.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("New group…").clicked() {
                    self.dialogs.name = Some(NameDialog::new("New tag group", "", NameAction::NewGroup));
                }
                ui.weak("Right-click a tag to rename, merge, move or delete it.");
            });
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for g in &groups {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.strong(&g.name);
                        if ui.small_button("+ tag").clicked() {
                            self.dialogs.name = Some(NameDialog::new(&format!("New tag in {}", g.name), "", NameAction::NewTag(g.id)));
                        }
                        if ui.small_button("Rename").clicked() {
                            self.dialogs.name = Some(NameDialog::new("Rename group", &g.name, NameAction::RenameGroup(g.id)));
                        }
                        let gid = g.id;
                        if ui.small_button("Delete").on_hover_text("Deletes the group and all its tags").clicked() {
                            act = Some(Box::new(move |app| {
                                let _ = user::delete_group(&app.db, gid);
                            }));
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for t in tags.iter().filter(|t| t.group_id == Some(g.id)) {
                            let n = self.index.tag_option(t.id).map_or(0, |o| {
                                (0..self.snap.families.len() as u32).filter(|f| self.index.has(*f, o)).count()
                            });
                            let resp = ui.button(format!("{}  {}", t.name, n));
                            let (tid, tname) = (t.id, t.name.clone());
                            resp.context_menu(|ui| {
                                if ui.button("Rename…").clicked() {
                                    self.dialogs.name = Some(NameDialog::new("Rename tag", &tname, NameAction::RenameTag(tid)));
                                    ui.close();
                                }
                                ui.menu_button("Merge into", |ui| {
                                    for other in tags.iter().filter(|o| o.id != tid && o.group_id == Some(g.id)) {
                                        let oid = other.id;
                                        if ui.button(&other.name).clicked() {
                                            act = Some(Box::new(move |app| {
                                                let _ = user::merge_tags(&app.db, tid, oid);
                                            }));
                                            ui.close();
                                        }
                                    }
                                });
                                ui.menu_button("Move to group", |ui| {
                                    for other in groups.iter().filter(|o| o.id != g.id) {
                                        let oid = other.id;
                                        if ui.button(&other.name).clicked() {
                                            act = Some(Box::new(move |app| {
                                                let _ = user::move_tag(&app.db, tid, oid);
                                            }));
                                            ui.close();
                                        }
                                    }
                                });
                                if ui.button("Delete").clicked() {
                                    act = Some(Box::new(move |app| {
                                        let _ = user::delete_tag(&app.db, tid);
                                    }));
                                    ui.close();
                                }
                            });
                        }
                    });
                }
            });
        });
        self.dialogs.tags = open;
        if let Some(f) = act {
            f(self);
            self.refresh_user();
        }
    }

    fn palette_window(&mut self, ctx: &egui::Context) {
        if !self.dialogs.palette {
            return;
        }
        let mut open = true;
        let mut pick = None;
        let groups = self.user.groups.clone();
        if self.dialogs.palette_group >= groups.len() {
            self.dialogs.palette_group = 0;
        }
        egui::Window::new("Tag palette").open(&mut open).default_width(240.0).resizable(false).show(ctx, |ui| {
            egui::ComboBox::from_id_salt("palette-group")
                .selected_text(groups.get(self.dialogs.palette_group).map_or("", |g| g.name.as_str()))
                .show_ui(ui, |ui| {
                    for (i, g) in groups.iter().enumerate() {
                        ui.selectable_value(&mut self.dialogs.palette_group, i, &g.name);
                    }
                });
            ui.weak(format!("{} families selected. Keys 1 to 9 and 0 tag them.", self.selection.len()));
            for (i, (id, name)) in self.palette_tags().into_iter().enumerate() {
                let (have, total) = self.tag_state(id);
                let key = match i {
                    0..=8 => format!("{}", i + 1),
                    9 => "0".to_string(),
                    _ => " ".to_string(),
                };
                let state = if total == 0 || have == 0 { "" } else if have == total { "  ✔" } else { "  –" };
                if ui.add(egui::Button::selectable(have > 0 && have == total, format!("{key}   {name}{state}"))).clicked() {
                    pick = Some(id);
                }
            }
        });
        self.dialogs.palette = open;
        if let Some(id) = pick {
            self.tag_selection(id, None);
        }
    }

    fn activated_dialog(&mut self, ctx: &egui::Context) {
        if !self.dialogs.activated {
            return;
        }
        let mut open = true;
        let mut off: Option<Vec<String>> = None;
        let mut rows: Vec<(String, String)> = self.user.activations.iter().map(|(p, m)| (p.clone(), m.clone())).collect();
        rows.sort();
        egui::Window::new("Activated fonts").collapsible(false).open(&mut open).default_width(640.0).default_height(420.0).show(
            ctx,
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("Typothek has activated {} font files.", rows.len()));
                    if ui.add_enabled(!rows.is_empty(), egui::Button::new("Deactivate all")).clicked() {
                        off = Some(rows.iter().map(|r| r.0.clone()).collect());
                    }
                });
                let ours: std::collections::HashSet<String> = rows.iter().map(|r| r.0.to_lowercase()).collect();
                let others = activate::user_registry_fonts().iter().filter(|(_, p)| !ours.contains(&p.to_lowercase())).count();
                ui.weak(format!(
                    "{others} more fonts are installed for your account by Windows or other programs. Typothek does not touch those."
                ));
                ui.weak("Some programs read the list of fonts only when they start. If an activated font does not show up, restart that program.");
                ui.separator();
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for (path, mode) in &rows {
                        ui.horizontal(|ui| {
                            if ui.small_button("Deactivate").clicked() {
                                off = Some(vec![path.clone()]);
                            }
                            ui.weak(if mode == "permanent" { "permanent" } else { "until sign-out" });
                            if !std::path::Path::new(path).is_file() {
                                ui.colored_label(ui.visuals().warn_fg_color, "not available");
                            }
                            ui.label(path);
                        });
                    }
                });
            },
        );
        self.dialogs.activated = open;
        if let Some(paths) = off {
            let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
            match activate::deactivate(&self.db, &refs) {
                Ok(n) => self.status = format!("Deactivated {n} font files"),
                Err(e) => self.status = format!("Deactivation failed: {e}"),
            }
            self.refresh_user();
        }
    }

    fn simple_dialogs(&mut self, ctx: &egui::Context) {
        if self.dialogs.failed {
            let mut open = true;
            egui::Window::new("Unreadable files").open(&mut open).default_width(640.0).default_height(360.0).show(ctx, |ui| {
                ui.label(format!("{} files in your font folders could not be read as fonts.", self.dialogs.failed_list.len()));
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for (path, error) in &self.dialogs.failed_list {
                        ui.label(path);
                        ui.weak(format!("    {error}"));
                    }
                });
            });
            self.dialogs.failed = open;
        }
        if self.dialogs.about {
            let mut open = true;
            egui::Window::new("About Typothek").collapsible(false).resizable(false).open(&mut open).show(ctx, |ui| {
                ui.heading("Typothek");
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.label("An open-source font manager for Windows.");
                ui.add_space(6.0);
                ui.label("Open source under the MIT license.");
                ui.weak("License information about fonts is detected automatically.\nIt is a hint, not legal advice.");
            });
            self.dialogs.about = open;
        }
    }

    fn first_run_dialog(&mut self, ctx: &egui::Context) {
        if !self.dialogs.first_run {
            return;
        }
        let mut start = false;
        let mut add = false;
        egui::Window::new("Welcome to Typothek")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_width(520.0);
                ui.label("Typothek shows the fonts in the folders you give it. It reads them where they are and never moves, changes or deletes a font file.");
                ui.add_space(8.0);
                ui.strong("Font folders");
                for s in &self.sources {
                    ui.horizontal(|ui| {
                        ui.label(s.path.to_string_lossy());
                        if s.kind != "folder" {
                            ui.weak("Windows");
                        }
                    });
                }
                if ui.button("Add a folder with fonts…").clicked() {
                    add = true;
                }
                ui.add_space(8.0);
                ui.weak("You can add and remove folders later under Menu → Settings.");
                ui.add_space(8.0);
                if ui.button("Start").clicked() {
                    start = true;
                }
            });
        if add {
            self.add_source_folder();
        }
        if start {
            self.dialogs.first_run = false;
            self.save_setting("first_run_done", "1");
        }
    }
}
