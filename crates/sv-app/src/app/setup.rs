//! Setup: the setup list (left) and the properties of whatever is selected
//! (right). Everyday choices are in view; finer settings open in sections.

use super::widgets;
use super::*;
use crate::theme::{self, DANGER, TEXT, TEXT_FAINT, WARN};
use eframe::egui::{CornerRadius, RichText};
use sv_core::study::ThermalBcSpec as TB;

/// Thermal boundary conditions: (kind for `add_heat`, title, hint).
const HEAT_KINDS: [(usize, &str, &str); 3] = [
    (0, "Fixed temperature", "This face is held at a temperature (°C)"),
    (1, "Heat source", "Heat flows in here, e.g. a motor or a chip (W)"),
    (2, "Cooled by air", "Still or moving air carries heat away"),
];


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
            Kind::Screw => "A screw through each hole into a rigid wall",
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
        // Screws and bolt loads go one per hole: several holes picked, several screws.
        if kind.needs_hole()
            && let Some(holes) = self.holes_in(&groups).filter(|h| h.len() > 1)
        {
            let first = match kind.is_support() {
                true => Item::Constraint(self.study.constraints.len()),
                false => Item::Load(self.study.loads.len()),
            };
            for h in holes {
                self.add_item(kind, h);
            }
            self.selected = Some(first);
            return;
        }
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
        self.picking = false;
        self.dirty = true;
        self.on_study_changed();
    }

    /// The groups are whole round holes (one or more): each hole's faces, in order.
    pub(super) fn holes_in(&self, groups: &[String]) -> Option<Vec<Vec<String>>> {
        let m = self.model.as_ref()?;
        if groups.is_empty() {
            return None;
        }
        let mut out: Vec<Vec<String>> = Vec::new();
        for g in groups {
            let h = m.holes.iter().find(|h| h.groups.contains(g))?;
            if !out.iter().any(|o| o == &h.groups) {
                out.push(h.groups.clone());
            }
        }
        out.iter().all(|h| h.iter().all(|g| groups.contains(g))).then_some(out)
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

    // ---------- Place step: the part ----------

    /// The part itself: its size, replacing it, and (in a section that opens) how it is meshed.
    pub(super) fn part_section(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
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
        ui.label(RichText::new(text).color(Color32::WHITE));
        if !matches!(self.study.geometry, Geometry::File { .. }) || self.model.is_none() {
            return;
        }
        let mut remesh = false;
        let mut merge_to = None;
        widgets::disclosure(ui, "mesh", "Mesh", |ui| {
            theme::row(ui, "Element size", |ui| {
                let r = ui.add(
                    egui::DragValue::new(&mut self.study.mesh.size).range(0.0..=1e6).speed(0.05).custom_formatter(
                        |v, _| {
                            if v == 0.0 { "auto".into() } else { format!("{v:.2} mm") }
                        },
                    ),
                );
                remesh |= r.lost_focus();
                remesh |= widgets::reset_on_double_click(ui, &r, &mut self.study.mesh.size, 0.0);
                if ui.add_enabled(!self.busy(), egui::Button::new("Remesh")).clicked() {
                    remesh = true;
                }
            });
            let mut merge = self.study.mesh.merge_gap > 0.0;
            theme::row(ui, "Bodies", |ui| {
                ui.add_enabled(!self.busy(), egui::Checkbox::new(&mut merge, "Merge where they touch"))
                    .on_hover_text("Fuse separate solids that sit within 0.2 mm of each other into one part")
            });
            if merge != (self.study.mesh.merge_gap > 0.0) {
                merge_to = Some(merge);
            }
            if let Some(m) = &self.model {
                theme::row(ui, "Mesh", |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} elements · {} faces",
                            m.mesh.tets.len(),
                            m.surface.region_names.len()
                        ))
                        .size(12.0)
                        .color(TEXT),
                    )
                });
            }
        });
        if let Some(m) = merge_to {
            self.set_merge(m, &ctx);
        } else if remesh {
            self.rebuild_model(&ctx);
        }
    }

    // ---------- Setup step: material, supports, loads ----------

    pub(super) fn setup_panel(&mut self, ui: &mut egui::Ui) {
        let a = self.study.study.analysis;
        let hint = match a {
            Analysis::Static => "Where it is held and what loads it. Click faces on the part to hold or load them.",
            Analysis::Modal => "Where it is held. A vibration study needs no loads: the part's own mass and stiffness decide how it rings.",
            Analysis::Buckling => "Where it is held and what pushes on it. Click faces on the part to hold or load them.",
            Analysis::Thermal => "Where heat goes in and out. Click faces to give them a temperature, a heat source or air cooling.",
        };
        Self::panel_title(ui, "Setup", hint);
        if let Some(e) = self.error.clone() {
            ui.label(RichText::new(&e).size(12.0).color(DANGER));
            self.merge_offer(ui, &e);
            ui.add_space(4.0);
        }
        match a {
            Analysis::Static => {
                self.supports_section(ui, "Supports");
                self.loads_section(ui);
                self.environment_section(ui);
            }
            Analysis::Modal => {
                self.supports_section(ui, "Supports");
                widgets::header(ui, "Vibration", None);
                theme::row(ui, "Modes", |ui| {
                    self.dirty |= widgets::number(ui, &mut self.study.modal.modes, 6, |d| d.range(1..=30));
                });
                ui.label(RichText::new("How many natural frequencies to find, lowest first.").size(12.0).color(TEXT_FAINT));
            }
            Analysis::Buckling => {
                self.supports_section(ui, "Supports");
                self.loads_section(ui);
                widgets::header(ui, "Buckling", None);
                theme::row(ui, "Modes", |ui| {
                    self.dirty |= widgets::number(ui, &mut self.study.buckling.modes, 3, |d| d.range(1..=20));
                });
                ui.label(
                    RichText::new("How many ways of buckling to find, the weakest first.").size(12.0).color(TEXT_FAINT),
                );
            }
            Analysis::Thermal => {
                self.heat_section(ui);
                widgets::header(ui, "Thermal stress", None);
                let mut on = self.study.thermal.stress;
                if ui.checkbox(&mut on, "Also show the stress from the part expanding").changed() {
                    self.study.thermal.stress = on;
                    self.dirty = true;
                    self.on_study_changed();
                }
                if self.study.thermal.stress {
                    theme::row(ui, "Stress-free at", |ui| {
                        self.dirty |= widgets::number(ui, &mut self.study.thermal.reference_temperature, 20.0, |d| {
                            d.speed(0.5).suffix(" °C")
                        });
                    });
                    self.supports_section(ui, "Held at");
                }
            }
        }
        self.solver_section(ui);
        self.next_step(ui, Tool::Check);
        ui.add_space(16.0);
    }

    fn supports_section(&mut self, ui: &mut egui::Ui, title: &str) {
        let add_s = widgets::header(ui, title, Some("+ Add"));
        self.add_menu(add_s, true);
        if self.study.constraints.is_empty() {
            ui.label(RichText::new("None yet: click a face or a hole on the part.").size(12.0).color(TEXT_FAINT));
        }
        for i in 0..self.study.constraints.len() {
            self.item_row(ui, Item::Constraint(i));
        }
    }

    fn loads_section(&mut self, ui: &mut egui::Ui) {
        let add_l = widgets::header(ui, "Loads", Some("+ Add"));
        self.add_menu(add_l, false);
        if self.study.loads.iter().all(|l| matches!(l, Load::Gravity { .. })) {
            ui.label(RichText::new("None yet: click a face or a hole on the part.").size(12.0).color(TEXT_FAINT));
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
    }

    /// Stress studies: the temperature the part works at.
    fn environment_section(&mut self, ui: &mut egui::Ui) {
        widgets::header(ui, "Environment", None);
        let mut warm = self.study.environment.temperature.is_some();
        let mut changed = false;
        if ui.checkbox(&mut warm, "Not at room temperature").changed() {
            self.study.environment.temperature = if warm { Some(40.0) } else { None };
            changed = true;
        }
        if let Some(t) = self.study.environment.temperature.as_mut() {
            theme::row(ui, "Works at", |ui| {
                changed |= widgets::number(ui, t, 40.0, |d| d.range(-60.0..=300.0).speed(0.5).suffix(" °C"));
            });
            let study = self.study.clone();
            match sv_core::environment_retention(&study) {
                Some((t, r, ts)) => {
                    let (text, color) = match ts {
                        Some(ts) if t > ts => (
                            format!(
                                "Above the material's softening point (about {ts:.0} °C): it keeps only {:.0} % of its stiffness and strength, and creeps.",
                                100.0 * r
                            ),
                            DANGER,
                        ),
                        Some(ts) => (
                            format!(
                                "Keeps about {:.0} % of its stiffness and strength (softens near {ts:.0} °C). An estimate from typical data.",
                                100.0 * r
                            ),
                            if r < 0.7 { WARN } else { TEXT_FAINT },
                        ),
                        None => (format!("Keeps about {:.0} % of its stiffness and strength.", 100.0 * r), TEXT_FAINT),
                    };
                    ui.label(RichText::new(text).size(12.0).color(color));
                }
                None => {
                    ui.label(
                        RichText::new("A custom material has no temperature data: its values are used as they are.")
                            .size(12.0)
                            .color(TEXT_FAINT),
                    );
                }
            }
            let mut exp = self.study.environment.expansion_stress;
            if ui
                .checkbox(&mut exp, "Include the stress of expanding against the supports")
                .on_hover_text("Supports here are perfectly rigid, so this overstates it for parts screwed to real walls.")
                .changed()
            {
                self.study.environment.expansion_stress = exp;
                changed = true;
            }
            if self.study.environment.expansion_stress {
                theme::row(ui, "Mounted at", |ui| {
                    changed |= widgets::number(ui, &mut self.study.environment.mounted_at, 20.0, |d| {
                        d.range(-60.0..=300.0).speed(0.5).suffix(" °C")
                    });
                });
            }
        }
        if changed {
            self.dirty = true;
            self.on_study_changed();
        }
    }

    /// Thermal studies: temperatures, heat sources and air cooling.
    fn heat_section(&mut self, ui: &mut egui::Ui) {
        let add = widgets::header(ui, "Temperatures and heat", Some("+ Add"));
        if let Some(b) = add {
            egui::Popup::menu(&b).show(|ui| {
                ui.set_min_width(270.0);
                for (k, title, hint) in HEAT_KINDS {
                    if widgets::card(ui, title, hint, C_HEAT, false).clicked() {
                        self.add_heat(k, Vec::new());
                        ui.close();
                    }
                }
            });
        }
        if self.study.thermal_bcs.is_empty() {
            ui.label(
                RichText::new("None yet. Click a face on the part and give it a temperature, a heat source or air cooling.")
                    .size(12.0)
                    .color(TEXT_FAINT),
            );
        }
        for i in 0..self.study.thermal_bcs.len() {
            self.item_row(ui, Item::Thermal(i));
        }
    }

    /// Add a temperature (0), heat source (1) or air cooling (2) on `groups`, selected.
    pub(super) fn add_heat(&mut self, kind: usize, groups: Vec<String>) {
        let on = Selector::Groups(groups);
        let bc = match kind {
            0 => TB::Temperature { name: None, on, value: 60.0 },
            1 => TB::Heat { name: None, on, power: 5.0 },
            _ => TB::Convection { name: None, on, h: 10.0, ambient: 25.0 },
        };
        self.study.thermal_bcs.push(bc);
        self.selected = Some(Item::Thermal(self.study.thermal_bcs.len() - 1));
        self.face_sel.clear();
        self.dirty = true;
        self.on_study_changed();
    }

    // ---------- Material step ----------

    pub(super) fn material_panel(&mut self, ui: &mut egui::Ui) {
        Self::panel_title(ui, "Material", "What the part is made of, and how it is made.");
        if self.material_section(ui) {
            self.on_study_changed();
        }
        if self.process_settings(ui) {
            self.dirty = true;
            self.on_study_changed();
        }
        self.next_step(ui, Tool::Setup);
        ui.add_space(16.0);
    }

    fn add_menu(&mut self, button: Option<egui::Response>, supports: bool) {
        let Some(button) = button else { return };
        egui::Popup::menu(&button).show(|ui| {
            ui.set_min_width(270.0);
            ui.set_max_width(290.0);
            let kinds: &[Kind] = if supports { &Kind::SUPPORTS } else { &Kind::LOADS };
            for (n, &k) in kinds.iter().enumerate() {
                if k.advanced_only() && n > 0 && !kinds[n - 1].advanced_only() {
                    ui.separator();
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

    /// Settings of the chosen analysis (the analysis itself is picked in the top bar).
    fn solver_section(&mut self, ui: &mut egui::Ui) {
        widgets::disclosure(ui, "solver", "Solver", |ui| {
            theme::row(ui, "Device", |ui| {
                egui::ComboBox::from_id_salt("device")
                    .selected_text(self.study.solver.device.clone())
                    .show_ui(ui, |ui| {
                        for d in ["auto", "cpu", "gpu", "gpu-resident"] {
                            ui.selectable_value(&mut self.study.solver.device, d.to_string(), d);
                        }
                    })
                    .response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Solver device"));
            });
            theme::row(ui, "Tolerance", |ui| {
                let tol = sv_core::study::SolverSettings::default().tolerance;
                widgets::number(ui, &mut self.study.solver.tolerance, tol, |d| {
                    d.range(1e-14..=1e-3).speed(1e-10).custom_formatter(|v, _| format!("{v:.0e}"))
                });
            });
        });
    }

    // ---------- right: the inspector ----------

    /// The right-hand properties panel shows throughout Setup (it never pops in and out,
    /// so the view does not jump): the selected support or load, the choices for faces
    /// just clicked, or what is still missing.
    pub(super) fn has_inspector(&self) -> bool {
        self.tool == Tool::Setup && self.display == Display::Setup && self.model.is_some()
    }

    pub(super) fn inspector_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        if let Some(item) = self.selected
            && self.item_exists(item)
        {
            return self.item_properties(ui, item);
        }
        if self.split_draft.is_some() {
            return self.split_panel(ui);
        }
        if !self.face_sel.is_empty() {
            return self.face_actions_panel(ui);
        }
        self.nothing_selected(ui);
    }

    /// Properties panel with nothing selected: how to start, and what is missing.
    fn nothing_selected(&mut self, ui: &mut egui::Ui) {
        Self::panel_title(
            ui,
            "No selection",
            "Click faces on the part to select them; a hole is picked as a whole. Click a support or load to edit it.",
        );
        widgets::header(ui, "Status", None);
        self.missing(ui);
    }

    /// Cards for the support or load kinds that fit (`hole`: the faces form a hole); the
    /// rarer kinds sit under "More". Returns the one clicked.
    fn kind_cards(&self, ui: &mut egui::Ui, id: &str, kinds: &[Kind], hole: bool, cur: Option<Kind>) -> Option<Kind> {
        let mut pick = None;
        let fits = |k: Kind| !k.needs_hole() || hole || Some(k) == cur;
        let mut card = |ui: &mut egui::Ui, k: Kind| {
            let color = if k.is_support() { C_SUPPORT } else { C_LOAD };
            if widgets::card(ui, k.title(), k.hint(), color, Some(k) == cur).clicked() && Some(k) != cur {
                pick = Some(k);
            }
        };
        for &k in kinds.iter().filter(|k| fits(**k) && (!k.advanced_only() || Some(**k) == cur)) {
            card(ui, k);
        }
        let more: Vec<Kind> =
            kinds.iter().copied().filter(|&k| fits(k) && k.advanced_only() && Some(k) != cur).collect();
        if !more.is_empty() {
            widgets::disclosure(ui, id, "More", |ui| {
                for k in more {
                    card(ui, k);
                }
            });
        }
        pick
    }

    pub(super) fn item_exists(&self, item: Item) -> bool {
        match item {
            Item::Constraint(i) => i < self.study.constraints.len(),
            Item::Load(i) => i < self.study.loads.len(),
            Item::Thermal(i) => i < self.study.thermal_bcs.len(),
        }
    }

    /// Choices for the faces just clicked.
    fn face_actions_panel(&mut self, ui: &mut egui::Ui) {
        let groups = self.face_sel.clone();
        let holes = self.holes_in(&groups);
        let hole = holes.is_some();
        let title = if let Some(hs) = &holes {
            let d: Vec<f64> =
                hs.iter().filter_map(|h| self.hole_of(&Selector::Groups(h.clone())).map(|h| 2.0 * h.radius)).collect();
            let same = d.windows(2).all(|w| (w[0] - w[1]).abs() < 0.05);
            match (hs.len(), d.first()) {
                (1, Some(d)) => format!("Hole Ø{d:.1}"),
                (n, Some(d)) if same => format!("{n} holes Ø{d:.1}"),
                (n, _) => format!("{n} holes"),
            }
        } else {
            format!("{} face{}", groups.len(), if groups.len() == 1 { "" } else { "s" })
        };
        Self::panel_title(ui, &title, "Click more faces to add them, or a selected face to remove it.");
        let a = self.study.study.analysis;
        if a == Analysis::Thermal {
            widgets::header(ui, "Heat here", None);
            let mut heat = None;
            for (k, title, hint) in HEAT_KINDS {
                if widgets::card(ui, title, hint, C_HEAT, false).clicked() {
                    heat = Some(k);
                }
            }
            if let Some(k) = heat {
                return self.add_heat(k, groups);
            }
            if !self.study.thermal.stress {
                return;
            }
        }
        let mut pick = None;
        let groups_of: &[(&str, &[Kind], &str)] = match a {
            Analysis::Static | Analysis::Buckling => {
                &[("Hold it here", &Kind::SUPPORTS, "more_supports"), ("Load it here", &Kind::LOADS, "more_loads")]
            }
            Analysis::Modal | Analysis::Thermal => &[("Hold it here", &Kind::SUPPORTS, "more_supports")],
        };
        for (label, kinds, id) in groups_of {
            widgets::header(ui, label, None);
            pick = pick.or(self.kind_cards(ui, id, kinds, hole, None));
        }
        if let Some(k) = pick {
            return self.add_item(k, groups);
        }
        // One face: use only part of it, or join a part back.
        if let [face] = &groups[..]
            && !hole
        {
            widgets::header(ui, "Face", None);
            ui.horizontal(|ui| {
                if ui.button("Use part of it…").clicked() {
                    self.start_split(face.clone());
                }
                if self.study.mesh.splits.iter().any(|s| &s.name == face) && ui.button("Join back").clicked() {
                    self.unsplit(&face.clone());
                }
            });
        }
    }

    fn item_properties(&mut self, ui: &mut egui::Ui, item: Item) {
        let (title, _, color) = self.item_summary(item);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(2), color);
            ui.label(RichText::new(title).family(theme::semibold()).size(14.0).color(Color32::WHITE));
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
        {
            let n = groups.len();
            let text = if n == 0 {
                "No faces: click faces on the part".to_string()
            } else if hole {
                "On a hole".into()
            } else {
                format!("On {n} face{}", if n == 1 { "" } else { "s" })
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(text).color(if n == 0 { WARN } else { TEXT }));
                widgets::help(
                    ui,
                    "Click faces on the part to add or remove them. A face another support or load uses selects \
                     that one; ⇧-click shares it instead. Esc deselects.",
                );
            });
        }

        match item {
            Item::Constraint(i) => {
                changed |= self.support_details(ui, i);
                widgets::header(ui, "Type", None);
                let cur = Kind::of_constraint(&self.study.constraints[i]);
                if let Some(k) = self.kind_cards(ui, "more_support_types", &Kind::SUPPORTS, hole, Some(cur)) {
                    let c = &self.study.constraints[i];
                    self.study.constraints[i] = Self::constraint_of(k, c.name().clone(), c.selector().clone());
                    changed = true;
                }
            }
            Item::Load(i) => {
                changed |= self.load_details(ui, i, sel.as_ref(), hole);
                changed |= self.shared_or_each(ui, i);
                widgets::header(ui, "Type", None);
                let cur = Kind::of_load(&self.study.loads[i]);
                let (dir, newtons) = load_dir_newtons(&self.study.loads[i]);
                {
                    if let Some(k) = self.kind_cards(ui, "more_load_types", &Kind::LOADS, hole, cur) {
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
            }
            Item::Thermal(_) => {
                widgets::header(ui, "Settings", None);
                self.item_editor(ui, item);
            }
        }
        if !matches!(item, Item::Thermal(_)) {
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
        let strength = sv_core::resolve_material(&self.study.material)
            .ok()
            .and_then(|m| m.yield_strength.or(m.ultimate))
            .unwrap_or(100.0);
        let hole = self.hole_of(self.study.constraints[i].selector());
        let mut changed = false;
        match &mut self.study.constraints[i] {
            Constraint::Bolt { preload, grade, washer_diameter, .. } => {
                let d_hole = hole.as_ref().map_or(8.0, |h| 2.0 * h.radius);
                let (m, _, _) = sv_core::contact::bolt_for_hole(d_hole);
                widgets::header_help(
                    ui,
                    &format!("Screw M{m:.0} · Ø{d_hole:.1} hole"),
                    None,
                    Some(
                        "A screw through the hole into a rigid support. Snug: holds the hole, the screw itself never \
                          gives. Tightened: clamps the part with a preload; under load the joint can open.",
                    ),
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
                        if widgets::magnitude(ui, &mut kn, safe / 1000.0, "kN", 0.05, (safe / 1000.0 * 4.0).max(1.0)) {
                            *p = kn * 1000.0;
                            changed = true;
                        }
                    });
                    if *p > safe * 1.01 {
                        ui.label(
                            RichText::new(format!("Exceeds {:.1} kN washer limit", safe / 1000.0))
                                .size(12.0)
                                .color(WARN),
                        );
                    }
                    {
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
                            changed |= widgets::number(ui, x, 0.0, |d| d.speed(0.01).suffix(" mm"));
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
        let normal = sel.and_then(|s| self.outward_normal(s));
        let mut changed = false;
        match &mut self.study.loads[i] {
            Load::Weight { mass, direction, via_bolt, .. } => {
                widgets::header(ui, "How heavy", None);
                changed |= widgets::magnitude(ui, mass, 10.0, "kg", 0.01, 10_000.0);
                ui.label(
                    RichText::new(format!("= {:.0} N", *mass * sv_core::study::STANDARD_GRAVITY))
                        .size(12.0)
                        .color(TEXT_FAINT),
                );
                widgets::header(ui, "Pulls towards", None);
                changed |= widgets::direction(ui, direction, if hole { None } else { normal });
                if hole {
                    changed |= ui.checkbox(via_bolt, "Hangs on a bolt through the hole").changed();
                }
            }
            Load::Force { vector, .. } | Load::Bolt { vector, .. } => {
                let mut n = len3(*vector);
                let mut dir = if n > 0.0 { vector.map(|v| v / n) } else { [0.0, 0.0, -1.0] };
                widgets::header(ui, "How strong", None);
                let a = widgets::magnitude(ui, &mut n, 100.0, "N", 0.1, 1e6);
                widgets::header(ui, "Direction", None);
                let b = widgets::direction(ui, &mut dir, if hole { None } else { normal });
                if a || b {
                    *vector = dir.map(|d| d * n);
                    changed = true;
                }
            }
            Load::Pressure { value, .. } => {
                widgets::header(ui, "How strong", None);
                let mut push = *value >= 0.0;
                let mut mag = value.abs();
                let a = widgets::magnitude(ui, &mut mag, 1.0, "MPa", 0.001, 1000.0);
                ui.label(RichText::new(format!("= {:.1} bar", mag * 10.0)).size(12.0).color(TEXT_FAINT));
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
                        changed |= widgets::number(ui, &mut vector[k], 0.0, |d| d.speed(0.01).suffix(" MPa"))
                    });
                }
            }
            Load::Gravity { .. } => {}
        }
        changed
    }

    /// A weight or force on several separate areas (two hooks): one amount shared between
    /// them, or the full amount on each. "Each" splits it into one load per area.
    fn shared_or_each(&mut self, ui: &mut egui::Ui, i: usize) -> bool {
        let l = &self.study.loads[i];
        if !matches!(l, Load::Weight { .. } | Load::Force { .. } | Load::Bolt { .. }) {
            return false;
        }
        let Some(sel) = l.selector().cloned() else { return false };
        let patches = self.patches(&sel);
        if patches.len() < 2 {
            return false;
        }
        widgets::header_help(
            ui,
            "Applies",
            None,
            Some(
                "Shared: the amount is the total, spread over the areas by their size (one thing hanging \
                 on both hooks). Each: every area carries the full amount on its own.",
            ),
        );
        let mut each = false;
        theme::row(ui, "Amount", |ui| {
            theme::segmented(ui, &mut each, &[(false, "Shared"), (true, "Each")]);
        });
        // How the shared total divides, by area.
        let total: f64 = patches.iter().map(|p| p.area).sum();
        let (amount, unit) = match l {
            Load::Weight { mass, .. } => (*mass, "kg"),
            Load::Force { vector, .. } | Load::Bolt { vector, .. } => (len3(*vector), "N"),
            _ => (0.0, ""),
        };
        let parts: Vec<String> = patches.iter().map(|p| format!("{:.1}", amount * p.area / total)).collect();
        theme::row(ui, "Split", |ui| ui.label(theme::value_text(format!("{} {unit}", parts.join(" + ")))));
        if !each {
            return false;
        }
        // Each: one load per area, every one with the full amount.
        let template = self.study.loads.remove(i);
        let first = self.study.loads.len();
        for p in patches {
            let mut l = template.clone();
            if let Some(s) = l.selector_mut() {
                *s = Selector::Groups(p.groups);
            }
            self.study.loads.push(l);
        }
        self.selected = Some(Item::Load(first));
        true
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

/// A face being split: the part around a point becomes a face of its own.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SplitDraft {
    pub face: String,
    /// Node at the centre (in the placed mesh), once clicked.
    pub center: Option<usize>,
    pub radius: f64,
}

impl App {
    /// Size of a face (its bounding-box diagonal) in mm.
    fn face_size(&self, face: &str) -> f64 {
        let Some(m) = &self.model else { return 0.0 };
        let Some(g) = m.mesh.groups.iter().find(|g| g.name == face) else { return 0.0 };
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for k in &g.faces {
            for &n in k {
                let p = m.mesh.nodes[n as usize];
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
        }
        (0..3).map(|a| (hi[a] - lo[a]).max(0.0).powi(2)).sum::<f64>().sqrt()
    }

    pub(super) fn start_split(&mut self, face: String) {
        let size = self.face_size(&face);
        let radius = ((0.2 * size) * 2.0).round().max(1.0) / 2.0;
        self.split_draft = Some(SplitDraft { face, center: None, radius });
        self.selected = None;
    }

    /// A click on the part while splitting: on the face, it places the centre.
    pub(super) fn split_click(&mut self, region: &str, node: usize) {
        if let Some(d) = &mut self.split_draft
            && d.face == region
        {
            d.center = Some(node);
        }
    }

    /// Area (mm²) of the part a draft would split off.
    fn split_area(&self, d: &SplitDraft) -> f64 {
        let (Some(m), Some(c)) = (&self.model, d.center) else { return 0.0 };
        sv_core::split_part(&m.mesh, &d.face, m.mesh.nodes[c], d.radius)
            .iter()
            .map(|k| {
                let [a, b, c] = k.map(|n| m.mesh.nodes[n as usize]);
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let x = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                0.5 * (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt()
            })
            .sum()
    }

    /// The panel while a face is being split.
    pub(super) fn split_panel(&mut self, ui: &mut egui::Ui) {
        let Some(mut d) = self.split_draft.clone() else { return };
        Self::panel_title(
            ui,
            "Part of a face",
            "What lies within the radius becomes a face of its own.",
        );
        let size = self.face_size(&d.face).max(1.0);
        theme::row(ui, "Radius", |ui| {
            ui.add(egui::DragValue::new(&mut d.radius).range(0.1..=size).speed(0.1).suffix(" mm").max_decimals(1))
        });
        let area = self.split_area(&d);
        ui.add_space(4.0);
        let note = match d.center {
            None => "Click the face to place the centre.".to_string(),
            Some(_) if area == 0.0 => "Nothing of the face is within the radius: make it larger.".to_string(),
            Some(_) => format!("{area:.1} mm² of the face"),
        };
        ui.label(RichText::new(note).size(12.0).color(TEXT_FAINT));
        ui.add_space(10.0);
        let mut done = None;
        ui.horizontal(|ui| {
            if theme::primary_button(ui, "Split face", d.center.is_some() && area > 0.0).clicked() {
                done = Some(true);
            }
            if ui.button("Cancel").clicked() {
                done = Some(false);
            }
        });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            done = Some(false);
        }
        match done {
            Some(true) => self.finish_split(&d),
            Some(false) => self.split_draft = None,
            None => {
                if self.split_draft.as_ref() != Some(&d) {
                    self.split_draft = Some(d);
                }
            }
        }
    }

    fn finish_split(&mut self, d: &SplitDraft) {
        self.split_draft = None;
        let Some(m) = &self.model else { return };
        let Some(c) = d.center else { return };
        // The centre in the part's own coordinates: the raw mesh has the same nodes.
        let center = m.raw.nodes[c];
        let n = (1..).find(|i| !m.mesh.groups.iter().any(|g| g.name == format!("{}~{i}", d.face))).unwrap_or(1);
        let name = format!("{}~{n}", d.face);
        self.study.mesh.splits.push(sv_core::study::FaceSplit {
            face: d.face.clone(),
            name: name.clone(),
            center,
            radius: d.radius,
        });
        self.apply_placement();
        // The new face is selected, ready for a support or load.
        self.face_sel = vec![name];
        self.status = "Face split".into();
    }

    /// Join a split-off face back into the face it came from; supports and loads on it
    /// move to that face.
    pub(super) fn unsplit(&mut self, name: &str) {
        let Some(i) = self.study.mesh.splits.iter().position(|s| s.name == name) else { return };
        let parent = self.study.mesh.splits.remove(i).face;
        let items: Vec<Item> = (0..self.study.constraints.len())
            .map(Item::Constraint)
            .chain((0..self.study.loads.len()).map(Item::Load))
            .chain((0..self.study.thermal_bcs.len()).map(Item::Thermal))
            .collect();
        for it in items {
            if let Some(Selector::Groups(v)) = self.selector_of_mut(it)
                && v.iter().any(|g| g == name)
            {
                v.retain(|g| g != name);
                if !v.contains(&parent) {
                    v.push(parent.clone());
                }
            }
        }
        self.apply_placement();
        self.face_sel = vec![parent];
        self.status = "Faces joined".into();
    }
}
