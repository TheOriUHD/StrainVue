//! Breaking-point test: all loads (except own weight) rise together, step by step, each
//! step a real solve, until the part fails. Steps stream to the view while solving.

use super::*;
use crate::theme::{self, DANGER, OK, TEXT, TEXT_DIM, TEXT_FAINT, WARN};
use eframe::egui::{Align2, CornerRadius, FontId, Margin, RichText};
use std::sync::atomic::{AtomicBool, Ordering};
use sv_core::loadtest::{Governing, Step, StepEvent, TestResult};
use sv_core::process::FailureMode;

pub(super) enum RampMsg {
    Step(Box<Step>),
    Done(Result<Box<TestResult>, String>),
    /// Buckling factor, and whether the test ran to the end (not stopped).
    Buckling(Option<f64>, bool),
}

/// A finished test, kept so running the same test again shows it at once.
#[derive(Clone)]
pub(super) struct CachedRamp {
    steps: Vec<Step>,
    result: TestResult,
    buckling: Option<f64>,
}

/// Finished tests kept in memory (each holds every step's field: tens of MB at most).
const RAMP_CACHE: usize = 4;

#[derive(Default)]
pub(super) struct RampState {
    pub steps: Vec<Step>,
    pub result: Option<TestResult>,
    pub job: Option<Receiver<RampMsg>>,
    pub cancel: Arc<AtomicBool>,
    /// Load factor shown (follows the newest step while solving).
    pub show: f64,
    pub playing: bool,
    pub scrubbing: bool,
    pub deform_scale: f32,
    pub uploaded: Option<(usize, u32)>,
    pub error: Option<String>,
    /// Buckling factor (computed after the ramp).
    pub buckling: Option<f64>,
    pub buckling_done: bool,
    /// Progress and Stop for the running test.
    pub monitor: Option<Arc<sv_fem::monitor::Monitor>>,
    pub started: Option<std::time::Instant>,
    /// What this test was run on (for the cache).
    pub key: Option<(u64, u64, u64)>,
}

impl RampState {
    pub fn reset(&mut self) {
        self.stop();
        *self = RampState::default();
    }
    /// Stop the test: it ends here at once (what was solved stays); the engine notices
    /// within an iteration and drops the rest.
    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(m) = &self.monitor {
            m.cancel();
        }
        if self.job.take().is_some() {
            if self.result.is_none() {
                self.error = Some("Stopped.".into());
            }
            self.buckling_done = true;
        }
    }
    pub fn last(&self) -> f64 {
        self.steps.last().map_or(0.0, |s| s.kg)
    }
    pub fn running(&self) -> bool {
        self.job.is_some()
    }
    fn step_at(&self, m: f64) -> Option<&Step> {
        let i = self.steps.partition_point(|s| s.kg <= m).saturating_sub(1);
        self.steps.get(i.min(self.steps.len().saturating_sub(1)))
    }
    fn failure(&self) -> Option<&Step> {
        self.steps.iter().find(|s| s.event != StepEvent::Holding)
    }
    fn broken(&self) -> Option<&Step> {
        self.steps.iter().find(|s| s.event == StepEvent::Break)
    }
}

/// "2.4×" or, with a single weight in the study, "2.4× (120 kg)".
pub(super) fn fmt_factor(study: &Study, f: f64) -> String {
    let weights: Vec<f64> =
        study.loads.iter().filter_map(|l| if let Load::Weight { mass, .. } = l { Some(*mass) } else { None }).collect();
    let others = study.loads.iter().filter(|l| !matches!(l, Load::Weight { .. } | Load::Gravity { .. })).count();
    let x = if f >= 100.0 { format!("{f:.0}×") } else { format!("{f:.2}×") };
    if weights.len() == 1 && others == 0 { format!("{} ({x})", fmt_kg(weights[0] * f)) } else { x }
}

pub(super) fn fmt_kg(kg: f64) -> String {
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
    /// Start the breaking-point test on the current study and mesh.
    pub(super) fn ramp_run(&mut self, ctx: &egui::Context) {
        let Some(model) = &self.model else { return };
        if self.study.constraints.is_empty() || self.study.loads.iter().all(|l| matches!(l, Load::Gravity { .. })) {
            self.ramp.error = Some("Add a support and a load first.".into());
            return;
        }
        self.ramp.reset();
        let job = super::engine::Job { generation: self.mesh_gen, mesh: model.mesh.clone(), study: self.study.clone() };
        let key = job.key();
        self.ramp.key = Some(key);
        self.display = Display::Breaking;
        self.scene_key = 0;
        // The same test on the same setup: show the finished run straight away.
        if let Some(i) = self.ramp_cache.iter().position(|(k, _)| *k == key) {
            let (k, c) = self.ramp_cache.remove(i);
            self.ramp_cache.push((k, c.clone()));
            self.ramp.steps = c.steps;
            self.ramp.buckling = c.buckling;
            self.ramp.buckling_done = true;
            self.status = format!("Breaking test: {} steps (unchanged since the last run)", c.result.steps);
            self.ramp.result = Some(c.result);
            if let Some(st) = self.ramp.steps.iter().find(|s| s.kg > 0.0).cloned() {
                self.set_ramp_deform(&st);
            }
            return;
        }
        let monitor = sv_fem::monitor::Monitor::new();
        self.ramp.monitor = Some(monitor.clone());
        self.ramp.started = Some(std::time::Instant::now());
        self.ramp.job = Some(self.engine.ramp(job, monitor, ctx));
    }

    fn set_ramp_deform(&mut self, step: &Step) {
        if let Some(model) = &self.model {
            // Early steps are ~1/18 of the failure load: show that deflection at 5 % of the part.
            let peak: Vec<f64> = step.u.iter().map(|v| *v as f64 * 18.0).collect();
            self.ramp.deform_scale = sv_render::auto_deform_scale(&peak, model.surface.radius(), 0.05);
        }
    }

    pub(super) fn ramp_poll(&mut self) {
        let Some(rx) = &self.ramp.job else { return };
        let mut msgs = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(m) => msgs.push(m),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // The engine dropped the test without a final answer (it failed inside).
                    if !msgs.iter().any(|m| matches!(m, RampMsg::Done(_) | RampMsg::Buckling(..))) {
                        msgs.push(RampMsg::Done(Err("The breaking test stopped without a result (internal error).".into())));
                    }
                    break;
                }
            }
        }
        for m in msgs {
            match m {
                RampMsg::Step(step) => {
                    if self.ramp.deform_scale == 0.0 && step.kg > 0.0 {
                        self.set_ramp_deform(&step);
                    }
                    self.status = format!(
                        "Breaking test: step {} at {} of your loads",
                        self.ramp.steps.len() + 1,
                        fmt_factor(&self.study, step.kg)
                    );
                    self.ramp.steps.push(*step);
                }
                RampMsg::Done(Ok(r)) => {
                    self.status = format!("Breaking test: {} steps in {:.1} s", r.steps, r.seconds);
                    self.ramp.result = Some(*r);
                }
                RampMsg::Done(Err(e)) => {
                    self.ramp.error = Some(e);
                    self.ramp.job = None;
                }
                RampMsg::Buckling(b, complete) => {
                    self.ramp.buckling = b;
                    self.ramp.buckling_done = true;
                    self.ramp.job = None;
                    if complete && let (Some(key), Some(result)) = (self.ramp.key, &self.ramp.result) {
                        self.ramp_cache.retain(|(k, _)| *k != key);
                        if self.ramp_cache.len() >= RAMP_CACHE {
                            self.ramp_cache.remove(0);
                        }
                        let c = CachedRamp { steps: self.ramp.steps.clone(), result: result.clone(), buckling: b };
                        self.ramp_cache.push((key, c));
                    }
                }
            }
        }
        if self.ramp.result.is_some() && self.ramp.cancel.load(Ordering::Relaxed) {
            self.ramp.job = None;
        }
    }

    /// Per frame while showing the breaking test: move the shown factor and upload the
    /// interpolated state.
    pub(super) fn ramp_frame(&mut self, dt: f64) {
        if self.ramp.steps.is_empty() {
            return;
        }
        let Some(model) = &self.model else { return };
        if model.mesh.nodes.len() * 3 != self.ramp.steps[0].u.len() {
            return;
        }
        let dt = dt.min(0.05);
        let last = self.ramp.last();
        if self.ramp.playing {
            self.ramp.show += last / 4.0 * dt;
            if self.ramp.show >= last {
                self.ramp.show = last;
                self.ramp.playing = false;
            }
        } else if !self.ramp.scrubbing {
            let gap = last - self.ramp.show;
            self.ramp.show += gap * (1.0 - (-dt * 6.0).exp());
            if gap.abs() < 1e-6 * last.max(1e-9) {
                self.ramp.show = last;
            }
        }
        let m = self.ramp.show.clamp(0.0, last);
        let steps = &self.ramp.steps;
        let i = steps.partition_point(|s| s.kg <= m).saturating_sub(1).min(steps.len() - 1);
        let j = (i + 1).min(steps.len() - 1);
        let t = if j > i && steps[j].kg > steps[i].kg {
            ((m - steps[i].kg) / (steps[j].kg - steps[i].kg)) as f32
        } else {
            0.0
        };
        let key = (i, (t * 4096.0) as u32);
        if self.ramp.uploaded == Some(key) {
            return;
        }
        self.ramp.uploaded = Some(key);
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
    }

    /// Right panel while the breaking test is shown.
    pub(super) fn ramp_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Breaking test").family(theme::semibold()).size(14.0).color(Color32::WHITE));
            if self.ramp.running() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::tool_button(ui, "Stop", false).clicked() {
                        self.ramp.stop();
                    }
                    ui.spinner();
                });
            }
        });
        ui.add_space(6.0);
        if let Some(e) = &self.ramp.error {
            let color = if e == "Stopped." { TEXT_DIM } else { DANGER };
            ui.add(egui::Label::new(RichText::new(e).color(color)).wrap());
            let e = e.clone();
            self.merge_offer(ui, &e);
            return;
        }
        self.ramp_progress(ui);
        if self.ramp.steps.is_empty() {
            return;
        }
        let study = self.study.clone();
        match &self.ramp.result {
            None => {
                let last = self.ramp.steps.last().unwrap();
                let head = match self.ramp.failure() {
                    Some(f) => format!("Damage from {}", fmt_factor(&study, f.kg)),
                    None => format!("Holding {}", fmt_factor(&study, last.kg)),
                };
                verdict(ui, WARN, "TESTING", &head, &format!("{:.0} % of strength used", 100.0 * last.peak));
            }
            Some(r) if r.unloaded_utilisation.is_some() => {
                let u = r.unloaded_utilisation.unwrap_or(1.0);
                let tightened =
                    study.constraints.iter().any(|c| matches!(c, Constraint::Bolt { preload: Some(_), .. }));
                let why = if tightened {
                    format!(
                        "Tightening the screws already uses {:.0} % of the strength. Set them to Snug or lower the clamp force.",
                        100.0 * u
                    )
                } else {
                    format!("Its own weight already uses {:.0} % of the strength.", 100.0 * u)
                };
                verdict(ui, DANGER, "FAILS WITH NO LOAD", "Overloaded before any load is added", &why);
            }
            Some(r) => match r.capacity_kg {
                Some(cap) => {
                    let (word, color) = if cap >= 2.0 {
                        ("HOLDS", OK)
                    } else if cap >= 1.0 {
                        ("HOLDS, LOW MARGIN", WARN)
                    } else {
                        ("FAILS", DANGER)
                    };
                    let why = match r.governing {
                        Some(Governing::Delamination) => "first damage: the printed layers separate",
                        Some(Governing::Buckling) => "first damage: it buckles",
                        _ => "first damage: the material yields",
                    };
                    let brk =
                        r.break_kg.map_or(String::new(), |b| format!(", breaks at about {}", fmt_factor(&study, b)));
                    verdict(
                        ui,
                        color,
                        word,
                        &format!("First damage at {} your loads", fmt_factor(&study, cap)),
                        &format!("{why}{brk}"),
                    );
                }
                None => verdict(
                    ui,
                    OK,
                    "DOES NOT FAIL",
                    "Holds well past 3× your loads",
                    "The loads barely stress the part. Check that they are not on held faces.",
                ),
            },
        }
        if let Some(r) = &self.ramp.result {
            for w in &r.warnings {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("⚠ {w}")).size(12.0).color(WARN));
            }
            theme::section(ui, "Failure loads");
            let f = |v: Option<f64>| v.map_or("—".to_string(), |x| fmt_factor(&study, x));
            theme::row(ui, "First damage", |ui| ui.label(theme::value_text(f(r.first_failure_kg))));
            theme::row(ui, "Breaks (est.)", |ui| {
                ui.label(theme::value_text(f(r.break_kg)));
                super::widgets::help(
                    ui,
                    "Linear-elastic model with typical material data. Metals carry more after first yield; \
                     plastics creep under sustained load. Aim for 2× or more.",
                );
            });
            theme::row(ui, "Buckles", |ui| {
                if self.ramp.buckling_done {
                    ui.label(theme::value_text(f(self.ramp.buckling)))
                } else {
                    ui.label(RichText::new("checking…").color(TEXT_DIM))
                }
            });
        }
        // What the timeline (bottom of the view) is showing right now.
        theme::section(ui, "At this point");
        if let Some(st) = self.ramp.step_at(self.ramp.show) {
            theme::row(ui, "Strength used", |ui| ui.label(theme::value_text(format!("{:.0} %", 100.0 * st.peak))));
        }
        if let Some(st) = self.ramp.step_at(self.ramp.show) {
            if let Some(c) = st.contact {
                theme::row(ui, "In contact", |ui| ui.label(theme::value_text(format!("{:.0} %", 100.0 * c))));
            }
            for (name, t, proof) in &st.bolts {
                theme::row(ui, name, |ui| {
                    let col = if t > proof { DANGER } else { TEXT };
                    ui.label(
                        RichText::new(format!("{:.2} kN ({:.0} % proof)", t / 1000.0, 100.0 * t / proof)).color(col),
                    )
                });
            }
        }
    }

    /// Timeline along the bottom of the view: drag or click to scrub through the solved
    /// steps (deformation and stress follow), play/pause, markers at first damage and break.
    pub(super) fn ramp_timeline(&mut self, ui: &egui::Ui, rect: Rect) {
        if self.ramp.steps.is_empty() {
            return;
        }
        let last = self.ramp.last().max(1e-12);
        // Leave the axes gizmo (bottom left) uncovered.
        let width = (rect.width() - 100.0).max(200.0);
        let study = self.study.clone();
        egui::Area::new(egui::Id::unique("ramp_timeline"))
            .fixed_pos(Pos2::new(rect.left() + 80.0, rect.bottom() - 72.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                theme::overlay_frame().inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(width - 20.0);
                    ui.horizontal(|ui| {
                        // Play / pause.
                        let (b, resp) = ui.allocate_exact_size(Vec2::new(34.0, 34.0), Sense::click());
                        let p = ui.painter();
                        p.rect_filled(
                            b,
                            CornerRadius::same(17),
                            if resp.hovered() { theme::ACCENT_HOVER } else { theme::ACCENT },
                        );
                        let c = b.center();
                        if self.ramp.playing {
                            for dx in [-4.0, 4.0] {
                                p.rect_filled(
                                    Rect::from_center_size(c + Vec2::new(dx, 0.0), Vec2::new(4.0, 13.0)),
                                    0.0,
                                    Color32::WHITE,
                                );
                            }
                        } else {
                            p.add(egui::Shape::convex_polygon(
                                vec![c + Vec2::new(-4.0, -7.0), c + Vec2::new(7.0, 0.0), c + Vec2::new(-4.0, 7.0)],
                                Color32::WHITE,
                                Stroke::NONE,
                            ));
                        }
                        resp.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                true,
                                if self.ramp.playing { "Pause" } else { "Play" },
                            )
                        });
                        if resp.clicked() {
                            if !self.ramp.playing && self.ramp.show >= last * 0.999 {
                                self.ramp.show = 0.0;
                            }
                            self.ramp.playing = !self.ramp.playing;
                            self.ramp.scrubbing = false;
                        }
                        ui.add_space(8.0);
                        // Track.
                        let w = ui.available_width() - 160.0;
                        let (area, resp) =
                            ui.allocate_exact_size(Vec2::new(w.max(100.0), 34.0), Sense::click_and_drag());
                        let track = Rect::from_min_max(
                            Pos2::new(area.left(), area.center().y - 3.0),
                            Pos2::new(area.right(), area.center().y + 3.0),
                        );
                        let x_of = |m: f64| track.left() + (m / last) as f32 * track.width();
                        let p = ui.painter();
                        // Coloured by how much strength each stretch of the test uses.
                        for pair in self.ramp.steps.windows(2) {
                            let seg = Rect::from_min_max(
                                Pos2::new(x_of(pair[0].kg), track.top()),
                                Pos2::new(x_of(pair[1].kg), track.bottom()),
                            );
                            p.rect_filled(seg, 0.0, super::ui::turbo_pub(pair[1].peak.min(1.0) as f32));
                        }
                        // Step ticks.
                        for st in &self.ramp.steps {
                            let x = x_of(st.kg);
                            p.vline(
                                x,
                                track.bottom()..=track.bottom() + 4.0,
                                Stroke::new(1.0, Color32::from_white_alpha(70)),
                            );
                        }
                        // Markers: first damage and break.
                        for (st, color, text) in
                            [(self.ramp.failure(), WARN, "damage"), (self.ramp.broken(), DANGER, "breaks")]
                        {
                            if let Some(st) = st {
                                let x = x_of(st.kg);
                                p.vline(x, area.top()..=area.bottom(), Stroke::new(2.0, color));
                                // Damage labels above the track, break labels below: they never
                                // cover each other, however close the two are. Labels flip to the
                                // left near the end so they never run into the readout.
                                let y = if text == "damage" { area.top() - 1.0 } else { area.bottom() + 1.0 };
                                let v = if text == "damage" { egui::Align::TOP } else { egui::Align::BOTTOM };
                                let (pos, align) = if x > track.right() - 60.0 {
                                    (Pos2::new(x - 4.0, y), Align2([egui::Align::RIGHT, v]))
                                } else {
                                    (Pos2::new(x + 4.0, y), Align2([egui::Align::LEFT, v]))
                                };
                                p.text(pos, align, text, FontId::proportional(11.0), color);
                            }
                        }
                        // Handle.
                        let hx = x_of(self.ramp.show.clamp(0.0, last));
                        p.circle_filled(Pos2::new(hx, track.center().y), 8.0, Color32::WHITE);
                        p.circle_stroke(Pos2::new(hx, track.center().y), 8.0, Stroke::new(2.0, theme::ACCENT));
                        resp.widget_info(|| egui::WidgetInfo::slider(true, self.ramp.show, "Timeline"));
                        if (resp.dragged() || resp.clicked())
                            && let Some(pos) = resp.interact_pointer_pos()
                        {
                            let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64;
                            self.ramp.show = t * last;
                            self.ramp.scrubbing = true;
                            self.ramp.playing = false;
                        }
                        if resp.hovered() || resp.dragged() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                        }
                        // Readout.
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(fmt_factor(&study, self.ramp.show))
                                    .family(theme::semibold())
                                    .size(12.5)
                                    .color(Color32::WHITE),
                            );
                            let follow = self.ramp.running() && self.ramp.scrubbing;
                            if follow && ui.small_button("Follow live").clicked() {
                                self.ramp.scrubbing = false;
                            } else if !follow {
                                ui.label(
                                    RichText::new(format!("{} steps", self.ramp.steps.len()))
                                        .size(11.5)
                                        .color(TEXT_DIM),
                                );
                            }
                        });
                    });
                });
            });
    }

    /// Viewport readout and failure marker during the breaking test.
    pub(super) fn ramp_overlay(&self, ui: &egui::Ui, rect: Rect) {
        if self.ramp.steps.is_empty() {
            return;
        }
        let m = self.ramp.show;
        let first = self.ramp.failure();
        let failed = first.is_some_and(|f| m >= f.kg * 0.9999);
        let broken = self.ramp.broken().is_some_and(|f| m >= f.kg * 0.9999);
        let Some(st) = self.ramp.step_at(m) else { return };
        egui::Area::new(egui::Id::unique("ramp_hud"))
            .fixed_pos(rect.left_top() + Vec2::new(10.0, 46.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                theme::overlay_frame().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("LOAD").size(11.0).color(TEXT_DIM).family(theme::semibold()));
                        if self.ramp.running() {
                            ui.label(RichText::new("● LIVE").size(11.0).color(DANGER).family(theme::semibold()));
                        }
                    });
                    ui.label(
                        RichText::new(fmt_factor(&self.study, m))
                            .size(24.0)
                            .family(theme::semibold())
                            .color(if failed { DANGER } else { Color32::WHITE }),
                    );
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
                    ui.label(RichText::new(state).size(12.0).family(theme::semibold()).color(if failed {
                        DANGER
                    } else {
                        OK
                    }));
                    ui.add_space(4.0);
                    let (bar, _) = ui.allocate_exact_size(Vec2::new(170.0, 9.0), Sense::hover());
                    for k in 0..34 {
                        let t0 = k as f32 / 34.0;
                        let seg = Rect::from_min_max(
                            Pos2::new(bar.left() + t0 * bar.width(), bar.top()),
                            Pos2::new(bar.left() + (t0 + 1.0 / 34.0) * bar.width(), bar.bottom()),
                        );
                        ui.painter().rect_filled(seg, 0.0, super::ui::turbo_pub(t0));
                    }
                    let x = bar.left() + (st.peak.min(1.0) as f32) * bar.width();
                    ui.painter().vline(x, bar.top() - 3.0..=bar.bottom() + 3.0, Stroke::new(2.0, Color32::WHITE));
                    ui.label(
                        RichText::new(format!("{:.0} % of strength used", 100.0 * st.peak)).size(12.0).color(TEXT_DIM),
                    );
                });
            });
        if failed
            && let Some(f) = first
            && let Some(model) = &self.model
            && f.peak_node < model.mesh.nodes.len()
        {
            let n = f.peak_node;
            let s = self.ramp.deform_scale as f64;
            let p = [0, 1, 2].map(|c| model.mesh.nodes[n][c] + s * st.u[3 * n + c] as f64);
            if let Some(sp) = self.to_screen(rect, p) {
                let painter = ui.painter();
                let pulse = (ui.input(|i| i.time) * 4.0).sin() as f32 * 3.0;
                painter.circle_stroke(sp, 14.0 + pulse, Stroke::new(2.0, DANGER));
                painter.circle_filled(sp, 3.0, DANGER);
                painter.text(
                    sp + Vec2::new(20.0, -18.0),
                    Align2::LEFT_BOTTOM,
                    if broken { "breaks here" } else { "fails here" },
                    FontId::proportional(12.5),
                    DANGER,
                );
                ui.ctx().request_repaint();
            }
        }
    }
}

impl App {
    /// While the test runs: what the solver is doing, with a slim progress bar. Hidden for
    /// the first moments so a quick (warm) start never flashes it.
    fn ramp_progress(&self, ui: &mut egui::Ui) {
        let (Some(m), Some(t0)) = (&self.ramp.monitor, self.ramp.started) else { return };
        if !self.ramp.running() || self.ramp.cancel.load(Ordering::Relaxed) {
            return;
        }
        progress_view(ui, m, t0);
    }
}

/// What a running job is doing, with a slim progress bar, what the stage means and where
/// it runs. Hidden for the first moments so a quick job never flashes it.
pub(super) fn progress_view(ui: &mut egui::Ui, m: &sv_fem::monitor::Monitor, t0: std::time::Instant) {
    let ctx = ui.ctx().clone();
    let waited = t0.elapsed().as_secs_f32();
    if waited < 0.3 {
        ctx.request_repaint_after(std::time::Duration::from_millis(300));
        return;
    }
    let p = m.progress();
    let stage = if p.stage.is_empty() { "Starting".to_string() } else { p.stage.clone() };
    ui.horizontal(|ui| {
        ui.label(RichText::new(&stage).size(12.0).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Overall when the job knows it, else how far the solve running now is.
            let right = match p.overall {
                Some(f) => format!("{:.0} %", 100.0 * f),
                None if p.solve > 0.0 => format!("{:.0} %  ·  {waited:.0} s", 100.0 * p.solve),
                None => format!("{waited:.0} s"),
            };
            ui.label(RichText::new(right).monospace().size(12.0).color(TEXT_DIM));
        });
    });
    let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(bar, CornerRadius::same(2), theme::BG_ACTIVE);
    let fill = match p.overall {
        Some(f) => Some((f as f32).clamp(0.0, 1.0)),
        None if p.solve > 0.0 => Some((p.solve as f32).clamp(0.02, 1.0)),
        None => None,
    };
    match fill {
        Some(f) => {
            let w = (bar.width() * f).max(4.0);
            painter.rect_filled(Rect::from_min_size(bar.min, Vec2::new(w, bar.height())), CornerRadius::same(2), theme::ACCENT);
        }
        None => {
            // Unknown length: a sweeping segment.
            let t = (ui.input(|i| i.time) * 0.8).fract() as f32;
            let seg = bar.width() * 0.25;
            let x0 = bar.left() - seg + t * (bar.width() + seg);
            let r = Rect::from_min_max(
                Pos2::new(x0.max(bar.left()), bar.top()),
                Pos2::new((x0 + seg).min(bar.right()), bar.bottom()),
            );
            painter.rect_filled(r, CornerRadius::same(2), theme::ACCENT);
        }
    }
    let what = match stage.as_str() {
        "Preparing supports" => "Working out where and how the part is held.",
        "Building the solver" => "Setting up the equations for every point of the mesh.",
        "Assembling the equations" => "How stiff each element is, put together for the whole part.",
        "Solving" => "Finding how the part deforms under the loads.",
        "Working out stresses" => "Stresses and safety from the deformed shape.",
        "Solving the unloaded state" => "The part held, before any load (its own weight, tightened bolts).",
        "Solving at your loads" => {
            "Your loads at 1×. The live test starts from this answer, so the steps after it are quick."
        }
        "Raising the load" => "All loads rising together, live, until the part fails.",
        "Checking for buckling" => "Whether it would bow sideways before it breaks.",
        _ => "",
    };
    let device = if p.device.is_empty() { String::new() } else { format!("  ·  on {}", p.device) };
    let iters = if p.iterations > 0 { format!("  ·  {} iterations", p.iterations) } else { String::new() };
    if !what.is_empty() || !device.is_empty() {
        ui.label(RichText::new(format!("{what}{device}{iters}")).size(11.5).color(TEXT_FAINT));
    }
    ui.add_space(8.0);
    ctx.request_repaint_after(std::time::Duration::from_millis(50));
}

pub(super) fn verdict(ui: &mut egui::Ui, color: Color32, word: &str, headline: &str, why: &str) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(Stroke::new(1.0, color))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(word).family(theme::semibold()).size(12.5).color(color));
            ui.add(
                egui::Label::new(RichText::new(headline).size(19.0).family(theme::semibold()).color(Color32::WHITE))
                    .wrap(),
            );
            ui.add(egui::Label::new(RichText::new(why).size(12.0).color(TEXT)).wrap());
        });
}
