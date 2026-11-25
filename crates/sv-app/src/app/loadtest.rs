//! Guided "Load Test" workspace: supports, a load in kilograms, and a live test
//! that ramps the load until the part fails, refining the mesh in the background.

use super::*;
use crate::theme::{self, BORDER, DANGER, OK, TEXT, TEXT_DIM, TEXT_FAINT, WARN};
use eframe::egui::{Align2, CornerRadius, FontId, Margin, RichText};
use sv_core::loadtest::{Governing, TestFields, TestLoad, TestResult, TestSpec};
use sv_core::process::FailureMode;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Dir {
    Down,
    Up,
    PlusX,
    MinusX,
    PlusY,
    MinusY,
}

impl Dir {
    pub(crate) fn vector(self) -> [f64; 3] {
        match self {
            Dir::Down => [0.0, 0.0, -1.0],
            Dir::Up => [0.0, 0.0, 1.0],
            Dir::PlusX => [1.0, 0.0, 0.0],
            Dir::MinusX => [-1.0, 0.0, 0.0],
            Dir::PlusY => [0.0, 1.0, 0.0],
            Dir::MinusY => [0.0, -1.0, 0.0],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LtPick {
    Load,
}

pub(super) enum LtMsg {
    Level(Box<TestResult>, Arc<TestFields>),
    /// Buckling load (kg) for level i, computed after its strength result.
    Buckling(usize, Option<f64>),
    Error(String),
    Done,
}

pub(super) struct LoadTestState {
    pub load_faces: Vec<String>,
    pub through_bolt: bool,
    pub direction: Dir,
    pub self_weight: bool,
    pub target_kg: f64,
    pub picking: Option<LtPick>,
    pub levels: Vec<TestResult>,
    pub fields: Option<Arc<TestFields>>,
    pub job: Option<Receiver<LtMsg>>,
    pub ramp_kg: f64,
    pub playing: bool,
    pub error: Option<String>,
    /// Exaggeration so the capacity load shows a visible but sane deflection.
    pub deform_scale: f32,
    /// Fields uploaded for the current mesh (re-upload after refinement).
    pub uploaded: bool,
}

impl Default for LoadTestState {
    fn default() -> Self {
        Self {
            load_faces: Vec::new(),
            through_bolt: false,
            direction: Dir::Down,
            self_weight: true,
            target_kg: 10.0,
            picking: None,
            levels: Vec::new(),
            fields: None,
            job: None,
            ramp_kg: 0.0,
            playing: false,
            error: None,
            deform_scale: 0.0,
            uploaded: false,
        }
    }
}

impl LoadTestState {
    pub fn capacity(&self) -> Option<f64> {
        self.levels.last().and_then(|r| r.capacity_kg)
    }
    fn ramp_end(&self) -> f64 {
        let cap = self.capacity().unwrap_or(self.target_kg);
        (cap * 1.15).max(self.target_kg * 1.2).max(1e-3)
    }
}

fn fmt_kg(kg: f64) -> String {
    if kg >= 1000.0 {
        format!("{:.2} t", kg / 1000.0)
    } else if kg >= 100.0 {
        format!("{kg:.0} kg")
    } else if kg >= 1.0 {
        format!("{kg:.1} kg")
    } else {
        format!("{:.0} g", kg * 1000.0)
    }
}

impl App {
    fn lt_spec(&self) -> Result<TestSpec, String> {
        if self.lt.load_faces.is_empty() {
            return Err("pick the faces the load acts on".into());
        }
        let sel = Selector::Groups(self.lt.load_faces.clone());
        let load = if self.lt.through_bolt {
            TestLoad::Bolt { hole: sel, washer_diameter: None }
        } else {
            TestLoad::Faces { faces: sel }
        };
        Ok(TestSpec { load, direction: self.lt.direction.vector(), self_weight: self.lt.self_weight })
    }

    /// Start the live test: current mesh first, then two finer meshes.
    pub(super) fn lt_run(&mut self, ctx: &egui::Context) {
        let Some(model) = &self.model else { return };
        let spec = match self.lt_spec() {
            Ok(s) => s,
            Err(e) => {
                self.lt.error = Some(e);
                return;
            }
        };
        if self.study.constraints.is_empty() {
            self.lt.error = Some("add at least one support".into());
            return;
        }
        self.lt.error = None;
        self.lt.levels.clear();
        self.lt.fields = None;
        self.lt.ramp_kg = 0.0;
        self.lt.playing = true;
        self.lt.picking = None;
        self.picking = false;
        let study = self.study.clone();
        let base = self.base_dir.clone();
        let mesh0 = (*model.mesh).clone();
        let (lo, hi) = mesh0.bbox();
        let diag = ((0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>()).sqrt();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let send = |m: LtMsg| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            // Level 0 on the current mesh, then refine (stop before the mesh gets too large).
            let s0 = if study.mesh.size > 0.0 { study.mesh.size } else { diag / 20.0 };
            let refine: [f64; 3] = [1.0, 1.45, 2.0];
            let mut dofs = 3 * mesh0.nodes.len();
            for (k, f) in refine.iter().enumerate() {
                if k > 0 && dofs as f64 * f.powi(3) / refine[k - 1].powi(3) > 3.0e6 {
                    break;
                }
                let (mesh, size) = if k == 0 {
                    (mesh0.clone(), s0)
                } else {
                    let mut s = study.clone();
                    let size = s0 / f;
                    match &mut s.geometry {
                        Geometry::File { .. } => s.mesh.size = size,
                        Geometry::Box { cells, .. } | Geometry::Tube { cells, .. } => {
                            for c in cells.iter_mut() {
                                *c = ((*c as f64) * f / refine[k - 1]).round().max(1.0) as usize;
                            }
                        }
                    }
                    match sv_core::build_mesh(&s, &base) {
                        Ok(m) => (m, size),
                        Err(e) => {
                            send(LtMsg::Error(format!("refinement failed: {e:#}")));
                            break;
                        }
                    }
                };
                dofs = 3 * mesh.nodes.len();
                match sv_core::loadtest::run_stage(&study, mesh, &spec, size, false) {
                    Ok((r, fields)) => {
                        let fields = Arc::new(fields);
                        send(LtMsg::Level(Box::new(r), fields.clone()));
                        let b = sv_core::loadtest::buckling_kg(&study, &fields, &spec).ok().flatten();
                        send(LtMsg::Buckling(k, b));
                    }
                    Err(e) => {
                        send(LtMsg::Error(format!("{e:#}")));
                        break;
                    }
                }
            }
            send(LtMsg::Done);
        });
        self.lt.job = Some(rx);
    }

    pub(super) fn lt_poll(&mut self) {
        let Some(rx) = &self.lt.job else { return };
        let mut done = false;
        let mut msgs = Vec::new();
        while let Ok(m) = rx.try_recv() {
            msgs.push(m);
        }
        for m in msgs {
            match m {
                LtMsg::Level(r, fields) => {
                    // Adopt the refined mesh as the model so picking and display stay consistent.
                    if self.model.as_ref().is_none_or(|m| m.mesh.nodes.len() != fields.mesh.nodes.len()) {
                        let surface = Surface::new(&fields.mesh, FEATURE_ANGLE);
                        self.renderer.set_surface(&surface);
                        let holes = sv_core::bolts::find_holes(&fields.mesh);
                        self.model = Some(Model { mesh: Arc::new(fields.mesh.clone()), surface, holes });
                        self.scene_results = None;
                        if let Geometry::File { .. } = self.study.geometry {
                            self.study.mesh.size = r.element_size;
                        }
                    }
                    self.status = format!("Load test: {} DOF solved in {:.2} s", r.mesh_dofs, r.seconds);
                    self.lt.levels.push(*r);
                    self.lt.fields = Some(fields);
                    self.lt.uploaded = false;
                    self.scene_workspace = None; // rebuild annotations for the live display
                    if self.lt.levels.len() == 1 {
                        self.lt.ramp_kg = 0.0;
                        self.lt.playing = true;
                    }
                }
                LtMsg::Buckling(i, b) => {
                    if let Some(r) = self.lt.levels.get(i).cloned() {
                        self.lt.levels[i] = sv_core::loadtest::with_buckling(r, b);
                    }
                }
                LtMsg::Error(e) => self.lt.error = Some(e),
                LtMsg::Done => done = true,
            }
        }
        if done {
            self.lt.job = None;
        }
    }

    /// Per-frame: advance the ramp and upload displacement + utilisation for the current load.
    pub(super) fn lt_frame(&mut self, dt: f64) {
        let Some(fields) = self.lt.fields.clone() else {
            return;
        };
        let Some(model) = &self.model else { return };
        if model.mesh.nodes.len() != fields.mesh.nodes.len() {
            return;
        }
        let cap = self.lt.capacity();
        let end = self.lt.ramp_end();
        let dt = dt.min(0.05); // a stalled frame must not jump the load
        if self.lt.playing {
            // Reach the capacity in about four seconds.
            let rate = cap.unwrap_or(end) / 4.0;
            self.lt.ramp_kg += rate * dt;
            if let Some(c) = cap
                && self.lt.ramp_kg >= c
                && self.lt.ramp_kg - rate * dt < c
            {
                self.lt.ramp_kg = c;
                self.lt.playing = false;
            }
            if self.lt.ramp_kg >= end {
                self.lt.ramp_kg = end;
                self.lt.playing = false;
            }
        }
        let m = self.lt.ramp_kg;
        // Exaggeration fixed per test: the capacity deflection shows as 5 % of the part size.
        if !self.lt.uploaded {
            let peak: Vec<f64> =
                fields.u_unit.iter().zip(&fields.u_self).map(|(a, b)| b + cap.unwrap_or(end) * a).collect();
            self.lt.deform_scale = sv_render::auto_deform_scale(&peak, model.surface.radius(), 0.05);
            self.lt.uploaded = true;
        }
        let disp: Vec<[f32; 3]> = model
            .surface
            .node
            .iter()
            .map(|&n| {
                [0, 1, 2].map(|c| (fields.u_self[3 * n as usize + c] + m * fields.u_unit[3 * n as usize + c]) as f32)
            })
            .collect();
        self.renderer.set_displacement(Some(&disp));
        let util: Vec<f32> = model
            .surface
            .node
            .iter()
            .map(|&n| {
                let n = n as usize;
                let s: [f64; 6] = std::array::from_fn(|k| fields.stress_self[n][k] + m * fields.stress_unit[n][k]);
                let vm = sv_fem::material::von_mises(&s);
                (vm / fields.node_strength[n]) as f32
            })
            .collect();
        self.renderer.set_scalar(&util);
        self.field_values = None;
    }

    // ---------- left panel: the steps ----------

    pub(super) fn lt_steps(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(8.0);
        ui.label(RichText::new("Load test").strong().size(13.0).color(Color32::WHITE));
        ui.label(RichText::new("How much can this part hold before it fails?").size(11.5).color(TEXT_DIM));

        // 1. Part
        step_header(ui, 1, "Part", self.model.is_some());
        let desc = match &self.study.geometry {
            Geometry::File { path } => path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            Geometry::Box { size, .. } => format!("Box {} × {} × {} mm", size[0], size[1], size[2]),
            Geometry::Tube { .. } => "Tube".into(),
        };
        let desc = if self.model.is_none()
            && self.study_path.is_none()
            && matches!(self.study.geometry, Geometry::Box { .. })
            && !self.busy()
        {
            "No part loaded".to_string()
        } else {
            desc
        };
        theme::row(ui, "File", |ui| ui.label(RichText::new(desc).color(TEXT)));
        ui.horizontal(|ui| {
            ui.add_space(108.0);
            if ui.button("Open part…").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("Parts", &["step", "stp", "iges", "igs", "brep", "stl", "msh"])
                    .pick_file()
            {
                self.open_path(&p, &ctx);
            }
        });

        // 2. Material
        step_header(ui, 2, "Material", true);
        let current = self.study.material.name.clone().unwrap_or_else(|| "custom".into());
        let current_name = sv_core::materials::find(&current).map_or("Custom".to_string(), |m| m.name.to_string());
        egui::ComboBox::from_id_salt("lt_material")
            .selected_text(current_name)
            .width(ui.available_width() - 4.0)
            .show_ui(ui, |ui| {
                for m in sv_core::materials::LIBRARY {
                    if ui.selectable_label(current == m.id, m.name).clicked() {
                        self.study.material = MaterialSpec {
                            name: Some(m.id.into()),
                            youngs: None,
                            poisson: None,
                            yield_strength: None,
                            ultimate: None,
                            density: None,
                            youngs_z: None,
                            strength_z: None,
                            conductivity: None,
                            expansion: None,
                        };
                        let kind = match m.process {
                            "fdm" => ProcessKind::Fdm,
                            "sla" => ProcessKind::Sla,
                            "sls" => ProcessKind::Sls,
                            "casting" => ProcessKind::Casting,
                            _ => ProcessKind::Cnc,
                        };
                        self.study.process.get_or_insert_with(Default::default).kind = kind;
                        self.dirty = true;
                    }
                }
            });
        let p = self.study.process.get_or_insert_with(Default::default);
        theme::row(ui, "Made by", |ui| ui.label(RichText::new(p.kind.label()).color(TEXT)));
        if p.kind == ProcessKind::Fdm {
            theme::row(ui, "Printed upright", |ui| {
                let mut d = p.build_direction;
                if theme::segmented(
                    ui,
                    &mut d,
                    &[([1.0, 0.0, 0.0], "X"), ([0.0, 1.0, 0.0], "Y"), ([0.0, 0.0, 1.0], "Z")],
                ) {
                    p.build_direction = d;
                }
            });
            theme::row(ui, "Infill", |ui| {
                let mut pct = p.infill_density * 100.0;
                if ui.add(egui::DragValue::new(&mut pct).range(5.0..=100.0).speed(0.5).suffix(" %")).changed() {
                    p.infill_density = pct / 100.0;
                }
            });
        }

        // 3. Supports
        step_header(ui, 3, "Supports", !self.study.constraints.is_empty());
        ui.label(
            RichText::new("Where is the part held? Fixed faces are clamped; a bolted hole is held by a bolt.")
                .size(11.5)
                .color(TEXT_DIM),
        );
        let mut remove = None;
        let mut select = None;
        for i in 0..self.study.constraints.len() {
            let item = Item::Constraint(i);
            let info = self.selection_info(item);
            let (title, color) = match &self.study.constraints[i] {
                Constraint::Bolt { .. } => ("Bolted hole", Color32::from_rgb(0x4C, 0x9A, 0xE6)),
                Constraint::Fixed { .. } => ("Fixed faces", Color32::from_rgb(0x4C, 0x9A, 0xE6)),
                Constraint::Frictionless { .. } => ("Sliding faces", Color32::from_rgb(0x4C, 0x9A, 0xE6)),
                Constraint::Displacement { .. } => ("Moved faces", Color32::from_rgb(0x4C, 0x9A, 0xE6)),
            };
            ui.horizontal(|ui| {
                let w = ui.available_width() - 26.0;
                ui.allocate_ui(Vec2::new(w, 26.0), |ui| {
                    if theme::list_row(ui, self.selected == Some(item) && self.picking, title, &info, color).clicked() {
                        select = Some(item);
                    }
                });
                if theme::tool_button(ui, "×", false).on_hover_text("Remove support").clicked() {
                    remove = Some(i);
                }
            });
        }
        ui.horizontal(|ui| {
            if theme::link_button(ui, "+ Fixed faces").clicked() {
                self.study
                    .constraints
                    .push(Constraint::Fixed { name: Some("fixed".into()), on: Selector::Groups(vec![]) });
                select = Some(Item::Constraint(self.study.constraints.len() - 1));
            }
            ui.add_space(10.0);
            let holes = self.model.as_ref().map(|m| m.holes.clone()).unwrap_or_default();
            ui.menu_button(RichText::new("+ Bolted hole").color(theme::ACCENT_HOVER).size(12.0), |ui| {
                if holes.is_empty() {
                    ui.label(RichText::new("No round holes found; pick faces instead").color(TEXT_DIM));
                    if ui.button("Pick hole faces").clicked() {
                        self.study.constraints.push(Constraint::Bolt {
                            name: Some("bolt".into()),
                            on: Selector::Groups(vec![]),
                            washer_diameter: None,
                        });
                        select = Some(Item::Constraint(self.study.constraints.len() - 1));
                        ui.close();
                    }
                }
                for h in &holes {
                    if ui.button(&h.label).clicked() {
                        self.study.constraints.push(Constraint::Bolt {
                            name: Some(format!("bolt Ø{:.0}", 2.0 * h.hole.radius)),
                            on: Selector::Groups(h.groups.clone()),
                            washer_diameter: None,
                        });
                        self.dirty = true;
                        self.update_highlight();
                        ui.close();
                    }
                }
            });
        });
        if let Some(i) = remove {
            self.study.constraints.remove(i);
            self.selected = None;
            self.picking = false;
            self.update_highlight();
        }
        if let Some(item) = select {
            self.selected = Some(item);
            self.picking = true;
            self.lt.picking = None;
            self.update_highlight();
        }

        // 4. Load
        step_header(ui, 4, "Load", !self.lt.load_faces.is_empty());
        theme::row(ui, "Applied", |ui| {
            let mut b = self.lt.through_bolt;
            if theme::segmented(ui, &mut b, &[(false, "On faces"), (true, "Through a bolt")]) {
                self.lt.through_bolt = b;
                self.update_highlight();
            }
        });
        let picking = self.lt.picking == Some(LtPick::Load);
        if self.lt.through_bolt {
            let holes = self.model.as_ref().map(|m| m.holes.clone()).unwrap_or_default();
            theme::row(ui, "Hole", |ui| {
                let current = holes
                    .iter()
                    .find(|h| h.groups == self.lt.load_faces)
                    .map_or("Choose a hole…".to_string(), |h| h.label.clone());
                egui::ComboBox::from_id_salt("lt_hole")
                    .selected_text(current)
                    .width(ui.available_width() - 4.0)
                    .show_ui(ui, |ui| {
                        if holes.is_empty() {
                            ui.label(RichText::new("No round holes found").color(TEXT_DIM));
                        }
                        for h in &holes {
                            if ui.selectable_label(h.groups == self.lt.load_faces, &h.label).clicked() {
                                self.lt.load_faces = h.groups.clone();
                                self.lt.fields = None;
                                self.lt.levels.clear();
                                self.update_highlight();
                            }
                        }
                    });
            });
        }
        theme::row(ui, if self.lt.through_bolt { "or pick" } else { "Faces" }, |ui| {
            let n = self.lt.load_faces.len();
            ui.label(theme::value_text(if n == 0 {
                "none".into()
            } else {
                format!("{n} face{}", if n == 1 { "" } else { "s" })
            }));
            let resp = if picking { theme::primary_button(ui, "Done", true) } else { ui.button("Pick") };
            if resp.clicked() {
                self.lt.picking = if picking { None } else { Some(LtPick::Load) };
                self.picking = false;
                self.selected = None;
                self.update_highlight();
            }
        });
        theme::row(ui, "Direction", |ui| {
            let mut d = self.lt.direction;
            egui::ComboBox::from_id_salt("lt_dir")
                .selected_text(match d {
                    Dir::Down => "Down (gravity)",
                    Dir::Up => "Up",
                    Dir::PlusX => "+X",
                    Dir::MinusX => "−X",
                    Dir::PlusY => "+Y",
                    Dir::MinusY => "−Y",
                })
                .width(150.0)
                .show_ui(ui, |ui| {
                    for (v, l) in [
                        (Dir::Down, "Down (gravity)"),
                        (Dir::Up, "Up"),
                        (Dir::PlusX, "+X"),
                        (Dir::MinusX, "−X"),
                        (Dir::PlusY, "+Y"),
                        (Dir::MinusY, "−Y"),
                    ] {
                        ui.selectable_value(&mut d, v, l);
                    }
                });
            if d != self.lt.direction {
                self.lt.direction = d;
                self.update_highlight();
            }
        });
        theme::row(ui, "Must hold", |ui| {
            ui.add(egui::DragValue::new(&mut self.lt.target_kg).range(0.001..=1e6).speed(0.1).suffix(" kg"));
        });
        theme::row(ui, "Own weight", |ui| ui.checkbox(&mut self.lt.self_weight, "include"));

        ui.add_space(14.0);
        let ready = self.model.is_some()
            && !self.study.constraints.is_empty()
            && !self.lt.load_faces.is_empty()
            && self.lt.job.is_none();
        ui.horizontal(|ui| {
            let label = if self.lt.job.is_some() { "Testing…" } else { "Run load test" };
            if theme::primary_button(ui, label, ready).clicked() {
                self.lt_run(&ctx);
            }
        });
        if let Some(e) = &self.lt.error {
            ui.add_space(6.0);
            ui.label(RichText::new(e).size(11.5).color(DANGER));
        }
        ui.add_space(12.0);
    }

    // ---------- right panel: verdict ----------

    pub(super) fn lt_verdict(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.label(RichText::new("Result").strong().size(13.0).color(Color32::WHITE));
        let Some(r) = self.lt.levels.last().cloned() else {
            ui.add_space(6.0);
            let msg = if self.lt.job.is_some() { "Solving…" } else { "Set supports and a load, then run the test." };
            ui.label(RichText::new(msg).color(TEXT_DIM));
            return;
        };
        let target = self.lt.target_kg;
        ui.add_space(8.0);
        match r.capacity_kg {
            Some(cap) => {
                let margin = cap / target;
                let (verdict, color) = if margin >= 2.0 {
                    ("PASS", OK)
                } else if margin >= 1.0 {
                    ("MARGINAL", WARN)
                } else {
                    ("FAIL", DANGER)
                };
                egui::Frame::new()
                    .fill(color.gamma_multiply(0.16))
                    .stroke(Stroke::new(1.0, color))
                    .corner_radius(CornerRadius::same(theme::RADIUS))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(verdict).strong().size(15.0).color(color));
                        ui.label(
                            RichText::new(format!("Holds up to {}", fmt_kg(cap)))
                                .size(20.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        let why = match r.governing {
                            Some(Governing::Strength) if r.first_failure_mode == Some(FailureMode::Strength) => {
                                "then the material starts to yield"
                            }
                            Some(Governing::Delamination) => "then the printed layers start to separate",
                            Some(Governing::Buckling) => "then it buckles (bends away sideways)",
                            _ => "",
                        };
                        ui.label(RichText::new(why).size(11.5).color(TEXT));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("Must hold {} → margin {:.1}×", fmt_kg(target), margin))
                                .size(12.0)
                                .color(TEXT),
                        );
                    });
            }
            None => {
                ui.label(RichText::new("No failure found for this load direction.").color(TEXT));
            }
        }

        theme::section(ui, "Failure loads");
        let line = |ui: &mut egui::Ui, label: &str, v: Option<f64>| {
            theme::row(ui, label, |ui| ui.label(theme::value_text(v.map_or("—".into(), fmt_kg))));
        };
        line(ui, "First damage", r.first_failure_kg);
        line(ui, "Breaks (est.)", r.break_kg);
        if r.buckling_kg.is_none() && self.lt.job.is_some() {
            theme::row(ui, "Buckles", |ui| ui.label(RichText::new("checking…").color(TEXT_DIM)));
        } else {
            line(ui, "Buckles", r.buckling_kg);
        }
        theme::row(ui, "Part weight", |ui| ui.label(theme::value_text(fmt_kg(r.part_mass_kg))));

        theme::section(ui, "Live test");
        theme::row(ui, "Load now", |ui| {
            ui.label(RichText::new(fmt_kg(self.lt.ramp_kg)).monospace().strong().color(Color32::WHITE))
        });
        let mut kg = self.lt.ramp_kg;
        let end = self.lt.ramp_end();
        ui.add(egui::Slider::new(&mut kg, 0.0..=end).show_value(false));
        if kg != self.lt.ramp_kg {
            self.lt.ramp_kg = kg;
            self.lt.playing = false;
        }
        ui.horizontal(|ui| {
            if ui.button(if self.lt.playing { "Pause" } else { "Play" }).clicked() {
                if !self.lt.playing && self.lt.ramp_kg >= end {
                    self.lt.ramp_kg = 0.0;
                }
                self.lt.playing = !self.lt.playing;
            }
            if ui.button("Restart").clicked() {
                self.lt.ramp_kg = 0.0;
                self.lt.playing = true;
            }
        });

        theme::section(ui, "Convergence");
        for (i, l) in self.lt.levels.iter().enumerate() {
            theme::row(ui, &format!("Mesh {}", i + 1), |ui| {
                ui.label(theme::value_text(format!(
                    "{:>9} DOF  {}  {:.1}s",
                    l.mesh_dofs,
                    l.capacity_kg.map_or("—".into(), fmt_kg),
                    l.seconds
                )));
            });
        }
        if self.lt.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Refining the mesh…").size(11.5).color(TEXT_DIM));
            });
        } else if self.lt.levels.len() >= 2 {
            let n = self.lt.levels.len();
            if let (Some(a), Some(b)) = (self.lt.levels[n - 2].capacity_kg, self.lt.levels[n - 1].capacity_kg) {
                let change = (b - a).abs() / b;
                ui.label(
                    RichText::new(format!("Last refinement changed the result by {:.1} %", 100.0 * change))
                        .size(11.5)
                        .color(if change < 0.05 { OK } else { WARN }),
                );
            }
        }

        theme::section(ui, "Assumptions");
        ui.label(
            RichText::new(
                "Linear elastic with typical material data and ideal supports. Ductile metals carry more after first yield; \
                 plastics creep under long-term load. Design for a margin of at least 2×.",
            )
            .size(11.0)
            .color(TEXT_FAINT),
        );
    }

    /// Viewport overlay: load readout and the failure marker.
    pub(super) fn lt_overlay(&self, ui: &egui::Ui, rect: Rect) {
        let Some(r) = self.lt.levels.last() else {
            return;
        };
        let cap = r.capacity_kg;
        let failed = cap.is_some_and(|c| self.lt.ramp_kg >= c * 0.9999);
        // Load readout, top left.
        egui::Area::new(egui::Id::unique("lt_hud"))
            .fixed_pos(rect.left_top() + Vec2::new(10.0, 10.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                theme::overlay_frame().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.label(RichText::new("LOAD").size(10.0).color(TEXT_DIM).strong());
                    ui.label(RichText::new(fmt_kg(self.lt.ramp_kg)).size(24.0).strong().color(if failed {
                        DANGER
                    } else {
                        Color32::WHITE
                    }));
                    let state = if failed {
                        match r.governing {
                            Some(Governing::Buckling) => "BUCKLES",
                            Some(Governing::Delamination) => "LAYERS SEPARATE",
                            _ => "YIELDS",
                        }
                    } else {
                        "HOLDING"
                    };
                    ui.label(RichText::new(state).size(11.5).strong().color(if failed { DANGER } else { OK }));
                    ui.add_space(6.0);
                    // Utilisation colour bar.
                    let (bar, _) = ui.allocate_exact_size(Vec2::new(150.0, 8.0), Sense::hover());
                    for i in 0..30 {
                        let t0 = i as f32 / 30.0;
                        let seg = Rect::from_min_max(
                            Pos2::new(bar.left() + t0 * bar.width(), bar.top()),
                            Pos2::new(bar.left() + (t0 + 1.0 / 30.0) * bar.width(), bar.bottom()),
                        );
                        ui.painter().rect_filled(seg, 0.0, super::ui::turbo_pub(t0));
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("0").size(10.0).color(TEXT_DIM));
                        ui.add_space(116.0);
                        ui.label(RichText::new("100 %").size(10.0).color(TEXT_DIM));
                    });
                    ui.label(RichText::new("of strength used").size(10.0).color(TEXT_DIM));
                });
            });
        // Failure marker.
        if failed
            && let Some(p) = r.first_failure_at
            && r.governing != Some(Governing::Buckling)
        {
            let aspect = rect.width() as f64 / rect.height() as f64;
            let vp = self.camera.proj(aspect, self.renderer.radius()) * self.camera.view();
            let c = vp * glam::DVec4::new(p[0], p[1], p[2], 1.0);
            if c.w > 0.0 {
                let ndc = (c.x / c.w, c.y / c.w);
                let sp = Pos2::new(
                    rect.left() + ((ndc.0 + 1.0) * 0.5) as f32 * rect.width(),
                    rect.top() + ((1.0 - ndc.1) * 0.5) as f32 * rect.height(),
                );
                let painter = ui.painter();
                let pulse = (ui.input(|i| i.time) * 4.0).sin() as f32 * 3.0;
                painter.circle_stroke(sp, 14.0 + pulse, Stroke::new(2.0, DANGER));
                painter.circle_filled(sp, 3.0, DANGER);
                painter.text(
                    sp + Vec2::new(20.0, -18.0),
                    Align2::LEFT_BOTTOM,
                    "fails here",
                    FontId::proportional(12.0),
                    DANGER,
                );
                ui.ctx().request_repaint();
            }
        }
        let _ = BORDER;
    }
}

fn step_header(ui: &mut egui::Ui, n: usize, title: &str, done: bool) {
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(18.0, 18.0), Sense::hover());
        let color = if done { theme::ACCENT } else { theme::BORDER_STRONG };
        ui.painter().rect_filled(r, CornerRadius::same(theme::RADIUS), color);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, n.to_string(), FontId::proportional(11.0), Color32::WHITE);
        ui.label(RichText::new(title).strong().color(Color32::WHITE));
        let rect = ui.available_rect_before_wrap();
        ui.painter().hline(rect.left() + 4.0..=rect.right(), rect.center().y, Stroke::new(1.0, theme::BORDER));
    });
    ui.add_space(2.0);
}

impl App {
    /// Fill the load test from a study's [load_test] section (selectors become face names).
    pub(super) fn lt_from_study(&mut self) {
        let (Some(lt), Some(model)) = (self.study.load_test.clone(), &self.model) else {
            return;
        };
        let faces = sv_core::select_faces(&model.mesh, &model.surface.faces, &lt.on).unwrap_or_default();
        let keys: std::collections::HashSet<[u32; 3]> = faces.iter().map(|f| f.key()).collect();
        let mut names: Vec<String> = Vec::new();
        for (fi, f) in model.surface.faces.iter().enumerate() {
            if keys.contains(&f.key()) {
                let tri = 4 * fi;
                let name = &model.surface.region_names[model.surface.triangle_region[tri] as usize];
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        self.lt.load_faces = names;
        self.lt.through_bolt = lt.through_bolt;
        self.lt.direction = [Dir::Down, Dir::Up, Dir::PlusX, Dir::MinusX, Dir::PlusY, Dir::MinusY]
            .into_iter()
            .max_by(|a, b| {
                let d = |x: Dir| x.vector().iter().zip(&lt.direction).map(|(p, q)| p * q).sum::<f64>();
                d(*a).total_cmp(&d(*b))
            })
            .unwrap_or(Dir::Down);
        self.lt.target_kg = lt.target_kg;
        self.lt.self_weight = lt.self_weight;
        self.workspace = Workspace::LoadTest;
    }

    /// Store the load test in the study (for saving).
    pub(super) fn lt_to_study(&mut self) {
        if self.lt.load_faces.is_empty() {
            return;
        }
        self.study.load_test = Some(sv_core::study::LoadTestSettings {
            on: Selector::Groups(self.lt.load_faces.clone()),
            through_bolt: self.lt.through_bolt,
            direction: self.lt.direction.vector(),
            target_kg: self.lt.target_kg,
            self_weight: self.lt.self_weight,
        });
    }
}
