//! Projects: new, open, import a part, save (`.strainvue`), export, and the home screen.

use super::*;
use crate::theme::{self, BORDER, TEXT, TEXT_DIM, TEXT_FAINT};
use eframe::egui::{Align2, CornerRadius, FontId, Margin, RichText};
use sv_core::project as proj;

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

pub(super) const PART_EXTS: [&str; 8] = ["step", "stp", "iges", "igs", "brep", "stl", "msh", "obj"];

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

    fn run_pending(&mut self, what: Pending, ctx: &egui::Context) {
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
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("StrainVue project", &[proj::EXTENSION, proj::LEGACY_EXTENSION, "toml"])
                    .add_filter("Part to import", &PART_EXTS)
                    .pick_file()
                {
                    self.open_path(&p, ctx);
                }
            }
        }
    }

    fn reset_session(&mut self) {
        self.ramp.reset();
        self.display = Display::Setup;
        self.tool = Tool::Setup;
        self.face_sel.clear();
        self.picking = false;
        self.selected = None;
        self.lay_flat = false;
        self.measure.clear();
        self.measure_face = None;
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
        if let Some(p) = rfd::FileDialog::new().add_filter("Part", &PART_EXTS).pick_file() {
            if !self.in_project {
                self.new_project();
            }
            self.import_part(&p, ctx);
        }
    }

    pub(super) fn save(&mut self, save_as: bool) {
        let path = match (&self.project_path, save_as) {
            (Some(p), false) => Some(p.clone()),
            _ => rfd::FileDialog::new()
                .add_filter("StrainVue project", &[proj::EXTENSION])
                .set_file_name(format!("{}.{}", self.project_name, proj::EXTENSION))
                .save_file(),
        };
        let Some(mut path) = path else { return };
        if !proj::is_project(&path) {
            path.set_extension(proj::EXTENSION);
        }
        self.save_to(&path);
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
            Tool::Measure => "measure",
            Tool::Setup => "setup",
        };
        format!("{} - {what}", self.project_name)
    }

    pub(super) fn export_png(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PNG image", &["png"])
            .set_file_name(format!("{}.png", self.export_stem()))
            .save_file()
        else {
            return;
        };
        match self.renderer.read_rgba().and_then(|(w, h, px)| sv_render::write_png(&path, w, h, &px)) {
            Ok(()) => self.status = format!("Saved {}", path.display()),
            Err(e) => self.error = Some(format!("PNG export failed: {e:#}")),
        }
    }

    /// Results for ParaView: a folder named after the project.
    pub(super) fn export_vtu(&mut self) {
        let Some(parent) = rfd::FileDialog::new().set_title("Export results into folder").pick_folder() else {
            return;
        };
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
                self.save(false);
                if !self.dirty {
                    self.pending = None;
                    self.run_pending(what, ctx);
                }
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
    pub(super) fn home_screen(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, theme::BG_APP);
        let card = Rect::from_center_size(
            rect.center(),
            Vec2::new(760.0f32.min(rect.width() - 40.0), 460.0f32.min(rect.height() - 40.0)),
        );
        ui.painter().rect_filled(card, CornerRadius::same(6), theme::BG_BAR);
        ui.painter().rect_stroke(card, CornerRadius::same(6), Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);
        let split = card.left() + 300.0;
        ui.painter().vline(split, card.y_range().shrink(20.0), Stroke::new(1.0, BORDER));

        // Left: start.
        let mut left = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    card.min + Vec2::splat(28.0),
                    Pos2::new(split - 24.0, card.bottom() - 24.0),
                ))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        left.horizontal(|ui| {
            let (mark, _) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::hover());
            ui.painter().rect_filled(mark, CornerRadius::ZERO, theme::ACCENT);
            ui.painter().rect_filled(mark.shrink(6.0), CornerRadius::ZERO, theme::BG_BAR);
            ui.add_space(4.0);
            ui.label(RichText::new("StrainVue").size(22.0).family(theme::semibold()).color(Color32::WHITE));
        });
        left.label(RichText::new("Structural simulation for real parts").color(TEXT_DIM));
        left.add_space(22.0);
        let big = |ui: &mut egui::Ui, title: &str, hint: &str, primary: bool| {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
            let fill = match (primary, resp.hovered()) {
                (true, true) => theme::ACCENT_HOVER,
                (true, false) => theme::ACCENT,
                (false, true) => theme::BG_HOVER,
                (false, false) => theme::BG_ACTIVE,
            };
            let p = ui.painter();
            p.rect_filled(r, CornerRadius::same(theme::RADIUS), fill);
            p.text(
                r.left_top() + Vec2::new(14.0, 9.0),
                Align2::LEFT_TOP,
                title,
                FontId::proportional(14.5),
                Color32::WHITE,
            );
            p.text(
                r.left_top() + Vec2::new(14.0, 29.0),
                Align2::LEFT_TOP,
                hint,
                FontId::proportional(12.0),
                if primary { Color32::from_white_alpha(200) } else { TEXT_DIM },
            );
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
            ui.add_space(8.0);
            resp
        };
        if big(&mut left, "New project", "Empty project", true).clicked() {
            self.new_project();
        }
        if big(&mut left, "Import part…", "STEP, IGES, STL", false).clicked() {
            self.import_dialog(&ctx);
        }
        if big(&mut left, "Open project…", ".strainvue files", false).clicked() {
            self.run_pending(Pending::Open(None), &ctx);
        }
        left.add_space(6.0);
        left.label(RichText::new("Drop a file to open it.").size(12.0).color(TEXT_FAINT));
        let foot = Pos2::new(card.left() + 28.0, card.bottom() - 18.0);
        let r = ui.painter().text(
            foot,
            Align2::LEFT_BOTTOM,
            super::splash::COPYRIGHT,
            FontId::proportional(11.5),
            TEXT_FAINT,
        );
        let resp = ui.interact(r, egui::Id::unique("home_about"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, "About StrainVue"));
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("About StrainVue").clicked() {
            self.show_about = true;
        }

        // Right: recent projects and examples.
        let right_rect = Rect::from_min_max(Pos2::new(split + 24.0, card.top() + 28.0), card.max - Vec2::splat(24.0));
        let mut right =
            ui.new_child(egui::UiBuilder::new().max_rect(right_rect).layout(egui::Layout::top_down(egui::Align::Min)));
        right.set_clip_rect(right_rect.expand(2.0));
        let examples = super::ui::find_examples();
        let is_example = |p: &PathBuf| p.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "examples");
        let recent: Vec<PathBuf> = self.recent.iter().filter(|p| !is_example(p)).take(6).cloned().collect();
        let mut open = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut right, |ui| {
            theme::section(ui, "Recent projects");
            if recent.is_empty() {
                ui.label(RichText::new("Projects you save show up here.").size(12.0).color(TEXT_FAINT));
            }
            for p in &recent {
                let dir = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
                if theme::list_row(ui, false, &proj::name_of(p), &super::ui::short_dir(&dir), theme::ACCENT).clicked() {
                    open = Some(p.clone());
                }
            }
            ui.add_space(10.0);
            theme::section(ui, "Examples");
            for p in examples.iter().filter(|p| is_study(p)) {
                if theme::list_row(ui, false, &proj::name_of(p), "example", Color32::from_rgb(0x6B, 0x70, 0x78))
                    .clicked()
                {
                    open = Some(p.clone());
                }
            }
        });
        if let Some(p) = open {
            self.open_path(&p, &ctx);
        }
        let _ = TEXT;
    }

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
        c.label(RichText::new("Drop a STEP, IGES or STL file here.").color(TEXT_DIM));
        c.add_space(14.0);
        if theme::primary_button(&mut c, "Import part…", true).clicked() {
            self.import_dialog(&ctx);
        }
        let _ = Margin::ZERO;
    }
}
