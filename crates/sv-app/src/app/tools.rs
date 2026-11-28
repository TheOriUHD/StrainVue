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
    /// What it is made of, and how.
    Material,
    /// Analysis, supports, loads.
    Setup,
    /// Distances and sizes.
    Measure,
    /// One solve: does it hold with these loads?
    Check,
    /// The loads rise until it breaks, live.
    Break,
}

impl Tool {
    pub const ALL: [Tool; 6] = [Tool::Place, Tool::Material, Tool::Setup, Tool::Measure, Tool::Check, Tool::Break];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Place => "Place",
            Tool::Material => "Material",
            Tool::Setup => "Setup",
            Tool::Measure => "Measure",
            Tool::Check => "Check",
            Tool::Break => "Break",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Tool::Place => "Place: turn the part the way it is used (P)",
            Tool::Material => "Material: what it is made of and how (T)",
            Tool::Setup => "Setup: where it is held and what loads it (S)",
            Tool::Measure => "Measure: distances and hole sizes (M)",
            Tool::Check => "Check: does it hold these loads? (C)",
            Tool::Break => "Breaking test: raise the loads until it breaks, live (B)",
        }
    }

    fn key(self) -> egui::Key {
        match self {
            Tool::Place => egui::Key::P,
            Tool::Material => egui::Key::T,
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
        Tool::Material => {
            // A stack of sheets: the material.
            for (k, dy) in [(0, 5.0), (1, 0.0), (2, -5.0)] {
                let q = [v(-9.0, dy), v(0.0, dy - 4.5), v(9.0, dy), v(0.0, dy + 4.5)];
                let st = if k == 2 { s } else { Stroke::new(1.2, color) };
                p.add(egui::Shape::closed_line(q.to_vec(), st));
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

/// Colour of picks and dimension lines in the Measure tool.
const MEASURE: Color32 = Color32::from_rgb(0xFF, 0xD2, 0x4A);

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
            self.split_draft = None;
        }
        let has_results = self.results.is_some() || self.modal.is_some() || self.thermal.is_some();
        match tool {
            Tool::Place | Tool::Material | Tool::Setup | Tool::Measure => {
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
                        self.can_check();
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
            Tool::Material => self.material_panel(ui),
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
        let held = !self.study.constraints.is_empty();
        let loaded = self.study.loads.iter().any(|l| !matches!(l, Load::Gravity { .. }));
        let mut items = vec![(self.model.is_some(), "Part")];
        match self.study.study.analysis {
            Analysis::Static | Analysis::Buckling => items.extend([(held, "Support"), (loaded, "Load")]),
            Analysis::Modal => {}
            Analysis::Thermal => {
                items.push((!self.study.thermal_bcs.is_empty(), "Temperature or heat source"));
                if self.study.thermal.stress {
                    items.push((held, "Support (for the thermal stress)"));
                }
            }
        }
        for (done, text) in items {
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
        self.next_step(ui, Tool::Material);
        ui.add_space(16.0);
    }

    /// The button at the end of a step's panel that goes on to the next step.
    pub(super) fn next_step(&mut self, ui: &mut egui::Ui, next: Tool) {
        let ctx = ui.ctx().clone();
        let (label, ready) = match next {
            Tool::Material => ("Next: Material", self.model.is_some()),
            Tool::Setup => ("Next: Setup", self.model.is_some()),
            Tool::Check => {
                ("Next: Check", self.can_check() && !self.busy())
            }
            _ => return,
        };
        ui.add_space(14.0);
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, BORDER));
        ui.add_space(10.0);
        let key = match next {
            Tool::Material => "T",
            Tool::Setup => "S",
            _ => "C",
        };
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

    /// Recognise the part's faces, edges and corners (once per mesh).
    pub(super) fn ensure_measure_geo(&mut self) {
        let Some(m) = &self.model else {
            self.measure_geo = None;
            return;
        };
        let key = Arc::as_ptr(&m.mesh) as usize;
        if self.measure_geo.as_ref().is_some_and(|g| g.0 == key) {
            return;
        }
        let names = &m.surface.region_names;
        let merge: Vec<Vec<u32>> = m
            .holes
            .iter()
            .map(|h| h.groups.iter().filter_map(|g| names.iter().position(|n| n == g).map(|i| i as u32)).collect())
            .collect();
        self.measure_geo = Some((key, measure::Geometry::new(&m.surface, &merge)));
        self.measure_picks.clear();
        self.measure_hover = None;
    }

    /// What is under the pointer: a corner, else an edge, else the face (a hole's wall
    /// is its whole hole). Corners and edges snap from a few pixels away.
    pub(super) fn measure_pick_at(&self, rect: Rect, pos: Pos2) -> Option<measure::Pick> {
        let model = self.model.as_ref()?;
        let (_, geo) = self.measure_geo.as_ref()?;
        let ndc = [
            2.0 * ((pos.x - rect.left()) / rect.width()) as f64 - 1.0,
            1.0 - 2.0 * ((pos.y - rect.top()) / rect.height()) as f64,
        ];
        let (o, d) = self.camera.ray(ndc, rect.width() as f64 / rect.height() as f64, self.renderer.radius());
        let hit = model.surface.pick(o, d);
        let t_hit = hit.map(|h| h.1);
        let tol = 0.01 * model.surface.radius();
        // Hidden behind the face under the pointer?
        let visible = |q: [f64; 3]| {
            let t = (q[0] - o[0]) * d[0] + (q[1] - o[1]) * d[1] + (q[2] - o[2]) * d[2];
            t_hit.is_none_or(|th| t <= th + tol)
        };
        let mut best: Option<(f32, measure::Pick)> = None;
        for (i, c) in geo.corners.iter().enumerate() {
            if let Some(s) = self.to_screen(rect, *c) {
                let dd = s.distance(pos);
                if dd < 10.0 && visible(*c) && best.is_none_or(|b| dd < b.0) {
                    best = Some((dd, measure::Pick::Corner(i)));
                }
            }
        }
        if let Some((_, p)) = best {
            return Some(p);
        }
        for (i, e) in geo.edges.iter().enumerate() {
            let sp: Vec<Option<Pos2>> = e.points.iter().map(|p| self.to_screen(rect, *p)).collect();
            for k in 0..sp.len().saturating_sub(1) {
                let (Some(a), Some(b)) = (sp[k], sp[k + 1]) else { continue };
                let ab = b - a;
                let t = if ab.length_sq() > 0.0 { ((pos - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
                let dd = (a + ab * t).distance(pos);
                if dd < 7.0 && best.is_none_or(|b| dd < b.0) {
                    let (p, q) = (e.points[k], e.points[k + 1]);
                    let tt = t as f64;
                    let x = [0, 1, 2].map(|j| p[j] + tt * (q[j] - p[j]));
                    if visible(x) {
                        best = Some((dd, measure::Pick::Edge(i)));
                    }
                }
            }
        }
        if let Some((_, p)) = best {
            return Some(p);
        }
        let (tri, ..) = hit?;
        Some(measure::Pick::Face(geo.face_of[model.surface.triangle_region[tri] as usize]))
    }

    /// Click: pick it (up to two); click a pick again to drop it; a third pick starts over.
    pub(super) fn measure_click(&mut self, p: measure::Pick) {
        if let Some(i) = self.measure_picks.iter().position(|q| *q == p) {
            self.measure_picks.remove(i);
        } else if self.measure_picks.len() >= 2 {
            self.measure_picks = vec![p];
        } else {
            self.measure_picks.push(p);
        }
    }

    /// Where a pick's tag and dimension line attach.
    fn measure_anchor(geo: &measure::Geometry, p: measure::Pick) -> [f64; 3] {
        match p {
            measure::Pick::Corner(i) => geo.corners[i],
            measure::Pick::Edge(i) => {
                let e = &geo.edges[i];
                match e.kind {
                    measure::EdgeKind::Circle { center, sweep, .. } if sweep > 350.0 => center,
                    _ => e.points[e.points.len() / 2],
                }
            }
            measure::Pick::Face(i) => {
                let f = &geo.faces[i];
                match f.kind {
                    measure::FaceKind::Cylinder { center, sweep, .. } if sweep > 300.0 => center,
                    _ => f.centroid,
                }
            }
        }
    }

    fn measure_panel(&mut self, ui: &mut egui::Ui) {
        Self::panel_title(
            ui,
            "Measure",
            "Click faces, edges, corners or holes. One pick shows its size; two show the distance or angle between them.",
        );
        self.ensure_measure_geo();
        let Some(m) = &self.model else { return };
        let (lo, hi) = bbox(&m.mesh);
        let vol = volume(&m.mesh);
        let picks = self.measure_picks.clone();
        if let Some((_, geo)) = &self.measure_geo {
            theme::section(ui, "Picked");
            if picks.is_empty() {
                ui.label(RichText::new("Nothing yet: click the part.").size(12.5).color(TEXT_FAINT));
            }
            for (k, p) in picks.iter().enumerate() {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(3), MEASURE);
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, ["A", "B"][k], FontId::proportional(11.5), Color32::BLACK);
                    ui.label(RichText::new(geo.name(*p)).color(Color32::WHITE));
                });
            }
            let rows = match picks[..] {
                [a] => geo.single(a),
                [a, b] => geo.pair(a, b).0,
                _ => Vec::new(),
            };
            if !rows.is_empty() {
                theme::section(ui, if picks.len() == 2 { "Between them" } else { "Size" });
                for r in &rows {
                    if r.main {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(r.label).color(TEXT_DIM));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let v = ui.add(
                                    egui::Label::new(
                                        RichText::new(&r.value).size(20.0).family(theme::semibold()).color(Color32::WHITE),
                                    )
                                    .sense(Sense::click()),
                                );
                                if v.on_hover_text("Click to copy").clicked() {
                                    ui.ctx().copy_text(r.value.trim_end_matches(" mm").to_string());
                                }
                            });
                        });
                    } else {
                        theme::row(ui, r.label, |ui| ui.label(theme::value_text(r.value.clone())));
                    }
                }
            }
            if !picks.is_empty() {
                ui.add_space(6.0);
                if ui.button("Clear").clicked() {
                    self.measure_picks.clear();
                }
            }
        }
        theme::section(ui, "Part");
        for (k, a) in ["Width (X)", "Depth (Y)", "Height (Z)"].iter().enumerate() {
            theme::row(ui, a, |ui| ui.label(theme::value_text(format!("{} mm", fmt_mm(hi[k] - lo[k])))));
        }
        theme::row(ui, "Volume", |ui| ui.label(theme::value_text(format!("{:.2} cm³", vol / 1000.0))));
        if let Some(mass) = sv_core::resolve_material(&self.study.material).ok().and_then(|mat| mat.density) {
            theme::row(ui, "Mass", |ui| ui.label(theme::value_text(format!("{:.1} g", mass * vol * 1e6))));
        }
    }

    /// The name of what is under the pointer, beside it.
    pub(super) fn measure_hover_tag(&self, ui: &egui::Ui, rect: Rect) {
        let (Some(p), Some((_, geo)), Some(pos)) = (self.measure_hover, &self.measure_geo, ui.input(|i| i.pointer.hover_pos()))
        else {
            return;
        };
        let painter = ui.painter().with_clip_rect(rect);
        let g = painter.layout_no_wrap(geo.name(p), FontId::proportional(12.0), Color32::WHITE);
        let tag = Rect::from_min_size(pos + Vec2::new(16.0, 14.0), g.size() + Vec2::new(12.0, 6.0));
        painter.rect_filled(tag, CornerRadius::same(3), Color32::from_rgba_unmultiplied(0x16, 0x17, 0x1A, 235));
        painter.galley(tag.min + Vec2::new(6.0, 3.0), g, Color32::WHITE);
    }

    /// Picked and hovered edges and corners, A/B tags, and the dimension line.
    pub(super) fn measure_overlay(&self, ui: &egui::Ui, rect: Rect) {
        let Some((_, geo)) = &self.measure_geo else { return };
        let painter = ui.painter().with_clip_rect(rect);
        let draw = |p: measure::Pick, color: Color32, width: f32| match p {
            measure::Pick::Edge(i) => {
                let pts: Vec<Pos2> = geo.edges[i].points.iter().filter_map(|q| self.to_screen(rect, *q)).collect();
                painter.add(egui::Shape::line(pts.clone(), Stroke::new(width + 2.0, Color32::from_black_alpha(140))));
                painter.add(egui::Shape::line(pts, Stroke::new(width, color)));
            }
            measure::Pick::Corner(i) => {
                if let Some(s) = self.to_screen(rect, geo.corners[i]) {
                    painter.circle_filled(s, width + 2.5, color);
                    painter.circle_stroke(s, width + 2.5, Stroke::new(1.5, Color32::BLACK));
                }
            }
            measure::Pick::Face(_) => {}
        };
        if let Some(h) = self.measure_hover
            && !self.measure_picks.contains(&h)
        {
            draw(h, Color32::WHITE, 2.0);
        }
        for p in &self.measure_picks {
            draw(*p, MEASURE, 3.0);
        }
        // The dimension line, with the headline number on it.
        let main = match self.measure_picks[..] {
            [a, b] => {
                let (rows, line) = geo.pair(a, b);
                line.map(|l| (l, rows.into_iter().find(|r| r.main).map(|r| r.value).unwrap_or_default()))
            }
            _ => None,
        };
        if let Some(((p, q), text)) = main
            && let (Some(a), Some(b)) = (self.to_screen(rect, p), self.to_screen(rect, q))
        {
            painter.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(150)));
            painter.line_segment([a, b], Stroke::new(1.5, MEASURE));
            let n = (b - a).normalized().rot90() * 6.0;
            for e in [a, b] {
                painter.line_segment([e - n, e + n], Stroke::new(1.5, MEASURE));
            }
            let g = painter.layout_no_wrap(text, FontId::proportional(13.5), Color32::BLACK);
            let tag = Rect::from_center_size(a + (b - a) * 0.5, g.size() + Vec2::new(14.0, 8.0));
            painter.rect_filled(tag, CornerRadius::same(4), MEASURE);
            painter.galley(tag.min + Vec2::new(7.0, 4.0), g, Color32::BLACK);
        }
        // A and B beside each pick.
        for (k, p) in self.measure_picks.iter().enumerate() {
            if let Some(s) = self.to_screen(rect, Self::measure_anchor(geo, *p)) {
                let r = Rect::from_center_size(s + Vec2::new(14.0, -14.0), Vec2::splat(18.0));
                painter.rect_filled(r, CornerRadius::same(3), MEASURE);
                painter.text(r.center(), Align2::CENTER_CENTER, ["A", "B"][k], FontId::proportional(11.5), Color32::BLACK);
            }
        }
        // One pick: its size on it (a hole's diameter, an edge's length).
        if let [p] = self.measure_picks[..]
            && let Some(row) = geo.single(p).into_iter().find(|r| r.main)
            && !matches!(p, measure::Pick::Corner(_))
            && let Some(s) = self.to_screen(rect, Self::measure_anchor(geo, p))
        {
            let g = painter.layout_no_wrap(row.value, FontId::proportional(13.0), Color32::BLACK);
            let tag = Rect::from_min_size(s + Vec2::new(26.0, -23.0), g.size() + Vec2::new(12.0, 6.0));
            painter.rect_filled(tag, CornerRadius::same(4), MEASURE);
            painter.galley(tag.min + Vec2::new(6.0, 3.0), g, Color32::BLACK);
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
            match &self.job_monitor {
                Some((m, t0)) => {
                    let (m, t0) = (m.clone(), *t0);
                    super::breaking::progress_view(ui, &m, t0);
                    if ui.button("Stop").clicked() {
                        self.stop_solve();
                    }
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Meshing…").color(TEXT));
                    });
                }
            }
            return;
        }
        if self.stale && has {
            ui.label(RichText::new("Out of date").color(WARN));
            ui.add_space(4.0);
        }
        self.missing(ui);
        ui.add_space(8.0);
        let ready = self.can_check() && !self.busy();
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
