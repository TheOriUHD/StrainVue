//! Steps: the vertical strip on the far left picks what you are doing (place the part,
//! set it up, measure, check it, break it), and the panel beside it shows that step and
//! nothing else. The right-hand inspector only opens for what is selected.

use super::*;
use crate::theme::{self, BORDER, DANGER, OK, TEXT, TEXT_DIM, TEXT_FAINT, WARN};
use eframe::egui::{Align2, CornerRadius, FontId, Margin, RichText};
use sv_core::study::Placement;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    /// Turn and move the part into the position it is used in.
    Place,
    /// Supports, loads, material.
    Setup,
    /// Distances and sizes.
    Measure,
    /// One solve: does it hold with these loads?
    Check,
    /// The loads rise until it breaks, live.
    Break,
}

impl Tool {
    pub const ALL: [Tool; 5] = [Tool::Place, Tool::Setup, Tool::Measure, Tool::Check, Tool::Break];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Place => "Place",
            Tool::Setup => "Setup",
            Tool::Measure => "Measure",
            Tool::Check => "Check",
            Tool::Break => "Break",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Tool::Place => "Place: turn the part the way it is used (P)",
            Tool::Setup => "Setup: material, where it is held, what loads it (S)",
            Tool::Measure => "Measure: distances and hole sizes (M)",
            Tool::Check => "Check: does it hold these loads? (C)",
            Tool::Break => "Breaking test: raise the loads until it breaks, live (B)",
        }
    }

    fn key(self) -> egui::Key {
        match self {
            Tool::Place => egui::Key::P,
            Tool::Setup => egui::Key::S,
            Tool::Measure => egui::Key::M,
            Tool::Check => egui::Key::C,
            Tool::Break => egui::Key::B,
        }
    }
}

/// Small line icons for the tool strip, drawn in `r`.
fn icon(p: &egui::Painter, r: Rect, tool: Tool, color: Color32) {
    let s = Stroke::new(1.6, color);
    let c = r.center();
    let v = |x: f32, y: f32| c + Vec2::new(x, y);
    match tool {
        Tool::Place => {
            // Four-way move arrows.
            p.line_segment([v(-9.0, 0.0), v(9.0, 0.0)], s);
            p.line_segment([v(0.0, -9.0), v(0.0, 9.0)], s);
            for (a, b, d) in [
                (v(9.0, 0.0), v(6.0, -3.0), v(6.0, 3.0)),
                (v(-9.0, 0.0), v(-6.0, -3.0), v(-6.0, 3.0)),
                (v(0.0, 9.0), v(-3.0, 6.0), v(3.0, 6.0)),
                (v(0.0, -9.0), v(-3.0, -6.0), v(3.0, -6.0)),
            ] {
                p.line_segment([a, b], s);
                p.line_segment([a, d], s);
            }
        }
        Tool::Setup => {
            // A block on a hatched support with a load arrow.
            p.rect_stroke(Rect::from_center_size(v(0.0, 2.0), Vec2::new(14.0, 7.0)), 1.0, s, egui::StrokeKind::Middle);
            p.line_segment([v(-9.0, 7.5), v(9.0, 7.5)], s);
            for x in [-7.0, -2.0, 3.0, 8.0] {
                p.line_segment([v(x, 7.5), v(x - 3.0, 10.5)], Stroke::new(1.0, color));
            }
            p.line_segment([v(0.0, -10.0), v(0.0, -3.0)], s);
            p.line_segment([v(0.0, -3.0), v(-3.0, -6.0)], s);
            p.line_segment([v(0.0, -3.0), v(3.0, -6.0)], s);
        }
        Tool::Measure => {
            // Ruler.
            let a = v(-10.0, 4.0);
            let b = v(10.0, -4.0);
            p.line_segment([a, b], s);
            let d = (b - a).normalized();
            let n = Vec2::new(d.y, -d.x);
            for k in 0..=4 {
                let q = a + d * (k as f32 * (b - a).length() / 4.0);
                let l = if k % 2 == 0 { 5.0 } else { 3.0 };
                p.line_segment([q, q - n * l], Stroke::new(1.2, color));
            }
        }
        Tool::Check => {
            p.circle_stroke(c, 9.5, s);
            p.line_segment([v(-4.5, 0.5), v(-1.0, 4.0)], Stroke::new(2.0, color));
            p.line_segment([v(-1.0, 4.0), v(5.0, -3.5)], Stroke::new(2.0, color));
        }
        Tool::Break => {
            // A crack.
            let pts = [v(-2.0, -11.0), v(3.0, -3.0), v(-3.0, 1.0), v(2.0, 11.0)];
            for w in pts.windows(2) {
                p.line_segment([w[0], w[1]], Stroke::new(2.0, color));
            }
            p.line_segment([v(-3.0, 1.0), v(-8.0, 4.0)], Stroke::new(1.3, color));
            p.line_segment([v(3.0, -3.0), v(8.0, -6.0)], Stroke::new(1.3, color));
        }
    }
}

fn bbox(mesh: &Mesh) -> ([f64; 3], [f64; 3]) {
    mesh.nodes.iter().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(mut lo, mut hi), p| {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
        (lo, hi)
    })
}

/// Solid volume (mm³) from the elements' corner nodes.
fn volume(mesh: &Mesh) -> f64 {
    mesh.tets
        .iter()
        .map(|t| {
            let p = [0, 1, 2, 3].map(|i| mesh.nodes[t[i] as usize]);
            let a = [0, 1, 2].map(|k| p[1][k] - p[0][k]);
            let b = [0, 1, 2].map(|k| p[2][k] - p[0][k]);
            let c = [0, 1, 2].map(|k| p[3][k] - p[0][k]);
            (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                .abs()
                / 6.0
        })
        .sum()
}

fn fmt_mm(v: f64) -> String {
    if v.abs() >= 100.0 { format!("{v:.1}") } else { format!("{v:.2}") }
}

impl App {
    pub fn tool(&self) -> Tool {
        self.tool
    }

    /// Everything a load test needs: a part, a support, a load.
    pub(super) fn ready_to_test(&self) -> bool {
        self.model.is_some()
            && !self.study.constraints.is_empty()
            && self.study.loads.iter().any(|l| !matches!(l, Load::Gravity { .. }))
    }

    pub fn set_tool(&mut self, tool: Tool, ctx: &egui::Context) {
        let was = self.tool;
        self.tool = tool;
        self.lay_flat = false;
        if was != tool {
            self.picking = false;
            self.face_sel.clear();
        }
        let has_results = self.results.is_some() || self.modal.is_some() || self.thermal.is_some();
        match tool {
            Tool::Place | Tool::Setup | Tool::Measure => {
                if self.display != Display::Setup {
                    self.set_display(Display::Setup);
                }
            }
            Tool::Check => {
                if has_results && !self.stale {
                    self.set_display(Display::Results);
                } else {
                    if self.display != Display::Setup {
                        self.set_display(Display::Setup);
                    }
                    let ready =
                        self.ready_to_test() || (self.model.is_some() && self.study.study.analysis == Analysis::Modal);
                    if ready && !self.busy() {
                        self.solve(ctx);
                    }
                }
            }
            Tool::Break => {
                if !self.ramp.steps.is_empty() || self.ramp.running() || self.ramp.error.is_some() {
                    self.set_display(Display::Breaking);
                } else if self.display != Display::Setup {
                    self.set_display(Display::Setup);
                }
            }
        }
    }

    /// Keyboard shortcuts for the tools (when no text field has focus).
    pub(super) fn tool_keys(&mut self, ctx: &egui::Context) {
        if !self.in_project || ctx.egui_wants_keyboard_input() {
            return;
        }
        for t in Tool::ALL {
            if ctx.input(|i| i.key_pressed(t.key()) && i.modifiers.is_none()) {
                self.set_tool(t, ctx);
            }
        }
    }

    /// The tool strip (far left).
    pub(super) fn tool_strip(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(6.0);
        for t in Tool::ALL {
            if t == Tool::Check {
                ui.add_space(4.0);
                let r = ui.available_rect_before_wrap();
                ui.painter().hline(r.x_range().shrink(10.0), r.top(), Stroke::new(1.0, BORDER));
                ui.add_space(6.0);
            }
            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::click());
            let on = self.tool == t;
            let p = ui.painter();
            if on {
                p.rect_filled(r.shrink2(Vec2::new(5.0, 1.0)), CornerRadius::same(4), theme::ACCENT_DIM);
                p.rect_filled(
                    Rect::from_min_size(r.left_top() + Vec2::new(0.0, 8.0), Vec2::new(3.0, r.height() - 16.0)),
                    CornerRadius::same(1),
                    theme::ACCENT,
                );
            } else if resp.hovered() {
                p.rect_filled(r.shrink2(Vec2::new(5.0, 1.0)), CornerRadius::same(4), theme::BG_HOVER);
            }
            let color = if on {
                Color32::WHITE
            } else if t == Tool::Break {
                Color32::from_rgb(0xF0, 0x9A, 0x3A)
            } else if resp.hovered() {
                TEXT
            } else {
                TEXT_DIM
            };
            icon(p, Rect::from_center_size(r.center() - Vec2::new(0.0, 7.0), Vec2::splat(24.0)), t, color);
            p.text(
                r.center() + Vec2::new(0.0, 14.0),
                Align2::CENTER_CENTER,
                t.label(),
                FontId::proportional(11.0),
                color,
            );
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, t.label()));
            if resp.on_hover_text(t.hint()).clicked() {
                self.set_tool(t, &ctx);
            }
        }
    }

    /// The step panel (left, beside the strip): whatever the current step shows.
    pub(super) fn tool_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        match self.tool {
            Tool::Place => self.place_panel(ui),
            Tool::Setup => self.setup_panel(ui),
            Tool::Measure => self.measure_panel(ui),
            Tool::Check => self.check_panel(ui),
            Tool::Break => self.break_panel(ui),
        }
    }

    /// A panel's title, with its explanation behind a "?".
    pub(super) fn panel_title(ui: &mut egui::Ui, title: &str, hint: &str) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).family(theme::semibold()).size(14.0).color(Color32::WHITE));
            if !hint.is_empty() {
                widgets::help(ui, hint);
            }
        });
        ui.add_space(4.0);
    }

    /// What is still missing before a load test can run.
    pub(super) fn missing(&self, ui: &mut egui::Ui) {
        for (done, text) in [
            (self.model.is_some(), "Part"),
            (!self.study.constraints.is_empty(), "Support"),
            (self.study.loads.iter().any(|l| !matches!(l, Load::Gravity { .. })), "Load"),
        ] {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if done { "✓" } else { "○" }).color(if done { OK } else { WARN }));
                ui.label(RichText::new(text).color(if done { TEXT_DIM } else { Color32::WHITE }));
            });
        }
    }

    // ---------- Place ----------

    fn place_panel(&mut self, ui: &mut egui::Ui) {
        Self::panel_title(ui, "Place", "Orient the part as it is used. Gravity and weights act along −Z.");
        self.part_section(ui);
        let Some(m) = &self.model else { return };
        let (lo, hi) = bbox(&m.mesh);
        let pivot = [0, 1, 2].map(|k| 0.5 * (lo[k] + hi[k]));
        let mut turned = None;

        widgets::header_help(ui, "Lay flat", None, Some("Turns the part so the face you pick rests on the floor."));
        let label = if self.lay_flat { "Click the face to put down…" } else { "Pick a face to put down" };
        let resp = if self.lay_flat { theme::primary_button(ui, label, true) } else { ui.button(label) };
        if resp.clicked() {
            self.lay_flat = !self.lay_flat;
        }

        widgets::header(ui, "Turn 90°", None);
        for (axis, name, color) in [
            ([1.0, 0.0, 0.0], "Around X", Color32::from_rgb(0xE5, 0x55, 0x4F)),
            ([0.0, 1.0, 0.0], "Around Y", Color32::from_rgb(0x5C, 0xC0, 0x6A)),
            ([0.0, 0.0, 1.0], "Around Z", Color32::from_rgb(0x4C, 0x8D, 0xEB)),
        ] {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 20.0), Sense::hover());
                ui.painter().rect_filled(Rect::from_center_size(r.center(), Vec2::new(3.0, 14.0)), 0.0, color);
                ui.label(RichText::new(name).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("+90°").on_hover_text(format!("{name}, counter-clockwise")).clicked() {
                        turned = Some(Placement::axis_angle(axis, 90.0));
                    }
                    if ui.button("−90°").on_hover_text(format!("{name}, clockwise")).clicked() {
                        turned = Some(Placement::axis_angle(axis, -90.0));
                    }
                });
            });
        }
        if let Some(q) = turned {
            self.study.placement.turn(q, pivot);
            self.rest_on_floor();
        }

        widgets::header(ui, "Position", None);
        ui.horizontal(|ui| {
            if ui.button("On the floor").on_hover_text("Lowest point at Z = 0, centred").clicked() {
                self.rest_on_floor();
            }
            if ui.button("As imported").on_hover_text("Undo all turns and moves").clicked() {
                self.study.placement = Placement::default();
                self.rest_on_floor();
            }
        });
        let mut exact = None;
        widgets::disclosure(ui, "exact_position", "Exact position", |ui| {
            let mut pl = self.study.placement;
            let mut changed = false;
            theme::row(ui, "Move (mm)", |ui| {
                for k in 0..3 {
                    changed |= widgets::number(ui, &mut pl.offset[k], 0.0, |d| d.speed(0.5).max_decimals(2));
                }
            });
            let mut e = pl.euler_deg();
            let mut turned = false;
            theme::row(ui, "Turn (°)", |ui| {
                for v in &mut e {
                    turned |= widgets::number(ui, v, 0.0, |d| d.speed(1.0).range(-180.0..=180.0).max_decimals(1));
                }
            });
            if turned {
                pl.set_euler_deg(e);
                changed = true;
            }
            if changed {
                exact = Some(pl);
            }
        });
        if let Some(pl) = exact {
            self.study.placement = pl;
            self.apply_placement();
        }
        self.next_step(ui, Tool::Setup);
        ui.add_space(16.0);
    }

    /// The button at the end of a step's panel that goes on to the next step.
    pub(super) fn next_step(&mut self, ui: &mut egui::Ui, next: Tool) {
        let ctx = ui.ctx().clone();
        let (label, ready) = match next {
            Tool::Setup => ("Next: Setup", self.model.is_some()),
            Tool::Check => {
                let modal = self.study.study.analysis == Analysis::Modal;
                ("Next: Check", (self.ready_to_test() || (modal && self.model.is_some())) && !self.busy())
            }
            _ => return,
        };
        ui.add_space(14.0);
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, BORDER));
        ui.add_space(10.0);
        let key = if next == Tool::Setup { "S" } else { "C" };
        if theme::primary_button(ui, &format!("{label}  →"), ready).on_hover_text(key).clicked() {
            self.set_tool(next, &ctx);
        }
    }

    /// Keep the turn, put the part on the floor, centred.
    pub(super) fn rest_on_floor(&mut self) {
        if let Some(m) = &self.model {
            self.study.placement = project::resting_placement(&m.raw, self.study.placement);
            self.apply_placement();
        }
    }

    /// Lay-flat click: the clicked face's outward normal turns to point straight down.
    pub(super) fn lay_flat_click(&mut self, region: &str) {
        let Some(m) = &self.model else { return };
        let Some((_, n)) = face_centroid(m, &Selector::Groups(vec![region.to_string()])) else { return };
        if n == [0.0; 3] {
            return;
        }
        let c = m.surface.center();
        self.study.placement.turn(Placement::between(n, [0.0, 0.0, -1.0]), c);
        self.lay_flat = false;
        self.rest_on_floor();
    }

    // ---------- Measure ----------

    fn measure_panel(&mut self, ui: &mut egui::Ui) {
        Self::panel_title(
            ui,
            "Measure",
            "Click two points for the distance between them. The last face clicked shows its area, or its diameter for a hole.",
        );
        let Some(m) = &self.model else { return };
        let (lo, hi) = bbox(&m.mesh);
        theme::section(ui, "Part");
        for (k, a) in ["Width (X)", "Depth (Y)", "Height (Z)"].iter().enumerate() {
            theme::row(ui, a, |ui| ui.label(theme::value_text(format!("{} mm", fmt_mm(hi[k] - lo[k])))));
        }
        if let Some(mass) = sv_core::resolve_material(&self.study.material).ok().and_then(|mat| mat.density) {
            let vol = volume(&m.mesh);
            theme::row(ui, "Mass", |ui| ui.label(theme::value_text(format!("{:.1} g", mass * vol * 1e6))));
        }
        theme::section(ui, "Points");
        if self.measure.is_empty() {
            ui.label(RichText::new("None").color(TEXT_FAINT));
        }
        for (i, p) in self.measure.iter().enumerate() {
            theme::row(ui, if i == 0 { "A" } else { "B" }, |ui| {
                ui.label(theme::value_text(format!("{}, {}, {}", fmt_mm(p[0]), fmt_mm(p[1]), fmt_mm(p[2]))))
            });
        }
        if let [a, b] = self.measure[..] {
            let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            theme::row(ui, "Distance", |ui| {
                ui.label(RichText::new(format!("{} mm", fmt_mm(l))).family(theme::semibold()).color(Color32::WHITE))
            });
            theme::row(ui, "ΔX ΔY ΔZ", |ui| {
                ui.label(theme::value_text(format!(
                    "{}, {}, {}",
                    fmt_mm(d[0].abs()),
                    fmt_mm(d[1].abs()),
                    fmt_mm(d[2].abs())
                )))
            });
        }
        if let Some(face) = self.measure_face.clone() {
            theme::section(ui, "Face");
            let groups = self
                .model
                .as_ref()
                .and_then(|m| m.holes.iter().find(|h| h.groups.contains(&face)).map(|h| h.groups.clone()))
                .unwrap_or_else(|| vec![face.clone()]);
            let sel = Selector::Groups(groups.clone());
            if self.is_hole(&groups)
                && let Some(h) = self.hole_of(&sel)
            {
                theme::row(ui, "Hole", |ui| {
                    ui.label(theme::value_text(format!("Ø{} mm, {} deep", fmt_mm(2.0 * h.radius), fmt_mm(h.length))))
                });
            }
            if let Some(m) = &self.model
                && let Ok(faces) = select_faces(&m.mesh, &m.surface.faces, &sel)
            {
                let area: f64 = faces
                    .iter()
                    .map(|f| {
                        let p = [0, 1, 2].map(|i| m.mesh.nodes[f.nodes[i] as usize]);
                        let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
                        let v = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
                        let c = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                        0.5 * (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt()
                    })
                    .sum();
                theme::row(ui, "Area", |ui| ui.label(theme::value_text(format!("{} mm²", fmt_mm(area)))));
            }
        }
        if !self.measure.is_empty() && ui.button("Clear").clicked() {
            self.measure.clear();
            self.measure_face = None;
        }
    }

    pub(super) fn measure_click(&mut self, p: [f64; 3], region: String) {
        if self.measure.len() >= 2 {
            self.measure.clear();
        }
        self.measure.push(p);
        self.measure_face = Some(region);
    }

    /// Points and the distance line in the view.
    pub(super) fn measure_overlay(&self, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter().with_clip_rect(rect);
        let pts: Vec<Pos2> = self.measure.iter().filter_map(|p| self.to_screen(rect, *p)).collect();
        if pts.len() == 2 {
            painter.line_segment([pts[0], pts[1]], Stroke::new(3.0, Color32::from_black_alpha(150)));
            painter.line_segment([pts[0], pts[1]], Stroke::new(1.5, Color32::from_rgb(0xFF, 0xD2, 0x4A)));
            let [a, b] = [self.measure[0], self.measure[1]];
            let l = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
            let mid = pts[0] + (pts[1] - pts[0]) * 0.5;
            let galley = painter.layout_no_wrap(format!("{} mm", fmt_mm(l)), FontId::monospace(12.0), Color32::WHITE);
            let tag = Rect::from_center_size(mid + Vec2::new(0.0, -16.0), galley.size() + Vec2::new(12.0, 6.0));
            painter.rect_filled(tag, CornerRadius::same(3), Color32::from_rgba_unmultiplied(0x16, 0x17, 0x1A, 235));
            painter.galley(tag.min + Vec2::new(6.0, 3.0), galley, Color32::WHITE);
        }
        for (i, p) in pts.iter().enumerate() {
            painter.circle_filled(*p, 5.0, Color32::from_rgb(0xFF, 0xD2, 0x4A));
            painter.circle_stroke(*p, 5.0, Stroke::new(1.5, Color32::BLACK));
            painter.text(
                *p + Vec2::new(8.0, -8.0),
                Align2::LEFT_BOTTOM,
                ["A", "B"][i],
                FontId::proportional(12.0),
                Color32::WHITE,
            );
        }
    }

    // ---------- Check ----------

    fn check_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let has = self.results.is_some() || self.modal.is_some() || self.thermal.is_some();
        if has && !self.stale {
            Self::panel_title(ui, "Check", "");
            return self.results_inspector(ui);
        }
        Self::panel_title(
            ui,
            "Check",
            "One solve with the current loads: stresses, deflection and the share of the strength used.",
        );
        if self.busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Solving…").color(TEXT));
            });
            return;
        }
        if self.stale && has {
            ui.label(RichText::new("Out of date").color(WARN));
            ui.add_space(4.0);
        }
        let modal = self.study.study.analysis == Analysis::Modal && self.model.is_some();
        if !modal {
            self.missing(ui);
        }
        ui.add_space(8.0);
        let ready = (self.ready_to_test() || modal) && !self.busy();
        if theme::primary_button(ui, "Run check", ready).clicked() {
            self.solve(&ctx);
        }
    }

    // ---------- Break ----------

    fn break_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let started = !self.ramp.steps.is_empty() || self.ramp.running() || self.ramp.error.is_some();
        if started {
            self.ramp_panel(ui);
            if !self.ramp.running() {
                ui.add_space(8.0);
                if ui.button("Run again").clicked() {
                    self.ramp_run(&ctx);
                }
            }
            return;
        }
        Self::panel_title(
            ui,
            "Breaking test",
            "All loads rise together, one solve per step, until the part fails. Scrub the timeline to replay it.",
        );
        let static_study = self.study.study.analysis == Analysis::Static;
        if !static_study {
            ui.label(RichText::new("Requires a Stress analysis").color(WARN));
        }
        self.missing(ui);
        ui.add_space(10.0);
        if theme::primary_button(ui, "Start breaking test", self.ready_to_test() && static_study && !self.busy())
            .clicked()
        {
            self.ramp_run(&ctx);
        }

        let _ = (DANGER, Margin::ZERO);
    }
}
