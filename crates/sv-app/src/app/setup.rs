//! Setup: the top bar, the setup list (left) and the properties of whatever is selected
//! (right). One workspace; Simple mode shows the everyday choices, Advanced shows all.

use super::widgets;
use super::*;
use crate::theme::{self, BG_BAR, DANGER, TEXT, TEXT_DIM, TEXT_FAINT, WARN};
use eframe::egui::{Align2, CornerRadius, FontId, Margin, RichText};
use sv_core::study::ThermalBcSpec as TB;

pub(super) const C_SUPPORT: Color32 = Color32::from_rgb(0x4C, 0x9A, 0xE6);
pub(super) const C_LOAD: Color32 = Color32::from_rgb(0xF0, 0x9A, 0x3A);
pub(super) const C_HEAT: Color32 = Color32::from_rgb(0xE0, 0x5A, 0x4A);

/// One kind of support or load the user can add.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Fixed,
    Screw,
    RestsOn,
    Sliding,
    Moved,
    Weight,
    Force,
    Pressure,
    BoltForce,
    Traction,
}

impl Kind {
    pub const SUPPORTS: [Kind; 5] = [Kind::Fixed, Kind::Screw, Kind::RestsOn, Kind::Sliding, Kind::Moved];
    pub const LOADS: [Kind; 5] = [Kind::Weight, Kind::Force, Kind::Pressure, Kind::BoltForce, Kind::Traction];

    pub fn advanced_only(self) -> bool {
        matches!(self, Kind::Sliding | Kind::Moved | Kind::BoltForce | Kind::Traction)
    }
    pub fn needs_hole(self) -> bool {
        matches!(self, Kind::Screw | Kind::BoltForce)
    }
    pub fn title(self) -> &'static str {
        match self {
            Kind::Fixed => "Fixed",
            Kind::Screw => "Screw",
            Kind::RestsOn => "Rests on",
            Kind::Sliding => "Sliding",
            Kind::Moved => "Moved",
            Kind::Weight => "Weight",
            Kind::Force => "Force",
            Kind::Pressure => "Pressure",
            Kind::BoltForce => "Bolt force",
            Kind::Traction => "Traction",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Kind::Fixed => "Glued, clamped or welded: cannot move",
            Kind::Screw => "A screw through this hole into a rigid wall",
            Kind::RestsOn => "Sits on a table or wall: pushed, can lift off",
            Kind::Sliding => "Slides along the face, never through it (symmetry)",
            Kind::Moved => "Moved by a set distance",
            Kind::Weight => "A mass in kg hanging on it",
            Kind::Force => "A push or pull in newtons",
            Kind::Pressure => "Pressure on the face (gas, fluid)",
            Kind::BoltForce => "A force carried by a bolt in this hole",
            Kind::Traction => "A force per area on the face",
        }
    }
    pub fn is_support(self) -> bool {
        Kind::SUPPORTS.contains(&self)
    }
    pub fn of_constraint(c: &Constraint) -> Kind {
        match c {
            Constraint::Fixed { .. } => Kind::Fixed,
            Constraint::Bolt { .. } => Kind::Screw,
            Constraint::Contact { .. } => Kind::RestsOn,
            Constraint::Frictionless { .. } => Kind::Sliding,
            Constraint::Displacement { .. } => Kind::Moved,
        }
    }
    pub fn of_load(l: &Load) -> Option<Kind> {
        Some(match l {
            Load::Weight { .. } => Kind::Weight,
            Load::Force { .. } => Kind::Force,
            Load::Pressure { .. } => Kind::Pressure,
            Load::Bolt { .. } => Kind::BoltForce,
            Load::Traction { .. } => Kind::Traction,
            Load::Gravity { .. } => return None,
        })
    }
}

fn len3(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

impl App {
    /// Make a support of `kind` on `on` (keeping the name).
    fn constraint_of(kind: Kind, name: Option<String>, on: Selector) -> Constraint {
        match kind {
            Kind::Screw => Constraint::Bolt { name, on, washer_diameter: None, preload: None, grade: None },
            Kind::RestsOn => Constraint::Contact { name, on },
            Kind::Sliding => Constraint::Frictionless { name, on },
            Kind::Moved => Constraint::Displacement { name, on, ux: Some(0.0), uy: None, uz: None },
            _ => Constraint::Fixed { name, on },
        }
    }

    /// Make a load of `kind` on `on`, keeping magnitude and direction where it makes sense.
    fn load_of(kind: Kind, name: Option<String>, on: Selector, dir: [f64; 3], newtons: f64) -> Load {
        let v = dir.map(|d| d * newtons);
        match kind {
            Kind::Weight => Load::Weight {
                name,
                on,
                mass: (newtons / sv_core::study::STANDARD_GRAVITY).max(0.001),
                direction: dir,
                via_bolt: false,
            },
            Kind::Pressure => Load::Pressure { name, on, value: 1.0 },
            Kind::BoltForce => Load::Bolt { name, on, vector: v, washer_diameter: None },
            Kind::Traction => Load::Traction { name, on, vector: dir.map(|d| d * 0.1) },
            _ => Load::Force { name, on, vector: v },
        }
    }

    /// Add a support or load of `kind` on `groups` (empty: the user picks faces next).
    pub(super) fn add_item(&mut self, kind: Kind, groups: Vec<String>) {
        let on = Selector::Groups(groups.clone());
        let item = if kind.is_support() {
            self.study.constraints.push(Self::constraint_of(kind, None, on));
            Item::Constraint(self.study.constraints.len() - 1)
        } else {
            let newtons = if kind == Kind::Weight { 10.0 * sv_core::study::STANDARD_GRAVITY } else { 100.0 };
            let mut l = Self::load_of(kind, None, on, [0.0, 0.0, -1.0], newtons);
            if let Load::Weight { via_bolt, .. } = &mut l {
                *via_bolt = self.is_hole(&groups);
            }
            self.study.loads.push(l);
            Item::Load(self.study.loads.len() - 1)
        };
        self.selected = Some(item);
        self.face_sel.clear();
        self.picking = groups.is_empty();
        self.dirty = true;
        self.on_study_changed();
    }

    /// The groups form one of the part's round holes.
    pub(super) fn is_hole(&self, groups: &[String]) -> bool {
        self.model
            .as_ref()
            .is_some_and(|m| m.holes.iter().any(|h| !groups.is_empty() && groups.iter().all(|g| h.groups.contains(g))))
    }

    /// Results and the breaking test no longer match the setup.
    pub(super) fn on_study_changed(&mut self) {
        self.ramp.reset();
        if self.results.is_some() || self.modal.is_some() || self.thermal.is_some() {
            self.stale = true;
        }
        if self.display != Display::Setup {
            self.display = Display::Setup;
            self.restore_setup_display();
        }
        self.scene_key = 0;
    }

    pub(super) fn remove_item(&mut self, item: Item) {
        match item {
            Item::Constraint(i) if i < self.study.constraints.len() => {
                self.study.constraints.remove(i);
            }
            Item::Load(i) if i < self.study.loads.len() => {
                self.study.loads.remove(i);
            }
            Item::Thermal(i) if i < self.study.thermal_bcs.len() => {
                self.study.thermal_bcs.remove(i);
            }
            _ => {}
        }
        self.selected = None;
        self.picking = false;
        self.dirty = true;
        self.on_study_changed();
    }

    /// Short description for lists and labels: (title, detail, colour).
    pub(super) fn item_summary(&self, item: Item) -> (String, String, Color32) {
        let faces = |sel: Option<&Selector>| match sel {
            Some(Selector::Groups(v)) if v.is_empty() => "no faces yet".to_string(),
            Some(Selector::Groups(v)) => {
                if self.is_hole(v) {
                    "hole".into()
                } else {
                    format!("{} face{}", v.len(), if v.len() == 1 { "" } else { "s" })
                }
            }
            Some(_) => "faces".into(),
            None => "whole part".into(),
        };
        match item {
            Item::Constraint(i) => {
                let c = &self.study.constraints[i];
                let title = match c {
                    Constraint::Bolt { on, preload, .. } => {
                        let size = self.hole_of(on).map_or(String::new(), |h| {
                            format!(" M{:.0}", sv_core::contact::bolt_for_hole(2.0 * h.radius).0)
                        });
                        format!("Screw{size}{}", if preload.is_some() { ", tightened" } else { "" })
                    }
                    c => Kind::of_constraint(c).title().to_string(),
                };
                (c.name().clone().unwrap_or(title), faces(Some(c.selector())), C_SUPPORT)
            }
            Item::Load(i) => {
                let l = &self.study.loads[i];
                let title = match l {
                    Load::Weight { mass, .. } => format!("Weight {}", breaking::fmt_kg(*mass)),
                    Load::Force { vector, .. } => format!("Force {:.0} N", len3(*vector)),
                    Load::Bolt { vector, .. } => format!("Bolt force {:.0} N", len3(*vector)),
                    Load::Pressure { value, .. } => format!("Pressure {value} MPa"),
                    Load::Traction { .. } => "Traction".into(),
                    Load::Gravity { .. } => "Own weight".into(),
                };
                (l.name().clone().unwrap_or(title), faces(l.selector()), C_LOAD)
            }
            Item::Thermal(i) => {
                let (t, on) = match &self.study.thermal_bcs[i] {
                    TB::Temperature { value, on, .. } => (format!("{value} °C"), on),
                    TB::Heat { power, on, .. } => (format!("{power} W in"), on),
                    TB::Convection { h, on, .. } => (format!("Air, h {h}"), on),
                };
                (t, faces(Some(on)), C_HEAT)
            }
        }
    }

    pub(super) fn hole_of(&self, on: &Selector) -> Option<sv_core::bolts::Hole> {
        let m = self.model.as_ref()?;
        let faces = select_faces(&m.mesh, &m.surface.faces, on).ok()?;
        (faces.len() >= 4).then_some(())?;
        sv_core::bolts::fit_hole(&m.mesh, &faces).ok()
    }

    // ---------- top bar ----------

    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // Logo: back to the home screen.
            let (mark, resp) = ui.allocate_exact_size(Vec2::new(22.0, 26.0), Sense::click());
            let m = Rect::from_center_size(mark.center(), Vec2::splat(14.0));
            ui.painter().rect_filled(m, CornerRadius::ZERO, if resp.hovered() { theme::ACCENT_HOVER } else { theme::ACCENT });
            ui.painter().rect_filled(m.shrink(4.0), CornerRadius::ZERO, BG_BAR);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Home"));
            if resp.on_hover_text("Home: projects and examples").clicked() {
                self.request(project::Pending::Home, &ctx);
            }
            ui.add_space(6.0);
            ui.label(RichText::new(&self.project_name).strong().size(14.0).color(Color32::WHITE));
            if self.dirty {
                ui.label(RichText::new(" •").size(14.0).color(TEXT_DIM)).on_hover_text("Unsaved changes");
            }
            ui.add_space(14.0);
            if theme::tool_button(ui, "New", false).on_hover_text("New project (⌘N)").clicked() {
                self.request(project::Pending::New, &ctx);
            }
            if theme::tool_button(ui, "Open", false).on_hover_text("Open a project (⌘O)").clicked() {
                self.request(project::Pending::Open(None), &ctx);
            }
            if theme::tool_button(ui, "Save", false).on_hover_text("Save the project (⌘S, ⇧⌘S: save as)").clicked() {
                self.save(false);
            }
            if theme::tool_button(ui, "Import", false).on_hover_text("Import a part into this project").clicked() {
                self.import_dialog(&ctx);
            }
            let export = ui.add_enabled_ui(self.model.is_some(), |ui| theme::tool_button(ui, "Export", false)).inner;
            egui::Popup::menu(&export).show(|ui| {
                ui.set_min_width(220.0);
                if ui.button("Image of the view (PNG)…").clicked() {
                    self.export_png();
                    ui.close();
                }
                if ui
                    .add_enabled(self.results.is_some() || self.modal.is_some(), egui::Button::new("Results for ParaView (VTU)…"))
                    .clicked()
                {
                    self.export_vtu();
                    ui.close();
                }
                if ui.button("Save as…").clicked() {
                    self.save(true);
                    ui.close();
                }
            });

            // Centre: the mode switch.
            let centre = ui.max_rect().center().x;
            let here = ui.cursor().left();
            if centre - 70.0 > here {
                ui.add_space(centre - 70.0 - here);
            }
            let mut mode = self.mode;
            if theme::segmented(ui, &mut mode, &[(Mode::Simple, "Simple"), (Mode::Advanced, "Advanced")]) {
                self.mode = mode;
                if mode == Mode::Simple && self.study.study.analysis != Analysis::Static {
                    self.study.study.analysis = Analysis::Static;
                }
                self.scene_key = 0;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                let ready = self.ready_to_test() && !self.busy() && self.study.study.analysis == Analysis::Static;
                if theme::primary_button(ui, "Breaking test", ready && !self.ramp.running())
                    .on_hover_text("Raise all loads together until the part breaks, live (B, then ⌘ Return)")
                    .clicked()
                {
                    self.set_tool(Tool::Break, &ctx);
                    if self.ramp.steps.is_empty() {
                        self.ramp_run(&ctx);
                    }
                }
                ui.add_space(4.0);
                let can_check = self.model.is_some() && !self.busy();
                if ui
                    .add_enabled_ui(can_check, |ui| theme::tool_button(ui, "Check", self.tool == Tool::Check))
                    .inner
                    .on_hover_text("Solve once: does it hold these loads? (C)")
                    .clicked()
                {
                    if self.tool == Tool::Check && self.stale {
                        self.solve(&ctx);
                    } else {
                        self.set_tool(Tool::Check, &ctx);
                    }
                }
            });
        });
    }

    // ---------- left: setup ----------

    pub(super) fn setup_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let adv = self.mode == Mode::Advanced;
        if adv {
            self.analysis_section(ui);
        }

        // Part
        if let Some(r) = widgets::header(ui, "Part", Some(if self.has_part() { "Replace…" } else { "Import…" }))
            && r.clicked()
        {
            self.import_dialog(&ctx);
        }
        let text = match &self.model {
            Some(m) => {
                let (lo, hi) = m.surface.bbox;
                format!("{:.1} × {:.1} × {:.1} mm", hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2])
            }
            None if self.busy() => "Meshing…".into(),
            None => "No part yet".into(),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(text).color(Color32::WHITE));
            if self.model.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::tool_button(ui, "Place…", false).on_hover_text("Turn and move the part (P)").clicked() {
                        self.set_tool(Tool::Place, &ctx);
                    }
                });
            }
        });
        if adv && let Geometry::File { .. } = self.study.geometry {
            let mut remesh = false;
            theme::row(ui, "Element size", |ui| {
                remesh |= ui
                    .add(egui::DragValue::new(&mut self.study.mesh.size).range(0.0..=1e6).speed(0.05).custom_formatter(
                        |v, _| {
                            if v == 0.0 { "auto".into() } else { format!("{v:.2} mm") }
                        },
                    ))
                    .lost_focus();
                if ui.add_enabled(!self.busy(), egui::Button::new("Remesh")).clicked() {
                    remesh = true;
                }
            });
            if let Some(m) = &self.model {
                theme::row(ui, "Mesh", |ui| {
                    ui.label(
                        RichText::new(format!("{} elements · {} faces", m.mesh.tets.len(), m.surface.region_names.len()))
                            .size(12.5)
                            .color(TEXT),
                    )
                });
            }
            if remesh {
                self.rebuild_model(&ctx);
            }
        }

        // Material: one line, expands to the picker.
        widgets::header(ui, "Material", None);
        let mat = self
            .study
            .material
            .name
            .as_deref()
            .and_then(sv_core::materials::find)
            .map_or("Custom material", |m| m.name);
        let process = match self.study.process.as_ref().map_or(ProcessKind::Generic, |p| p.kind) {
            ProcessKind::Generic => "Solid material (any process)",
            k => k.label(),
        };
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
        let p = ui.painter();
        p.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS),
            if resp.hovered() || self.material_open { theme::BG_HOVER } else { theme::BG_ACTIVE },
        );
        p.text(
            rect.left_top() + Vec2::new(10.0, 5.0),
            Align2::LEFT_TOP,
            mat,
            FontId::proportional(13.5),
            Color32::WHITE,
        );
        p.text(
            rect.left_top() + Vec2::new(10.0, 22.0),
            Align2::LEFT_TOP,
            process,
            FontId::proportional(12.0),
            TEXT_DIM,
        );
        p.text(
            rect.right_center() - Vec2::new(10.0, 0.0),
            Align2::RIGHT_CENTER,
            if self.material_open { "▾" } else { "▸" },
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Material: {mat}")));
        if resp.clicked() {
            self.material_open = !self.material_open;
        }
        if self.material_open && self.material_picker(ui) {
            self.on_study_changed();
        }

        // Supports
        let add_s = widgets::header(ui, "Supports", Some("+ Add"));
        self.add_menu(add_s, true);
        if self.study.constraints.is_empty() {
            ui.label(
                RichText::new("Where is it held? Click a face on the part, or + Add.").size(12.5).color(TEXT_FAINT),
            );
        }
        for i in 0..self.study.constraints.len() {
            self.item_row(ui, Item::Constraint(i));
        }

        // Loads
        let add_l = widgets::header(ui, "Loads", Some("+ Add"));
        self.add_menu(add_l, false);
        if self.study.loads.iter().all(|l| matches!(l, Load::Gravity { .. })) {
            ui.label(RichText::new("What pushes or pulls on it? Click a face, or + Add.").size(12.5).color(TEXT_FAINT));
        }
        for i in 0..self.study.loads.len() {
            if !matches!(self.study.loads[i], Load::Gravity { .. }) {
                self.item_row(ui, Item::Load(i));
            }
        }
        let mut own = self.study.loads.iter().any(|l| matches!(l, Load::Gravity { .. }));
        if ui.checkbox(&mut own, "Include the part's own weight").changed() {
            if own {
                self.study.loads.push(Load::Gravity { name: Some("own weight".into()), vector: [0.0, 0.0, -9806.65] });
            } else {
                self.study.loads.retain(|l| !matches!(l, Load::Gravity { .. }));
            }
            self.selected = None;
            self.dirty = true;
            self.on_study_changed();
        }

        if adv {
            self.solver_section(ui);
        }
        ui.add_space(16.0);
    }

    fn add_menu(&mut self, button: Option<egui::Response>, supports: bool) {
        let Some(button) = button else { return };
        let adv = self.mode == Mode::Advanced;
        egui::Popup::menu(&button).show(|ui| {
            ui.set_min_width(270.0);
            ui.set_max_width(290.0);
            let kinds: &[Kind] = if supports { &Kind::SUPPORTS } else { &Kind::LOADS };
            for &k in kinds {
                if k.advanced_only() && !adv {
                    continue;
                }
                let color = if supports { C_SUPPORT } else { C_LOAD };
                if widgets::card(ui, k.title(), k.hint(), color, false).clicked() {
                    self.add_item(k, Vec::new());
                    ui.close();
                }
            }
        });
    }

    fn item_row(&mut self, ui: &mut egui::Ui, item: Item) {
        let (title, detail, color) = self.item_summary(item);
        let on = self.selected == Some(item);
        let mut remove = false;
        ui.horizontal(|ui| {
            let w = ui.available_width() - 28.0;
            ui.allocate_ui(Vec2::new(w, 26.0), |ui| {
                if theme::list_row(ui, on, &title, &detail, color).clicked() {
                    self.selected = if on { None } else { Some(item) };
                    self.picking = false;
                    self.face_sel.clear();
                }
            });
            remove = theme::tool_button(ui, "×", false).on_hover_text("Remove").clicked();
        });
        if remove {
            self.remove_item(item);
        }
    }

    fn analysis_section(&mut self, ui: &mut egui::Ui) {
        widgets::header(ui, "Analysis", None);
        let mut analysis = self.study.study.analysis;
        if theme::segmented(
            ui,
            &mut analysis,
            &[
                (Analysis::Static, "Stress"),
                (Analysis::Modal, "Vibration"),
                (Analysis::Buckling, "Buckling"),
                (Analysis::Thermal, "Thermal"),
            ],
        ) {
            self.study.study.analysis = analysis;
            self.dirty = true;
            self.on_study_changed();
        }
        match self.study.study.analysis {
            Analysis::Modal => {
                theme::row(ui, "Modes", |ui| {
                    self.dirty |= ui.add(egui::DragValue::new(&mut self.study.modal.modes).range(1..=30)).changed();
                });
            }
            Analysis::Buckling => {
                theme::row(ui, "Modes", |ui| {
                    self.dirty |= ui.add(egui::DragValue::new(&mut self.study.buckling.modes).range(1..=20)).changed();
                });
            }
            Analysis::Thermal => {
                theme::row(ui, "Stress-free at", |ui| {
                    self.dirty |= ui
                        .add(
                            egui::DragValue::new(&mut self.study.thermal.reference_temperature)
                                .speed(0.5)
                                .suffix(" °C"),
                        )
                        .changed();
                });
                theme::row(ui, "Thermal stress", |ui| {
                    self.dirty |= ui.checkbox(&mut self.study.thermal.stress, "").changed()
                });
                let add = widgets::header(ui, "Heat", Some("+ Add"));
                if let Some(b) = add {
                    egui::Popup::menu(&b).show(|ui| {
                        for (label, bc) in [
                            (
                                "Fixed temperature",
                                TB::Temperature { name: None, on: Selector::Groups(vec![]), value: 60.0 },
                            ),
                            ("Heat source", TB::Heat { name: None, on: Selector::Groups(vec![]), power: 5.0 }),
                            (
                                "Cooled by air",
                                TB::Convection { name: None, on: Selector::Groups(vec![]), h: 10.0, ambient: 25.0 },
                            ),
                        ] {
                            if ui.button(label).clicked() {
                                self.study.thermal_bcs.push(bc);
                                self.selected = Some(Item::Thermal(self.study.thermal_bcs.len() - 1));
                                self.picking = true;
                                self.dirty = true;
                                self.on_study_changed();
                                ui.close();
                            }
                        }
                    });
                }
                for i in 0..self.study.thermal_bcs.len() {
                    self.item_row(ui, Item::Thermal(i));
                }
            }
            Analysis::Static => {}
        }
    }

    fn solver_section(&mut self, ui: &mut egui::Ui) {
        widgets::header(ui, "Solver", None);
        theme::row(ui, "Device", |ui| {
            egui::ComboBox::from_id_salt("device").selected_text(self.study.solver.device.clone()).show_ui(ui, |ui| {
                for d in ["auto", "cpu", "gpu", "gpu-resident"] {
                    ui.selectable_value(&mut self.study.solver.device, d.to_string(), d);
                }
            });
        });
        theme::row(ui, "Tolerance", |ui| {
            ui.add(
                egui::DragValue::new(&mut self.study.solver.tolerance)
                    .range(1e-14..=1e-3)
                    .speed(1e-10)
                    .custom_formatter(|v, _| format!("{v:.0e}")),
            );
        });
    }

    // ---------- right: properties ----------

    pub(super) fn properties_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        match self.display {
            Display::Breaking => return self.ramp_panel(ui),
            Display::Results => return self.results_inspector(ui),
            Display::Setup => {}
        }
        if let Some(item) = self.selected
            && self.item_exists(item)
        {
            return self.item_properties(ui, item);
        }
        if !self.face_sel.is_empty() {
            return self.face_actions_panel(ui);
        }
        self.overview(ui);
    }

    fn item_exists(&self, item: Item) -> bool {
        match item {
            Item::Constraint(i) => i < self.study.constraints.len(),
            Item::Load(i) => i < self.study.loads.len(),
            Item::Thermal(i) => i < self.study.thermal_bcs.len(),
        }
    }

    fn overview(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Setup").strong().size(15.0).color(Color32::WHITE));
        ui.add_space(4.0);
        let has_part = self.model.is_some();
        let has_sup = !self.study.constraints.is_empty();
        let has_load = self.study.loads.iter().any(|l| !matches!(l, Load::Gravity { .. }))
            || (self.study.study.analysis == Analysis::Modal)
            || (self.study.study.analysis == Analysis::Thermal && !self.study.thermal_bcs.is_empty());
        for (done, text) in [
            (has_part, "Open a part"),
            (true, "Pick how it is made and the material"),
            (has_sup, "Add where it is held (click a face)"),
            (has_load, "Add what pushes or pulls on it (click a face)"),
        ] {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if done { "✓" } else { "○" }).color(if done { theme::OK } else { TEXT_DIM }));
                ui.label(RichText::new(text).color(if done { TEXT_DIM } else { Color32::WHITE }));
            });
        }
        ui.add_space(10.0);
        if has_part && has_sup && has_load {
            ui.label(RichText::new("Ready. Press Solve to see how much strength is used, or Breaking test to raise the loads until it fails.").size(12.5).color(TEXT));
        } else if has_part {
            ui.label(
                RichText::new("Tip: click a face on the part to choose what happens there.").size(12.5).color(TEXT_DIM),
            );
        }
        if let Some(e) = &self.error {
            ui.add_space(8.0);
            ui.label(RichText::new(e).size(12.5).color(DANGER));
        }
    }

    /// Choices for the faces just clicked.
    fn face_actions_panel(&mut self, ui: &mut egui::Ui) {
        let groups = self.face_sel.clone();
        let hole = self.is_hole(&groups);
        let title = if hole {
            let d = self.hole_of(&Selector::Groups(groups.clone())).map_or(0.0, |h| 2.0 * h.radius);
            format!("Hole Ø{d:.1}")
        } else {
            format!("{} face{}", groups.len(), if groups.len() == 1 { "" } else { "s" })
        };
        ui.label(RichText::new(title).strong().size(15.0).color(Color32::WHITE));
        ui.label(RichText::new("Click more faces on the part to add them; click one again to drop it.").size(12.5).color(TEXT_DIM));
        let adv = self.mode == Mode::Advanced;
        for (label, kinds, color) in
            [("HOLD IT HERE", &Kind::SUPPORTS, C_SUPPORT), ("LOAD IT HERE", &Kind::LOADS, C_LOAD)]
        {
            ui.add_space(8.0);
            ui.label(RichText::new(label).size(11.5).strong().color(TEXT_DIM));
            for &k in kinds.iter() {
                if (k.advanced_only() && !adv) || (k.needs_hole() && !hole) {
                    continue;
                }
                if widgets::card(ui, k.title(), k.hint(), color, false).clicked() {
                    self.add_item(k, groups.clone());
                }
            }
        }
    }

    fn item_properties(&mut self, ui: &mut egui::Ui, item: Item) {
        let (title, _, color) = self.item_summary(item);
        let adv = self.mode == Mode::Advanced;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(2), color);
            ui.label(RichText::new(title).strong().size(15.0).color(Color32::WHITE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::tool_button(ui, "Delete", false).clicked() {
                    self.remove_item(item);
                }
            });
        });
        if !self.item_exists(item) {
            return;
        }
        let mut changed = false;

        // Faces
        let sel = match item {
            Item::Constraint(i) => Some(self.study.constraints[i].selector().clone()),
            Item::Load(i) => self.study.loads[i].selector().cloned(),
            Item::Thermal(i) => self.selector_of(Item::Thermal(i)).cloned(),
        };
        let groups = match &sel {
            Some(Selector::Groups(v)) => v.clone(),
            _ => Vec::new(),
        };
        let hole = self.is_hole(&groups);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let n = groups.len();
            let text = if n == 0 {
                "No faces yet".to_string()
            } else if hole {
                "On a hole".into()
            } else {
                format!("On {n} face{}", if n == 1 { "" } else { "s" })
            };
            ui.label(RichText::new(text).color(if n == 0 { WARN } else { TEXT }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if self.picking { "Done" } else { "Pick faces" };
                let r = if self.picking { theme::primary_button(ui, label, true) } else { ui.button(label) };
                if r.clicked() {
                    self.picking = !self.picking;
                    self.face_sel.clear();
                }
            });
        });
        if self.picking {
            ui.label(
                RichText::new("Click faces on the part to add or remove them.").size(12.5).color(theme::ACCENT_HOVER),
            );
        }

        match item {
            Item::Constraint(i) => {
                widgets::header(ui, "Type", None);
                let cur = Kind::of_constraint(&self.study.constraints[i]);
                for &k in &Kind::SUPPORTS {
                    if (k.advanced_only() && !adv && k != cur) || (k.needs_hole() && !hole && k != cur) {
                        continue;
                    }
                    if widgets::card(ui, k.title(), k.hint(), C_SUPPORT, k == cur).clicked() && k != cur {
                        let c = &self.study.constraints[i];
                        self.study.constraints[i] = Self::constraint_of(k, c.name().clone(), c.selector().clone());
                        changed = true;
                    }
                }
                changed |= self.support_details(ui, i);
            }
            Item::Load(i) => {
                widgets::header(ui, "Type", None);
                let cur = Kind::of_load(&self.study.loads[i]);
                let (dir, newtons) = load_dir_newtons(&self.study.loads[i]);
                for &k in &Kind::LOADS {
                    if (k.advanced_only() && !adv && Some(k) != cur) || (k.needs_hole() && !hole && Some(k) != cur) {
                        continue;
                    }
                    if widgets::card(ui, k.title(), k.hint(), C_LOAD, Some(k) == cur).clicked() && Some(k) != cur {
                        let l = &self.study.loads[i];
                        let mut nl = Self::load_of(
                            k,
                            l.name().clone(),
                            l.selector().cloned().unwrap_or(Selector::Groups(vec![])),
                            dir,
                            newtons,
                        );
                        if let Load::Weight { via_bolt, .. } = &mut nl {
                            *via_bolt = hole;
                        }
                        self.study.loads[i] = nl;
                        changed = true;
                    }
                }
                changed |= self.load_details(ui, i, sel.as_ref(), hole);
            }
            Item::Thermal(_) => {
                widgets::header(ui, "Settings", None);
                self.item_editor(ui, item);
            }
        }
        if adv && !matches!(item, Item::Thermal(_)) {
            widgets::header(ui, "Name", None);
            let name = match item {
                Item::Constraint(i) => self.study.constraints[i].name_mut(),
                Item::Load(i) => self.study.loads[i].name_mut(),
                Item::Thermal(_) => unreachable!(),
            };
            let mut text = name.clone().unwrap_or_default();
            if ui
                .add(egui::TextEdit::singleline(&mut text).hint_text("automatic").desired_width(f32::INFINITY))
                .changed()
            {
                *name = (!text.is_empty()).then_some(text);
                self.dirty = true;
            }
        }
        if changed {
            self.dirty = true;
            self.on_study_changed();
        }
    }

    fn support_details(&mut self, ui: &mut egui::Ui, i: usize) -> bool {
        let adv = self.mode == Mode::Advanced;
        let strength = sv_core::resolve_material(&self.study.material)
            .ok()
            .and_then(|m| m.yield_strength.or(m.ultimate))
            .unwrap_or(100.0);
        let hole = self.hole_of(self.study.constraints[i].selector());
        let mut changed = false;
        match &mut self.study.constraints[i] {
            Constraint::Bolt { preload, grade, washer_diameter, .. } => {
                widgets::header(ui, "Screw", None);
                let d_hole = hole.as_ref().map_or(8.0, |h| 2.0 * h.radius);
                let (m, _, _) = sv_core::contact::bolt_for_hole(d_hole);
                ui.label(
                    RichText::new(format!("M{m:.0} screw in a Ø{d_hole:.1} mm hole, into a rigid wall."))
                        .size(12.5)
                        .color(TEXT_DIM),
                );
                let wd = washer_diameter
                    .unwrap_or_else(|| hole.as_ref().map_or(2.0 * d_hole, sv_core::bolts::default_washer));
                let g = grade.clone().unwrap_or_else(|| "8.8".into());
                let safe = (sv_core::contact::suggested_preload(d_hole, wd, strength, &g) / 100.0).round() * 100.0;
                let mut tight = preload.is_some();
                theme::row(ui, "Tightness", |ui| {
                    if theme::segmented(ui, &mut tight, &[(false, "Snug"), (true, "Tightened")]) {
                        *preload = tight.then_some(safe);
                        changed = true;
                    }
                });
                if let Some(p) = preload {
                    let mut kn = *p / 1000.0;
                    theme::row(ui, "Clamp force", |ui| {
                        if widgets::magnitude(ui, &mut kn, "kN", 0.05, (safe / 1000.0 * 4.0).max(1.0)) {
                            *p = kn * 1000.0;
                            changed = true;
                        }
                    });
                    let over = *p > safe * 1.01;
                    ui.label(
                        RichText::new(if over {
                            format!("Above the {:.1} kN this material takes under the washer.", safe / 1000.0)
                        } else {
                            "Clamps the part; under load the joint can open.".to_string()
                        })
                        .size(12.5)
                        .color(if over { WARN } else { TEXT_FAINT }),
                    );
                    if adv {
                        theme::row(ui, "Grade", |ui| {
                            let mut gi = match grade.as_deref() {
                                Some("10.9") => 1,
                                Some("12.9") => 2,
                                _ => 0,
                            };
                            if theme::segmented(ui, &mut gi, &[(0, "8.8"), (1, "10.9"), (2, "12.9")]) {
                                *grade = Some(["8.8", "10.9", "12.9"][gi].into());
                                changed = true;
                            }
                        });
                    }
                } else {
                    ui.label(
                        RichText::new("Holds the hole in place; the screw itself never gives.")
                            .size(12.5)
                            .color(TEXT_FAINT),
                    );
                }
            }
            Constraint::Displacement { ux, uy, uz, .. } => {
                widgets::header(ui, "Movement", None);
                for (label, v) in [("x", ux), ("y", uy), ("z", uz)] {
                    theme::row(ui, label, |ui| {
                        let mut on = v.is_some();
                        if ui.checkbox(&mut on, "").changed() {
                            *v = on.then_some(0.0);
                            changed = true;
                        }
                        if let Some(x) = v {
                            changed |= ui.add(egui::DragValue::new(x).speed(0.01).suffix(" mm")).changed();
                        } else {
                            ui.label(RichText::new("free").color(TEXT_FAINT));
                        }
                    });
                }
            }
            _ => {}
        }
        changed
    }

    fn load_details(&mut self, ui: &mut egui::Ui, i: usize, sel: Option<&Selector>, hole: bool) -> bool {
        let adv = self.mode == Mode::Advanced;
        let normal = sel.and_then(|s| self.outward_normal(s));
        let mut changed = false;
        match &mut self.study.loads[i] {
            Load::Weight { mass, direction, via_bolt, .. } => {
                widgets::header(ui, "How heavy", None);
                changed |= widgets::magnitude(ui, mass, "kg", 0.01, 10_000.0);
                ui.label(
                    RichText::new(format!("= {:.0} N", *mass * sv_core::study::STANDARD_GRAVITY))
                        .size(12.5)
                        .color(TEXT_FAINT),
                );
                widgets::header(ui, "Pulls towards", None);
                changed |= widgets::direction(ui, direction, if hole { None } else { normal }, adv);
                if hole {
                    changed |= ui.checkbox(via_bolt, "Hangs on a bolt through the hole").changed();
                }
            }
            Load::Force { vector, .. } | Load::Bolt { vector, .. } => {
                let mut n = len3(*vector);
                let mut dir = if n > 0.0 { vector.map(|v| v / n) } else { [0.0, 0.0, -1.0] };
                widgets::header(ui, "How strong", None);
                let a = widgets::magnitude(ui, &mut n, "N", 0.1, 1e6);
                widgets::header(ui, "Direction", None);
                let b = widgets::direction(ui, &mut dir, if hole { None } else { normal }, adv);
                if a || b {
                    *vector = dir.map(|d| d * n);
                    changed = true;
                }
            }
            Load::Pressure { value, .. } => {
                widgets::header(ui, "How strong", None);
                let mut push = *value >= 0.0;
                let mut mag = value.abs();
                let a = widgets::magnitude(ui, &mut mag, "MPa", 0.001, 1000.0);
                ui.label(RichText::new(format!("= {:.1} bar", mag * 10.0)).size(12.5).color(TEXT_FAINT));
                let b = theme::segmented(ui, &mut push, &[(true, "Pushes in"), (false, "Pulls out")]);
                if a || b {
                    *value = if push { mag } else { -mag };
                    changed = true;
                }
            }
            Load::Traction { vector, .. } => {
                widgets::header(ui, "Force per area", None);
                for (k, a) in ["x", "y", "z"].iter().enumerate() {
                    theme::row(ui, a, |ui| {
                        changed |= ui.add(egui::DragValue::new(&mut vector[k]).speed(0.01).suffix(" MPa")).changed()
                    });
                }
            }
            Load::Gravity { .. } => {}
        }
        changed
    }

    /// Area-weighted outward normal of the faces (for "into face").
    fn outward_normal(&self, sel: &Selector) -> Option<[f64; 3]> {
        let m = self.model.as_ref()?;
        let faces = select_faces(&m.mesh, &m.surface.faces, sel).ok()?;
        let mut n = [0.0; 3];
        for f in &faces {
            let p = [0, 1, 2].map(|i| m.mesh.nodes[f.nodes[i] as usize]);
            let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
            let v = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            n[0] += u[1] * v[2] - u[2] * v[1];
            n[1] += u[2] * v[0] - u[0] * v[2];
            n[2] += u[0] * v[1] - u[1] * v[0];
        }
        let l = len3(n);
        (l > 0.0).then(|| n.map(|x| x / l))
    }

    /// Docked at the bottom of the view while faces are selected: what to do with them.
    pub(super) fn action_bar(&mut self, ui: &egui::Ui, rect: Rect) {
        if self.face_sel.is_empty() || self.display != Display::Setup {
            return;
        }
        let groups = self.face_sel.clone();
        let hole = self.is_hole(&groups);
        let adv = self.mode == Mode::Advanced;
        let what = if hole {
            let d = self.hole_of(&Selector::Groups(groups.clone())).map_or(0.0, |h| 2.0 * h.radius);
            format!("Hole Ø{d:.1}")
        } else {
            format!("{} face{}", groups.len(), if groups.len() == 1 { "" } else { "s" })
        };
        let mut pick = None;
        let mut clear = false;
        egui::Area::new(egui::Id::unique("action_bar"))
            // Bottom right: clear of the axes gizmo in the bottom-left corner.
            .fixed_pos(rect.right_bottom() + Vec2::new(-12.0, -14.0))
            .pivot(Align2::RIGHT_BOTTOM)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                theme::overlay_frame().inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&what).strong().color(Color32::WHITE));
                            ui.label(RichText::new("click more faces to add").size(11.0).color(TEXT_FAINT));
                        });
                        ui.add_space(8.0);
                        for (title, kinds, color) in
                            [("Hold", &Kind::SUPPORTS[..], C_SUPPORT), ("Load", &Kind::LOADS[..], C_LOAD)]
                        {
                            let (sep, _) = ui.allocate_exact_size(Vec2::new(9.0, 34.0), Sense::hover());
                            ui.painter().vline(sep.center().x, sep.y_range(), Stroke::new(1.0, theme::BORDER_STRONG));
                            ui.label(RichText::new(title).size(11.5).strong().color(color));
                            for &k in kinds {
                                if (k.advanced_only() && !adv) || (k.needs_hole() && !hole) {
                                    continue;
                                }
                                let font = FontId::proportional(13.0);
                                let w = ui.painter().layout_no_wrap(k.title().into(), font.clone(), TEXT).size().x + 18.0;
                                let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
                                let p = ui.painter();
                                p.rect_filled(
                                    r,
                                    CornerRadius::same(theme::RADIUS),
                                    if resp.hovered() { theme::ACCENT_DIM } else { theme::BG_ACTIVE },
                                );
                                p.rect_filled(
                                    Rect::from_min_size(r.left_bottom() - Vec2::new(0.0, 2.0), Vec2::new(r.width(), 2.0)),
                                    CornerRadius::ZERO,
                                    color,
                                );
                                p.text(r.center(), Align2::CENTER_CENTER, k.title(), font, Color32::WHITE);
                                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, k.title()));
                                if resp.on_hover_text(k.hint()).clicked() {
                                    pick = Some(k);
                                }
                            }
                        }
                        let (sep, _) = ui.allocate_exact_size(Vec2::new(9.0, 34.0), Sense::hover());
                        ui.painter().vline(sep.center().x, sep.y_range(), Stroke::new(1.0, theme::BORDER_STRONG));
                        if theme::tool_button(ui, "×", false).on_hover_text("Clear the selection (Esc)").clicked() {
                            clear = true;
                        }
                    });
                });
            });
        if let Some(k) = pick {
            self.add_item(k, groups);
        } else if clear {
            self.face_sel.clear();
        }
    }
}

/// Direction and newtons of a load (for switching types without losing the numbers).
fn load_dir_newtons(l: &Load) -> ([f64; 3], f64) {
    let v = match l {
        Load::Weight { mass, direction, .. } => {
            let n = len3(*direction).max(1e-300);
            return (direction.map(|d| d / n), mass * sv_core::study::STANDARD_GRAVITY);
        }
        Load::Force { vector, .. } | Load::Bolt { vector, .. } => *vector,
        _ => [0.0, 0.0, -100.0],
    };
    let n = len3(v);
    if n > 0.0 { (v.map(|x| x / n), n) } else { ([0.0, 0.0, -1.0], 100.0) }
}
