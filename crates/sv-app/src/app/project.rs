//! Projects: new, open, import a part, save (`.strainvue`), export, and the home screen.

use super::*;
use crate::theme::{self, TEXT_DIM};
use eframe::egui::{CornerRadius, Margin, RichText};
use sv_core::project as proj;
use super::dialogs::DialogFor;

/// Something the user asked for that would throw away unsaved changes.
#[derive(Clone)]
pub(super) enum Pending {
    New,
    Open(Option<PathBuf>),
    Home,
    /// Close the window.
    Quit,
}

/// A project with no part yet: a material, nothing held, nothing loaded.
pub(super) fn empty_study() -> Study {
    let mut s = demo_study();
    s.study.name = "Untitled".into();
    s.geometry = Geometry::File { path: PathBuf::new() };
    s.constraints.clear();
    s.loads.clear();
    s
}

/// `placement` moved so the part rests on the floor (z = 0), centred over the origin.
pub(super) fn resting_placement(raw: &Mesh, placement: sv_core::study::Placement) -> sv_core::study::Placement {
    let mut p = placement;
    p.offset = [0.0; 3];
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for n in &raw.nodes {
        let q = p.apply(*n);
        for k in 0..3 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    if lo[0].is_finite() {
        p.offset = [-(lo[0] + hi[0]) * 0.5, -(lo[1] + hi[1]) * 0.5, -lo[2]];
    }
    p
}

/// What a file opens as.
fn is_study(path: &Path) -> bool {
    let n = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    proj::is_project(path) || n.ends_with(".toml")
}

pub(super) const PART_EXTS: [&str; 8] = ["step", "stp", "iges", "igs", "brep", "stl", "3mf", "msh"];

impl App {
    /// The part file is set (a project can exist before anything is imported).
    pub(super) fn has_part(&self) -> bool {
        match &self.study.geometry {
            Geometry::File { path } => !path.as_os_str().is_empty(),
            _ => true,
        }
    }

    /// Ask first when unsaved work would be lost; otherwise do it now.
    pub(super) fn request(&mut self, what: Pending, ctx: &egui::Context) {
        if self.in_project && self.dirty {
            self.pending = Some(what);
        } else {
            self.run_pending(what, ctx);
        }
    }

    pub(super) fn run_pending(&mut self, what: Pending, ctx: &egui::Context) {
        // Whatever happens next, the open project's changes were saved or let go.
        self.autosave_clear();
        match what {
            Pending::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Pending::New => self.new_project(),
            Pending::Home => self.close_project(),
            Pending::Open(Some(p)) => self.open_path(&p, ctx),
            Pending::Open(None) => {
                if self.dialog_open() {
                    return;
                }
                let d = rfd::AsyncFileDialog::new()
                    .add_filter("StrainVue project", &[proj::EXTENSION, proj::LEGACY_EXTENSION, "toml"])
                    .add_filter("Part to import", &PART_EXTS)
                    .pick_file();
                self.spawn_dialog(DialogFor::Open, d, ctx);
            }
        }
    }

    fn reset_session(&mut self) {
        self.ramp.reset();
        self.display = Display::Setup;
        self.tool = Tool::Setup;
        self.face_sel.clear();
        self.split_draft = None;
        self.picking = false;
        self.selected = None;
        self.lay_flat = false;
        self.measure_picks.clear();
        self.measure_hover = None;
        self.results = None;
        self.modal = None;
        self.thermal = None;
        self.buckling = None;
        self.buckling_view = None;
        self.field_values = None;
        self.stale = false;
        self.error = None;
    }

    pub(super) fn new_project(&mut self) {
        self.reset_session();
        self.study = empty_study();
        self.study.mesh.size = self.settings.default_element_size;
        self.choose_type = self.ask_type_on_new;
        self.project_path = None;
        self.project_name = "Untitled".into();
        self.model = None;
        self.in_project = true;
        self.dirty = false;
        self.status = "New project: import a part".into();
        self.history.reset(&self.study);
    }

    fn close_project(&mut self) {
        self.reset_session();
        self.model = None;
        self.in_project = false;
        self.dirty = false;
        self.project_path = None;
        self.status = "Create or open a project".into();
    }

    /// Open a project or study file, or import a part (into the open project, or a new one).
    pub(super) fn open_path(&mut self, path: &Path, ctx: &egui::Context) {
        if is_study(path) {
            self.open_project_file(path, ctx);
        } else {
            // A part on its own: a new project around it.
            self.new_project();
            self.import_part(path, ctx);
        }
    }

    fn open_project_file(&mut self, path: &Path, ctx: &egui::Context) {
        let project = match proj::open(path) {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(format!("Could not open {}: {e:#}", path.display()));
                return;
            }
        };
        self.remember(path);
        self.reset_session();
        let mut s = project.study;
        // Where the solver runs is an app setting (Settings → Acceleration), not a
        // project's: older projects that chose a device follow the setting now.
        s.solver.device = "auto".into();
        // An older load-test study: its test load becomes a weight.
        if let Some(lt) = s.load_test.take()
            && s.loads.is_empty()
        {
            s.loads.push(Load::Weight {
                name: None,
                on: lt.on,
                mass: lt.target_kg,
                direction: lt.direction,
                via_bolt: lt.through_bolt,
            });
            if lt.self_weight {
                s.loads.push(Load::Gravity { name: Some("own weight".into()), vector: [0.0, 0.0, -9806.65] });
            }
        }
        self.study = s;
        self.base_dir = project.base;
        // Only real project files are saved back in place; a study opened from elsewhere
        // (an example) becomes a new project on its first save.
        self.project_path = proj::is_project(path).then(|| path.to_path_buf());
        self.project_name = proj::name_of(path);
        self.in_project = true;
        self.dirty = false;
        self.model = None;
        self.history.reset(&self.study);
        match project.mesh {
            Some(mesh) => {
                self.status = format!("Opened {}", self.project_name);
                self.install_model(mesh, true);
            }
            None if self.has_part() => self.rebuild_model(ctx),
            None => {}
        }
    }

    /// Bring a part into the project: it is copied in, meshed, set on the floor, and the
    /// Place tool opens so it can be turned the right way up.
    pub(super) fn import_part(&mut self, path: &Path, ctx: &egui::Context) {
        // A project or study picked here is opened as a project, not read as geometry.
        if is_study(path) {
            return self.request(Pending::Open(Some(path.to_path_buf())), ctx);
        }
        let (base, file) = match proj::stage_part(path) {
            Ok(v) => v,
            Err(e) => {
                self.error = Some(format!("Could not import {}: {e:#}", path.display()));
                return;
            }
        };
        let had_part = self.has_part();
        self.reset_session();
        if had_part {
            // Faces of the old part mean nothing on the new one.
            self.study.constraints.clear();
            self.study.loads.retain(|l| matches!(l, Load::Gravity { .. }));
            self.study.thermal_bcs.clear();
        }
        self.study.geometry = Geometry::File { path: file };
        self.study.placement = Default::default();
        self.base_dir = base;
        if self.project_name == "Untitled" {
            self.project_name = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        }
        self.study.study.name = self.project_name.clone();
        self.dirty = true;
        self.autoplace = true;
        self.tool = Tool::Place;
        self.history.reset(&self.study);
        self.rebuild_model(ctx);
    }

    pub(super) fn import_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog_open() {
            return;
        }
        let d = rfd::AsyncFileDialog::new().add_filter("Part", &PART_EXTS).pick_file();
        self.spawn_dialog(DialogFor::Import, d, ctx);
    }

    pub(super) fn save(&mut self, save_as: bool, ctx: &egui::Context) {
        self.save_then(save_as, None, ctx);
    }

    /// Save (asking where, if the project has no file yet or `save_as`), then do `then`.
    fn save_then(&mut self, save_as: bool, then: Option<Pending>, ctx: &egui::Context) {
        match (&self.project_path, save_as) {
            (Some(p), false) => {
                let p = p.clone();
                self.save_to(&p);
                if let Some(what) = then
                    && !self.dirty
                {
                    self.run_pending(what, ctx);
                }
            }
            _ if self.dialog_open() => {}
            _ => {
                let d = rfd::AsyncFileDialog::new()
                    .add_filter("StrainVue project", &[proj::EXTENSION])
                    .set_file_name(format!("{}.{}", self.project_name, proj::EXTENSION))
                    .save_file();
                self.spawn_dialog(DialogFor::Save(then), d, ctx);
            }
        }
    }

    /// Save the project to `path` (also used by tests).
    pub fn save_to(&mut self, path: &Path) {
        self.study.study.name = proj::name_of(path);
        let raw = self.model.as_ref().map(|m| m.raw.clone());
        match proj::save(path, &self.study, &self.base_dir, raw.as_deref()) {
            Ok(()) => {
                self.project_name = proj::name_of(path);
                self.project_path = Some(path.to_path_buf());
                self.dirty = false;
                self.autosave_clear();
                self.status = format!("Saved {}", path.display());
                self.remember(path);
            }
            Err(e) => self.error = Some(format!("Save failed: {e:#}")),
        }
    }

    /// File names for exports start with the project name and say what they show.
    pub(super) fn export_stem(&self) -> String {
        let what = match self.tool {
            Tool::Check => "check",
            Tool::Break => "breaking test",
            Tool::Place => "placement",
            Tool::Material => "material",
            Tool::Measure => "measure",
            Tool::Setup => "setup",
        };
        format!("{} - {what}", self.project_name)
    }

    pub(super) fn export_png(&mut self, ctx: &egui::Context) {
        if self.dialog_open() {
            return;
        }
        let d = rfd::AsyncFileDialog::new()
            .add_filter("PNG image", &["png"])
            .set_file_name(format!("{}.png", self.export_stem()))
            .save_file();
        self.spawn_dialog(DialogFor::ExportPng, d, ctx);
    }

    pub(super) fn write_png(&mut self, path: &Path) {
        match self.renderer.read_rgba().and_then(|(w, h, px)| sv_render::write_png(path, w, h, &px)) {
            Ok(()) => self.status = format!("Saved {}", path.display()),
            Err(e) => self.error = Some(format!("PNG export failed: {e:#}")),
        }
    }

    /// Results for ParaView: a folder named after the project.
    pub(super) fn export_vtu(&mut self, ctx: &egui::Context) {
        if self.dialog_open() {
            return;
        }
        let d = rfd::AsyncFileDialog::new().set_title("Export results into folder").pick_folder();
        self.spawn_dialog(DialogFor::ExportVtu, d, ctx);
    }

    pub(super) fn write_vtu(&mut self, parent: &Path) {
        let dir = parent.join(format!("{} results", self.project_name));
        let result = if let Some(run) = &self.modal {
            sv_core::write_modal_outputs(&dir, run).map(|p| (p, serde_json::to_string_pretty(&run.summary)))
        } else if let Some(run) = &self.results {
            sv_core::write_outputs(&dir, run).map(|p| (p, serde_json::to_string_pretty(&run.summary)))
        } else {
            return;
        };
        match result {
            Ok((_, summary)) => {
                let _ = std::fs::write(dir.join("summary.json"), summary.unwrap_or_default());
                self.status = format!("Exported to {}", dir.display());
            }
            Err(e) => self.error = Some(format!("Export failed: {e:#}")),
        }
    }

    /// Window title: project name, a dot when unsaved.
    pub(super) fn update_title(&mut self, ctx: &egui::Context) {
        let t = if self.in_project {
            format!("{}{} — StrainVue", self.project_name, if self.dirty { " •" } else { "" })
        } else {
            "StrainVue".into()
        };
        if t != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(t.clone()));
            self.title = t;
        }
    }

    /// "Save changes?" when a pending action would discard them.
    pub(super) fn pending_dialog(&mut self, ctx: &egui::Context) {
        let Some(what) = self.pending.clone() else { return };
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.label(
                RichText::new(format!("Save changes to “{}”?", self.project_name))
                    .size(14.0)
                    .family(theme::semibold())
                    .color(Color32::WHITE),
            );
            ui.add_space(4.0);
            ui.label(RichText::new("Your changes are lost if you don't save them.").color(TEXT_DIM));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "Save", true).clicked() {
                    answer = Some(0);
                }
                if ui.button("Don't save").clicked() {
                    answer = Some(1);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        answer = Some(2);
                    }
                });
            });
        });
        match answer {
            Some(0) => {
                self.pending = None;
                self.save_then(false, Some(what), ctx);
            }
            Some(1) => {
                self.pending = None;
                self.dirty = false;
                self.run_pending(what, ctx);
            }
            Some(_) => self.pending = None,
            None => {}
        }
    }

    // ---------- home screen ----------

    /// Full window when no project is open: start something, or pick up where you left off.
    /// Viewport of a project that has no part yet.
    pub(super) fn import_prompt(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let card = Rect::from_center_size(rect.center(), Vec2::new(420.0f32.min(rect.width() - 40.0), 190.0));
        ui.painter().rect_stroke(
            card,
            CornerRadius::same(theme::RADIUS),
            Stroke::new(if hovering { 2.0 } else { 1.0 }, if hovering { theme::ACCENT } else { theme::BORDER_STRONG }),
            egui::StrokeKind::Inside,
        );
        let mut c = ui.new_child(
            egui::UiBuilder::new().max_rect(card.shrink(26.0)).layout(egui::Layout::top_down(egui::Align::Center)),
        );
        c.label(RichText::new("Import a part").size(18.0).family(theme::semibold()).color(Color32::WHITE));
        c.add_space(4.0);
        c.label(RichText::new("Drop a STEP, IGES, STL or 3MF file here.").color(TEXT_DIM));
        c.add_space(14.0);
        if theme::primary_button(&mut c, "Import part…", true).clicked() {
            self.import_dialog(&ctx);
        }
        let _ = Margin::ZERO;
    }
}
