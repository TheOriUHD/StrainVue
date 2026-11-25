//! Guided "Load Test" workspace: supports, a load in kilograms, and a live test.
//!
//! The test really runs live: a background thread raises the load step by step, each
//! step a full static solve (with contact and bolt preload where set), and streams
//! every solved step here. The view follows the newest step, interpolating between
//! solved steps for smooth motion. After the failure is found, finer meshes check
//! the answer in the background.

use super::*;
use crate::theme::{self, BORDER, DANGER, OK, TEXT, TEXT_DIM, TEXT_FAINT, WARN};
use eframe::egui::{Align2, CornerRadius, FontId, Margin, RichText};
use std::sync::atomic::{AtomicBool, Ordering};
use sv_core::loadtest::{Governing, Step, StepEvent, TestLoad, TestResult, TestSpec};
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
    /// One solved load step of the live ramp.
    Step(Box<Step>),
    Level(Box<TestResult>),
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
    /// Results per mesh level (first: the live mesh; then refinements).
    pub levels: Vec<TestResult>,
    /// Solved steps of the live ramp, in increasing load.
    pub steps: Vec<Step>,
    pub job: Option<Receiver<LtMsg>>,
    pub cancel: Arc<AtomicBool>,
    /// Load shown in the view (follows the newest step while solving).
    pub show_kg: f64,
    /// Replaying the finished ramp.
    pub playing: bool,
    /// User took over with the slider.
    pub scrubbing: bool,
    pub error: Option<String>,
    /// Exaggeration so the failure load shows a visible but sane deflection.
    pub deform_scale: f32,
    /// Index of the step pair last uploaded, to skip redundant uploads.
    pub uploaded: Option<(usize, u32)>,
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
            steps: Vec::new(),
            job: None,
            cancel: Arc::new(AtomicBool::new(false)),
            show_kg: 0.0,
            playing: false,
            scrubbing: false,
            error: None,
            deform_scale: 0.0,
            uploaded: None,
        }
    }
}

impl LoadTestState {
    /// A live display exists (at least one solved step).
    pub fn live(&self) -> bool {
        !self.steps.is_empty()
    }
    /// Forget results (setup changed). Stops a running test.
    pub fn reset(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.job = None;
        self.levels.clear();
        self.steps.clear();
        self.uploaded = None;
        self.show_kg = 0.0;
    }
    pub fn last_kg_pub(&self) -> f64 {
        self.last_kg()
    }
    fn last_kg(&self) -> f64 {
        self.steps.last().map_or(0.0, |s| s.kg)
    }
    /// First solved step with a failure event.
    fn failure_step(&self) -> Option<&Step> {
        self.steps.iter().find(|s| s.event != StepEvent::Holding)
    }
    fn break_step(&self) -> Option<&Step> {
        self.steps.iter().find(|s| s.event == StepEvent::Break)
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
        self.lt.reset();
        self.lt.error = None;
        self.lt.show_kg = 0.0;
        self.lt.playing = false;
        self.lt.scrubbing = false;
        self.lt.deform_scale = 0.0;
        self.lt.picking = None;
        self.picking = false;
        let cancel = Arc::new(AtomicBool::new(false));
        self.lt.cancel = cancel.clone();
        let study = self.study.clone();
        let base = self.base_dir.clone();
        let mesh0 = (*model.mesh).clone();
        let (lo, hi) = mesh0.bbox();
        let diag = ((0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>()).sqrt();
        let target = self.lt.target_kg;
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let send = |m: LtMsg| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            let s0 = if study.mesh.size > 0.0 { study.mesh.size } else { diag / 20.0 };
            // Live ramp on the current mesh: every solved step goes to the view.
            let live = sv_core::loadtest::ramp(
                &study,
                mesh0.clone(),
                &spec,
                s0,
                target,
                &mut |step| {
                    send(LtMsg::Step(Box::new(step)));
                    !cancel.load(Ordering::Relaxed)
                },
                true,
            );
            match live {
                Ok((r, fields)) => {
                    let fields = Arc::new(fields);
                    send(LtMsg::Level(Box::new(r)));
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let b = sv_core::loadtest::buckling_kg(&study, &fields, &spec).ok().flatten();
                    send(LtMsg::Buckling(0, b));
                }
                Err(e) => {
                    send(LtMsg::Error(format!("{e:#}")));
                    send(LtMsg::Done);
                    return;
                }
            }
            // Check on finer meshes (stop before the mesh gets too large).
            let refine: [f64; 3] = [1.0, 1.45, 2.0];
            let mut dofs = 3 * mesh0.nodes.len();
            for k in 1..refine.len() {
                if cancel.load(Ordering::Relaxed) || dofs as f64 * (refine[k] / refine[k - 1]).powi(3) > 3.0e6 {
                    break;
                }
                let mut s = study.clone();
                let size = s0 / refine[k];
                match &mut s.geometry {
                    Geometry::File { .. } => s.mesh.size = size,
                    Geometry::Box { cells, .. } | Geometry::Tube { cells, .. } => {
                        for c in cells.iter_mut() {
                            *c = ((*c as f64) * refine[k]).round().max(1.0) as usize;
                        }
                    }
                }
                let mesh = match sv_core::build_mesh(&s, &base) {
                    Ok(m) => m,
                    Err(e) => {
                        send(LtMsg::Error(format!("refinement failed: {e:#}")));
                        break;
                    }
                };
                dofs = 3 * mesh.nodes.len();
                match sv_core::loadtest::ramp(
                    &study,
                    mesh,
                    &spec,
                    size,
                    target,
                    &mut |_| !cancel.load(Ordering::Relaxed),
                    false,
                ) {
                    Ok((r, fields)) => {
                        let fields = Arc::new(fields);
                        send(LtMsg::Level(Box::new(r)));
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
                LtMsg::Step(step) => {
                    if self.lt.deform_scale == 0.0
                        && step.kg > 0.0
                        && let Some(model) = &self.model
                    {
                        // The first steps are about 1/18 of the failure load: scale so that
                        // the failure deflection shows as 5 % of the part size.
                        let peak: Vec<f64> = step.u.iter().map(|v| *v as f64 * 18.0).collect();
                        self.lt.deform_scale = sv_render::auto_deform_scale(&peak, model.surface.radius(), 0.05);
                    }
                    self.status = format!(
                        "Load test: step {} at {} solved ({} PCG iterations)",
                        self.lt.steps.len() + 1,
                        fmt_kg(step.kg),
                        step.iterations
                    );
                    self.lt.steps.push(*step);
                    self.scene_workspace = None; // annotations switch to the live display
                }
                LtMsg::Level(r) => {
                    self.status = format!("Load test: {} DOF, {} steps in {:.1} s", r.mesh_dofs, r.steps, r.seconds);
                    self.lt.levels.push(*r);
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

    /// Per-frame: move the shown load and upload the interpolated state.
    pub(super) fn lt_frame(&mut self, dt: f64) {
        if self.lt.steps.is_empty() {
            return;
        }
        let Some(model) = &self.model else { return };
        if model.mesh.nodes.len() * 3 != self.lt.steps[0].u.len() {
            return;
        }
        let dt = dt.min(0.05);
        let last = self.lt.last_kg();
        let solving = self.lt.job.is_some() && self.lt.levels.is_empty();
        if self.lt.playing {
            self.lt.show_kg += last / 4.0 * dt;
            if self.lt.show_kg >= last {
                self.lt.show_kg = last;
                self.lt.playing = false;
            }
        } else if !self.lt.scrubbing {
            // Follow the newest solved step (critically damped, so it never overshoots).
            let gap = last - self.lt.show_kg;
            self.lt.show_kg += gap * (1.0 - (-dt * if solving { 7.0 } else { 4.0 }).exp());
            if gap.abs() < 1e-6 * last.max(1e-9) {
                self.lt.show_kg = last;
            }
        }
        let m = self.lt.show_kg.clamp(0.0, last);
        // Bracketing steps and blend.
        let steps = &self.lt.steps;
        let i = steps.partition_point(|s| s.kg <= m).saturating_sub(1).min(steps.len() - 1);
        let j = (i + 1).min(steps.len() - 1);
        let t = if j > i && steps[j].kg > steps[i].kg {
            ((m - steps[i].kg) / (steps[j].kg - steps[i].kg)) as f32
        } else {
            0.0
        };
        let key = (i, (t * 4096.0) as u32);
        if self.lt.uploaded == Some(key) {
            return;
        }
        self.lt.uploaded = Some(key);
        let (a, b) = (&steps[i], &steps[j]);
        let disp: Vec<[f32; 3]> = model
            .surface
            .node
            .iter()
            .map(|&n| {
                let n = 3 * n as usize;
                [0, 1, 2].map(|c| a.u[n + c] + t * (b.u[n + c] - a.u[n + c]))
            })
            .collect();
        self.renderer.set_displacement(Some(&disp));
        let util: Vec<f32> = model
            .surface
            .node
            .iter()
            .map(|&n| {
                let n = n as usize;
                a.utilisation[n] + t * (b.utilisation[n] - a.utilisation[n])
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
        step_header(ui, 2, "How it's made", true);
        if self.material_picker(ui) {
            self.lt.levels.clear();
            self.lt.steps.clear();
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
                Constraint::Contact { .. } => ("Rests on", Color32::from_rgb(0x4C, 0x9A, 0xE6)),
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
                            preload: None,
                            grade: None,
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
                            preload: None,
                            grade: None,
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
                                self.lt.reset();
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
        self.lt_load_settings(ui);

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

    /// Direction, target mass and own weight of the test load.
    pub(super) fn lt_load_settings(&mut self, ui: &mut egui::Ui) {
        theme::row(ui, "Direction", |ui| {
            let mut d = self.lt.direction;
            egui::ComboBox::from_id_salt(ui.scope_id().with("lt_dir"))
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
    }

    // ---------- right panel: verdict ----------

    pub(super) fn lt_verdict(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        let solving = self.lt.job.is_some() && self.lt.levels.is_empty();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Result").strong().size(14.0).color(Color32::WHITE));
            if self.lt.job.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::tool_button(ui, "Stop", false).on_hover_text("Stop the test").clicked() {
                        self.lt.cancel.store(true, Ordering::Relaxed);
                    }
                    ui.spinner();
                });
            }
        });
        let target = self.lt.target_kg;
        if self.lt.steps.is_empty() {
            ui.add_space(4.0);
            let msg = if self.lt.job.is_some() {
                "Setting up the solver…"
            } else {
                "Set the supports and the load, then run the test."
            };
            ui.label(RichText::new(msg).color(TEXT_DIM));
            return;
        }
        ui.add_space(6.0);
        let r = self.lt.levels.last().cloned();
        match (solving, r.as_ref().and_then(|r| r.capacity_kg)) {
            (true, _) => {
                let last = self.lt.steps.last().unwrap();
                let (color, head) = match self.lt.failure_step() {
                    Some(f) => (WARN, format!("Damage from {}", fmt_kg(f.kg))),
                    None => (TEXT_DIM, format!("{} holding", fmt_kg(last.kg))),
                };
                verdict_box(
                    ui,
                    color,
                    "TESTING",
                    &head,
                    &format!("{:.0} % of strength used at {}", 100.0 * last.peak, fmt_kg(last.kg)),
                    &format!("Must hold {}", fmt_kg(target)),
                );
            }
            (false, Some(cap)) => {
                let margin = cap / target;
                let (verdict, color) = if margin >= 2.0 {
                    ("PASS", OK)
                } else if margin >= 1.0 {
                    ("MARGINAL", WARN)
                } else {
                    ("FAIL", DANGER)
                };
                let why = match r.as_ref().and_then(|r| r.governing) {
                    Some(Governing::Delamination) => "then the printed layers start to separate",
                    Some(Governing::Buckling) => "then it buckles (bends away sideways)",
                    _ => "then the material starts to yield",
                };
                verdict_box(
                    ui,
                    color,
                    verdict,
                    &format!("Holds up to {}", fmt_kg(cap)),
                    why,
                    &format!("Must hold {} → margin {margin:.1}×", fmt_kg(target)),
                );
            }
            (false, None) => {
                ui.label(RichText::new("No failure found for this load direction.").color(TEXT));
            }
        }

        if let Some(r) = &r {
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
        }

        theme::section(ui, "Live test");
        let last = self.lt.last_kg();
        theme::row(ui, "Load shown", |ui| {
            ui.label(RichText::new(fmt_kg(self.lt.show_kg)).monospace().strong().color(Color32::WHITE))
        });
        let mut kg = self.lt.show_kg;
        let resp = ui.add_sized(
            [ui.available_width(), 18.0],
            egui::Slider::new(&mut kg, 0.0..=last.max(1e-9)).show_value(false),
        );
        if resp.dragged() || resp.changed() {
            self.lt.show_kg = kg;
            self.lt.scrubbing = true;
            self.lt.playing = false;
        }
        ui.horizontal(|ui| {
            let label = if self.lt.playing { "Pause" } else { "Replay" };
            if ui.add_enabled(!solving, egui::Button::new(label)).clicked() {
                if !self.lt.playing && self.lt.show_kg >= last * 0.999 {
                    self.lt.show_kg = 0.0;
                }
                self.lt.playing = !self.lt.playing;
                self.lt.scrubbing = false;
            }
            if self.lt.scrubbing && ui.button("Follow").on_hover_text("Jump back to the newest step").clicked() {
                self.lt.scrubbing = false;
            }
            ui.label(RichText::new(format!("{} solved steps", self.lt.steps.len())).size(12.0).color(TEXT_DIM));
        });
        // What the current step shows: contact and bolts.
        let steps = &self.lt.steps;
        let i = steps.partition_point(|s| s.kg <= self.lt.show_kg).saturating_sub(1).min(steps.len() - 1);
        let st = &steps[i];
        if let Some(c) = st.contact {
            theme::row(ui, "In contact", |ui| ui.label(theme::value_text(format!("{:.0} %", 100.0 * c))));
        }
        for (name, t, proof) in &st.bolts {
            theme::row(ui, name, |ui| {
                let col = if t > proof { DANGER } else { TEXT };
                ui.label(
                    RichText::new(format!("{:.2} kN  ({:.0} % proof)", t / 1000.0, 100.0 * t / proof))
                        .monospace()
                        .color(col),
                )
            });
        }

        if self.lt.levels.len() > 1 || (self.lt.job.is_some() && !self.lt.levels.is_empty()) {
            theme::section(ui, "Mesh check");
            for (i, l) in self.lt.levels.iter().enumerate() {
                theme::row(ui, &format!("Mesh {}", i + 1), |ui| {
                    ui.label(theme::value_text(format!(
                        "{:>9} DOF  {:>8}  {:.1}s",
                        l.mesh_dofs,
                        l.capacity_kg.map_or("—".into(), fmt_kg),
                        l.seconds
                    )));
                });
            }
            if self.lt.job.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Checking on a finer mesh…").size(12.0).color(TEXT_DIM));
                });
            } else if self.lt.levels.len() >= 2 {
                let n = self.lt.levels.len();
                if let (Some(a), Some(b)) = (self.lt.levels[n - 2].capacity_kg, self.lt.levels[n - 1].capacity_kg) {
                    let change = (b - a).abs() / b;
                    ui.label(
                        RichText::new(format!("Last refinement changed the result by {:.1} %", 100.0 * change))
                            .size(12.0)
                            .color(if change < 0.05 { OK } else { WARN }),
                    );
                }
            }
        }

        theme::section(ui, "Assumptions");
        let nonlinear = self.lt.levels.first().is_some_and(|r| r.nonlinear);
        ui.label(
            RichText::new(if nonlinear {
                "Elastic material with contact and bolt preload solved at every step. Ductile metals carry more after first yield; plastics creep under long-term load. Design for a margin of at least 2×."
            } else {
                "Linear elastic with typical material data and ideal supports. Ductile metals carry more after first yield; plastics creep under long-term load. Design for a margin of at least 2×."
            })
            .size(11.5)
            .color(TEXT_FAINT),
        );
    }

    /// Viewport overlay: load readout and the failure marker.
    pub(super) fn lt_overlay(&self, ui: &egui::Ui, rect: Rect) {
        if self.lt.steps.is_empty() {
            return;
        }
        let m = self.lt.show_kg;
        let first = self.lt.failure_step();
        let brk = self.lt.break_step();
        let failed = first.is_some_and(|f| m >= f.kg * 0.9999);
        let broken = brk.is_some_and(|f| m >= f.kg * 0.9999);
        let steps = &self.lt.steps;
        let i = steps.partition_point(|s| s.kg <= m).saturating_sub(1).min(steps.len() - 1);
        let peak = steps[i].peak;
        let solving = self.lt.job.is_some() && self.lt.levels.is_empty();
        egui::Area::new(egui::Id::unique("lt_hud"))
            .fixed_pos(rect.left_top() + Vec2::new(10.0, 10.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                theme::overlay_frame().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("LOAD").size(11.0).color(TEXT_DIM).strong());
                        if solving {
                            ui.label(RichText::new("● LIVE").size(11.0).color(DANGER).strong());
                        }
                    });
                    ui.label(RichText::new(fmt_kg(m)).size(26.0).strong().color(if failed {
                        DANGER
                    } else {
                        Color32::WHITE
                    }));
                    let state = if broken {
                        "BREAKS"
                    } else if failed {
                        match first.map(|f| f.mode) {
                            Some(FailureMode::Delamination) => "LAYERS SEPARATE",
                            _ => "YIELDS",
                        }
                    } else {
                        "HOLDING"
                    };
                    ui.label(RichText::new(state).size(12.5).strong().color(if failed { DANGER } else { OK }));
                    ui.add_space(6.0);
                    // Utilisation bar with the current peak marked.
                    let (bar, _) = ui.allocate_exact_size(Vec2::new(170.0, 9.0), Sense::hover());
                    for k in 0..34 {
                        let t0 = k as f32 / 34.0;
                        let seg = Rect::from_min_max(
                            Pos2::new(bar.left() + t0 * bar.width(), bar.top()),
                            Pos2::new(bar.left() + (t0 + 1.0 / 34.0) * bar.width(), bar.bottom()),
                        );
                        ui.painter().rect_filled(seg, 0.0, super::ui::turbo_pub(t0));
                    }
                    let x = bar.left() + (peak.min(1.0) as f32) * bar.width();
                    ui.painter().vline(x, bar.top() - 3.0..=bar.bottom() + 3.0, Stroke::new(2.0, Color32::WHITE));
                    ui.label(
                        RichText::new(format!("{:.0} % of strength used (peak)", 100.0 * peak))
                            .size(11.5)
                            .color(TEXT_DIM),
                    );
                });
            });
        // Failure marker at the deformed position.
        if failed
            && let Some(f) = first
            && let Some(model) = &self.model
            && f.peak_node < model.mesh.nodes.len()
        {
            let n = f.peak_node;
            let s = self.lt.deform_scale as f64;
            let p = [0, 1, 2].map(|c| model.mesh.nodes[n][c] + s * steps[i].u[3 * n + c] as f64);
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
                    if broken { "breaks here" } else { "fails here" },
                    FontId::proportional(13.0),
                    DANGER,
                );
                ui.ctx().request_repaint();
            }
        }
        let _ = BORDER;
    }
}

fn verdict_box(ui: &mut egui::Ui, color: Color32, verdict: &str, headline: &str, why: &str, target: &str) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(Stroke::new(1.0, color))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(verdict).strong().size(13.0).color(color));
            ui.label(RichText::new(headline).size(21.0).strong().color(Color32::WHITE));
            ui.label(RichText::new(why).size(12.5).color(TEXT));
            ui.add_space(2.0);
            ui.label(RichText::new(target).size(12.5).color(TEXT_DIM));
        });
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
