//! Application state and logic. Layout and drawing live in `app/ui.rs`.

mod breaking;
mod material;
mod setup;
mod ui;
mod widgets;

use crate::fields::Field;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use eframe::{egui_wgpu, wgpu};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use sv_core::study::{Analysis, Constraint, Geometry, Load, ProcessKind, Selector, Study};
use sv_core::{ModalOutput, RunOutput, select_faces};
use sv_mesh::Mesh;
use sv_render::camera::Camera;
use sv_render::surface::{Surface, slice};
use sv_render::{ColorMode, Renderer, ViewParams};

const FEATURE_ANGLE: f64 = sv_core::FEATURE_ANGLE_DEG;

struct Model {
    mesh: Arc<Mesh>,
    surface: Surface,
    /// Round holes found in the part (for bolt pickers).
    holes: Vec<sv_core::bolts::FoundHole>,
}

enum JobResult {
    Model(anyhow::Result<Mesh>, f64),
    Solved(anyhow::Result<Box<RunOutput>>, f64),
    Modal(anyhow::Result<Box<ModalOutput>>, f64),
    Thermal(anyhow::Result<Box<sv_core::analyses::ThermalOutput>>, f64),
    Buckling(anyhow::Result<Box<sv_core::analyses::BucklingOutput>>, f64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Constraint(usize),
    Load(usize),
    /// Thermal boundary condition.
    Thermal(usize),
}

/// Simple shows the everyday choices; Advanced shows everything.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Simple,
    Advanced,
}

/// What the viewport shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Display {
    Setup,
    Results,
    Breaking,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipAxis {
    X,
    Y,
    Z,
}

pub struct App {
    render_state: egui_wgpu::RenderState,
    renderer: Renderer,
    texture: Option<(egui::TextureId, (u32, u32))>,
    camera: Camera,

    study: Study,
    study_path: Option<PathBuf>,
    base_dir: PathBuf,
    dirty: bool,

    model: Option<Model>,
    results: Option<RunOutput>,
    modal: Option<ModalOutput>,
    mode_index: usize,
    /// Thermal results (temperature field; stresses go to `results`).
    thermal: Option<(sv_core::analyses::ThermalSummary, Vec<f64>)>,
    /// Buckling load factors and mode shapes (static results go to `results`).
    buckling: Option<(Vec<f64>, Vec<Vec<f64>>)>,
    /// Buckling mode being displayed instead of the static field.
    buckling_view: Option<usize>,
    job: Option<(Receiver<JobResult>, &'static str)>,

    selected: Option<Item>,
    picking: bool,
    show_results: bool,
    field: Field,
    field_values: Option<Vec<f64>>,
    deform_mult: f32,
    /// Live load multiplier (linear analysis: results scale exactly).
    load_scale: f64,
    animate: bool,
    anim_phase: f64,
    bands: u32,
    show_edges: bool,
    clip_on: bool,
    clip_axis: ClipAxis,
    clip_frac: f32,
    clip_flip: bool,
    cap_key: Option<(ClipAxis, u32, bool, Field, bool)>,
    probe: Option<String>,
    material_query: String,
    /// Face under the pointer (click target feedback).
    hover: Option<String>,
    /// Words on the model: (text, colour, anchor point).
    labels: Vec<(String, egui::Color32, [f64; 3])>,
    /// Faces clicked but not yet used (a hole counts as all its faces).
    face_sel: Vec<String>,
    face_sel_pos: Option<Pos2>,
    material_open: bool,
    status: String,
    error: Option<String>,
    /// Grid environment (ground grid, gradient backdrop) vs free space.
    show_grid: bool,
    /// Bolt display mode.
    hardware: sv_render::HardwareMode,
    mode: Mode,
    display: Display,
    ramp: breaking::RampState,
    recent: Vec<PathBuf>,
    /// Fingerprint of everything the scene annotations depend on.
    scene_key: u64,
    /// Where the viewport was last drawn.
    view_rect: Option<Rect>,
}

/// Stable key of an item for fingerprints.
fn item_key(i: Item) -> (u8, usize) {
    match i {
        Item::Constraint(k) => (0, k),
        Item::Load(k) => (1, k),
        Item::Thermal(k) => (2, k),
    }
}

/// Area-weighted centre and outward normal (unit) of the faces a selector picks.
fn face_centroid(model: &Model, sel: &Selector) -> Option<([f64; 3], [f64; 3])> {
    let faces = select_faces(&model.mesh, &model.surface.faces, sel).ok()?;
    let (mut c, mut n, mut area) = ([0.0; 3], [0.0; 3], 0.0);
    for f in &faces {
        let p = [0, 1, 2].map(|i| model.mesh.nodes[f.nodes[i] as usize]);
        let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let v = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let a = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let ar = 0.5 * (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        for k in 0..3 {
            c[k] += ar * (p[0][k] + p[1][k] + p[2][k]) / 3.0;
            n[k] += 0.5 * a[k];
        }
        area += ar;
    }
    let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    (area > 0.0).then(|| (c.map(|v| v / area), if nl > 0.0 { n.map(|v| v / nl) } else { [0.0; 3] }))
}

fn demo_study() -> Study {
    Study::from_toml(
        r#"
[study]
name = "demo cantilever"
[geometry]
type = "box"
size = [120.0, 20.0, 10.0]
cells = [36, 6, 3]
[material]
name = "al-6061-t6"
[[constraint]]
name = "wall"
type = "fixed"
where = { plane = { axis = "x", value = 0.0 } }
[[load]]
name = "tip load"
type = "force"
where = { plane = { axis = "x", value = 120.0 } }
vector = [0.0, 0.0, -250.0]
"#,
    )
    .expect("demo study is valid")
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> App {
        let rs = cc.wgpu_render_state.clone().expect("StrainVue needs the wgpu renderer");
        let renderer = Renderer::new(rs.device.clone(), rs.queue.clone());
        let mut app = App {
            render_state: rs,
            renderer,
            texture: None,
            camera: Camera::fit([0.0; 3], 1.0),
            study: demo_study(),
            study_path: None,
            base_dir: std::env::current_dir().unwrap_or_default(),
            dirty: false,
            model: None,
            results: None,
            modal: None,
            mode_index: 0,
            thermal: None,
            buckling: None,
            buckling_view: None,
            job: None,
            selected: None,
            picking: false,
            show_results: false,
            field: Field::StrengthUsed,
            field_values: None,
            deform_mult: 1.0,
            load_scale: 1.0,
            animate: false,
            anim_phase: 0.0,
            bands: 12,
            show_edges: true,
            clip_on: false,
            clip_axis: ClipAxis::X,
            clip_frac: 0.5,
            clip_flip: false,
            cap_key: None,
            probe: None,
            material_query: String::new(),
            hover: None,
            labels: Vec::new(),
            face_sel: Vec::new(),
            face_sel_pos: None,
            material_open: false,
            status: "Ready".into(),
            error: None,
            show_grid: true,
            hardware: sv_render::HardwareMode::Solid,
            mode: Mode::Simple,
            display: Display::Setup,
            ramp: Default::default(),
            recent: load_recent(),
            scene_key: 0,
            view_rect: None,
        };
        crate::theme::apply(&cc.egui_ctx);
        match initial {
            Some(p) => app.open_path(&p, &cc.egui_ctx),
            None => {
                // Start screen: nothing loaded until the user opens a part.
                app.status = "Open a part to begin".into();
            }
        }
        app
    }

    // ---------- jobs ----------

    fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn rebuild_model(&mut self, ctx: &egui::Context) {
        let study = self.study.clone();
        let base = self.base_dir.clone();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let t = std::time::Instant::now();
            let r = sv_core::build_mesh(&study, &base);
            let _ = tx.send(JobResult::Model(r, t.elapsed().as_secs_f64()));
            ctx.request_repaint();
        });
        self.job = Some((rx, "Meshing…"));
        self.results = None;
        self.modal = None;
        self.thermal = None;
        self.buckling = None;
        self.buckling_view = None;
        self.field_values = None;
        self.show_results = false;
    }

    fn solve(&mut self, ctx: &egui::Context) {
        let Some(model) = &self.model else { return };
        let study = self.study.clone();
        let mesh = (*model.mesh).clone();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        if study.study.analysis == Analysis::Thermal {
            std::thread::spawn(move || {
                let t = std::time::Instant::now();
                let r = sv_core::analyses::run_thermal_with_mesh(&study, mesh).map(Box::new);
                let _ = tx.send(JobResult::Thermal(r, t.elapsed().as_secs_f64()));
                ctx.request_repaint();
            });
            self.job = Some((rx, "Solving heat flow…"));
            self.error = None;
            return;
        }
        if study.study.analysis == Analysis::Buckling {
            std::thread::spawn(move || {
                let t = std::time::Instant::now();
                let r = sv_core::analyses::run_buckling_with_mesh(&study, mesh).map(Box::new);
                let _ = tx.send(JobResult::Buckling(r, t.elapsed().as_secs_f64()));
                ctx.request_repaint();
            });
            self.job = Some((rx, "Solving buckling…"));
            self.error = None;
            return;
        }
        if study.study.analysis == Analysis::Modal {
            std::thread::spawn(move || {
                let t = std::time::Instant::now();
                let r = sv_core::run_modal_with_mesh(&study, mesh).map(Box::new);
                let _ = tx.send(JobResult::Modal(r, t.elapsed().as_secs_f64()));
                ctx.request_repaint();
            });
            self.job = Some((rx, "Computing modes…"));
            self.error = None;
            return;
        }
        std::thread::spawn(move || {
            let t = std::time::Instant::now();
            let r = sv_core::run_static_with_mesh(&study, mesh).map(Box::new);
            let _ = tx.send(JobResult::Solved(r, t.elapsed().as_secs_f64()));
            ctx.request_repaint();
        });
        self.job = Some((rx, "Solving…"));
        self.error = None;
    }

    fn poll_job(&mut self) {
        let Some((rx, _)) = &self.job else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.job = None;
        match result {
            JobResult::Model(Ok(mesh), dt) => {
                let surface = Surface::new(&mesh, FEATURE_ANGLE);
                self.renderer.set_surface(&surface);
                self.camera = Camera::fit(surface.center(), surface.radius());
                self.status =
                    format!("Mesh: {} nodes, {} TET10 elements ({dt:.2} s)", mesh.nodes.len(), mesh.tets.len());
                let holes = sv_core::bolts::find_holes(&mesh);
                self.model = Some(Model { mesh: Arc::new(mesh), surface, holes });
                self.cap_key = None;
                self.update_highlight();
            }
            JobResult::Model(Err(e), _) => {
                self.error = Some(format!("{e:#}"));
                self.status = "Meshing failed".into();
            }
            JobResult::Solved(Ok(run), dt) => {
                self.status = format!(
                    "Solved {} DOF in {dt:.2} s ({} iterations, error estimate {:.1}%)",
                    run.summary.mesh.dofs,
                    run.summary.solver.iterations,
                    100.0 * run.summary.results.error_estimate
                );
                self.results = Some(*run);
                self.modal = None;
                self.thermal = None;
                self.buckling = None;
                self.buckling_view = None;
                self.display = Display::Results;
                self.ramp.reset();
                self.show_results = true;
                self.picking = false;
                self.upload_results();
            }
            JobResult::Modal(Ok(run), dt) => {
                self.status = format!(
                    "{} modes in {dt:.2} s (first {:.1} Hz)",
                    run.summary.frequencies_hz.len(),
                    run.summary.frequencies_hz.first().copied().unwrap_or(0.0)
                );
                self.modal = Some(*run);
                self.results = None;
                self.thermal = None;
                self.buckling = None;
                self.display = Display::Results;
                self.ramp.reset();
                self.mode_index = 0;
                self.show_results = true;
                self.animate = true;
                self.picking = false;
                self.upload_mode();
            }
            JobResult::Thermal(Ok(run), dt) => {
                let run = *run;
                self.status = format!(
                    "Heat flow solved in {dt:.2} s ({:.1}–{:.1} °C)",
                    run.summary.min_temperature.value, run.summary.max_temperature.value
                );
                self.thermal = Some((run.summary, run.temperature));
                self.results = run.stress;
                self.modal = None;
                self.buckling = None;
                self.buckling_view = None;
                self.field = Field::Temperature;
                self.display = Display::Results;
                self.ramp.reset();
                self.show_results = true;
                self.picking = false;
                self.upload_results();
            }
            JobResult::Buckling(Ok(run), dt) => {
                let run = *run;
                self.status = format!(
                    "Buckling solved in {dt:.2} s (first factor {})",
                    run.summary.load_factors.first().map_or("none".into(), |f| format!("{f:.3}"))
                );
                self.buckling = Some((run.summary.load_factors.clone(), run.modes));
                self.buckling_view = run.summary.load_factors.first().map(|_| 0);
                self.results = Some(run.static_run);
                self.modal = None;
                self.thermal = None;
                self.display = Display::Results;
                self.ramp.reset();
                self.show_results = true;
                self.picking = false;
                self.upload_results();
            }
            JobResult::Thermal(Err(e), _)
            | JobResult::Buckling(Err(e), _)
            | JobResult::Modal(Err(e), _)
            | JobResult::Solved(Err(e), _) => {
                self.error = Some(format!("{e:#}"));
                self.status = "Solve failed".into();
            }
        }
    }

    // ---------- results & display ----------

    fn upload_results(&mut self) {
        if let (Some(model), Some((factors, modes)), Some(k)) = (&self.model, &self.buckling, self.buckling_view)
            && let Some(mode) = modes.get(k)
        {
            let _ = factors;
            let disp: Vec<[f32; 3]> =
                model.surface.node.iter().map(|&n| [0, 1, 2].map(|c| mode[3 * n as usize + c] as f32)).collect();
            self.renderer.set_displacement(Some(&disp));
            let mag: Vec<f64> = mode.chunks(3).map(|u| (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()).collect();
            self.renderer.set_scalar(&model.surface.gather(&mag).iter().map(|&v| v as f32).collect::<Vec<_>>());
            self.field_values = Some(mag);
            self.cap_key = None;
            return;
        }
        if let (Some(model), Some((_, temp))) = (&self.model, &self.thermal)
            && (self.field == Field::Temperature || self.results.is_none())
            && temp.len() == model.mesh.nodes.len()
        {
            self.field = Field::Temperature;
            self.renderer.set_displacement(None);
            self.renderer.set_scalar(&model.surface.gather(temp).iter().map(|&v| v as f32).collect::<Vec<_>>());
            self.field_values = Some(temp.clone());
            self.cap_key = None;
            return;
        }
        let (Some(model), Some(run)) = (&self.model, &self.results) else {
            return;
        };
        let sol = &run.solution;
        let disp: Vec<[f32; 3]> = model
            .surface
            .node
            .iter()
            .map(|&n| [0, 1, 2].map(|c| sol.displacement[3 * n as usize + c] as f32))
            .collect();
        self.renderer.set_displacement(Some(&disp));
        if self.field.values(run).is_none() {
            self.field = Field::VonMises;
        }
        let mut values = self.field.values(run).unwrap_or_default();
        // Linear analysis: stresses and displacements scale with the loads, safety factors inversely.
        let k = self.load_scale;
        if k != 1.0 {
            let inverse = matches!(self.field, Field::SafetyFactor | Field::Interlayer);
            values.iter_mut().for_each(|v| *v = if inverse { (*v / k).min(10.0) } else { *v * k });
        }
        let gathered: Vec<f32> = model.surface.gather(&values).iter().map(|&v| v as f32).collect();
        self.renderer.set_scalar(&gathered);
        self.field_values = Some(values);
        self.cap_key = None;
    }

    fn upload_mode(&mut self) {
        let (Some(model), Some(run)) = (&self.model, &self.modal) else {
            return;
        };
        let Some(mode) = run.solution.modes.get(self.mode_index) else {
            return;
        };
        let disp: Vec<[f32; 3]> =
            model.surface.node.iter().map(|&n| [0, 1, 2].map(|c| mode[3 * n as usize + c] as f32)).collect();
        self.renderer.set_displacement(Some(&disp));
        let mag: Vec<f64> = mode.chunks(3).map(|u| (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()).collect();
        self.renderer.set_scalar(&model.surface.gather(&mag).iter().map(|&v| v as f32).collect::<Vec<_>>());
        self.field_values = Some(mag);
        self.cap_key = None;
    }

    /// Showing "strength used" of a static result (not modes, temperatures or buckling).
    pub(super) fn strength_view(&self) -> bool {
        self.field == Field::StrengthUsed
            && self.display == Display::Results
            && self.modal.is_none()
            && self.buckling_view.is_none()
            && self.results.is_some()
    }

    fn field_range(&self) -> (f64, f64) {
        let Some(v) = &self.field_values else {
            return (0.0, 1.0);
        };
        // Strength used: fixed 0–100 % so red always means "at the limit".
        if self.strength_view() {
            return (0.0, 100.0);
        }
        let (lo, hi) = v.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| (a.min(x), b.max(x)));
        if hi > lo { (lo, hi) } else { (lo, lo + 1.0) }
    }

    fn auto_deform(&self) -> f32 {
        if let (Some((_, modes)), Some(k), Some(m)) = (&self.buckling, self.buckling_view, &self.model)
            && let Some(d) = modes.get(k)
        {
            return sv_render::auto_deform_scale(d, m.surface.radius(), 0.10);
        }
        if self.field == Field::Temperature && self.thermal.is_some() && self.results.is_none() {
            return 0.0;
        }
        match (&self.results, &self.modal, &self.model) {
            (Some(r), _, Some(m)) => sv_render::auto_deform_scale(&r.solution.displacement, m.surface.radius(), 0.05),
            (_, Some(r), Some(m)) => r
                .solution
                .modes
                .get(self.mode_index)
                .map_or(0.0, |d| sv_render::auto_deform_scale(d, m.surface.radius(), 0.10)),
            _ => 0.0,
        }
    }

    fn clip_plane(&self) -> Option<([f64; 3], f64)> {
        if !self.clip_on {
            return None;
        }
        let m = self.model.as_ref()?;
        let (lo, hi) = m.surface.bbox;
        let a = match self.clip_axis {
            ClipAxis::X => 0,
            ClipAxis::Y => 1,
            ClipAxis::Z => 2,
        };
        let pos = lo[a] + self.clip_frac as f64 * (hi[a] - lo[a]);
        let mut n = [0.0; 3];
        n[a] = if self.clip_flip { -1.0 } else { 1.0 };
        Some((n, if self.clip_flip { -pos } else { pos }))
    }

    fn update_cap(&mut self) {
        let key = (self.clip_axis, (self.clip_frac * 10_000.0) as u32, self.clip_flip, self.field, self.show_results);
        if !self.clip_on {
            if self.cap_key.is_some() {
                self.renderer.set_cap(None);
                self.cap_key = None;
            }
            return;
        }
        if self.cap_key == Some(key) {
            return;
        }
        let (Some(model), Some((n, d))) = (&self.model, self.clip_plane()) else {
            return;
        };
        let (disp, scalar) = match (&self.results, &self.modal, &self.field_values, self.show_results) {
            (Some(r), _, Some(v), true) => (Some(r.solution.displacement.as_slice()), Some(v.as_slice())),
            (_, Some(r), Some(v), true) => {
                (r.solution.modes.get(self.mode_index).map(|m| m.as_slice()), Some(v.as_slice()))
            }
            _ => (None, None),
        };
        let s = slice(&model.mesh, n, d, disp, scalar);
        self.renderer.set_cap(Some(&s));
        self.cap_key = Some(key);
    }

    /// Fingerprint of everything the scene annotations depend on; the scene is rebuilt
    /// whenever it changes, so every edit shows at once.
    pub(super) fn scene_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        serde_json::to_string(&self.study).unwrap_or_default().hash(&mut h);
        format!(
            "{:?}{:?}{:?}{:?}{:?}{}",
            self.selected.map(item_key),
            self.face_sel,
            self.hover,
            self.display,
            self.mode,
            self.picking
        )
        .hash(&mut h);
        self.model.as_ref().map(|m| m.mesh.nodes.len()).hash(&mut h);
        h.finish() | 1
    }

    /// Scene annotations: tint supports (blue), loads (amber), heat (red) and what is
    /// selected or under the pointer (white lift); place screws, load arrows, labels and
    /// (for prints) the build plate.
    pub(super) fn update_highlight(&mut self) {
        let Some(model) = &self.model else { return };
        let mut h = vec![0f32; model.surface.node.len()];
        let setup = self.display == Display::Setup;
        let tint = |sel: &Selector, value: f32, h: &mut Vec<f32>| {
            if let Ok(faces) = select_faces(&model.mesh, &model.surface.faces, sel) {
                let keys: std::collections::HashSet<[u32; 3]> = faces.iter().map(|f| f.key()).collect();
                for (t, &f) in model.surface.triangles.iter().zip(&model.surface.triangle_face) {
                    if keys.contains(&model.surface.faces[f as usize].key()) {
                        for &v in t {
                            h[v as usize] = if value == 1.0 { 1.0 } else { h[v as usize].max(value) };
                        }
                    }
                }
            }
        };
        let mut glyphs: Vec<sv_render::glyph::Glyph> = Vec::new();
        let mut labels = Vec::new();
        if setup {
            for c in &self.study.constraints {
                tint(c.selector(), 2.0, &mut h);
            }
            for l in &self.study.loads {
                if let Some(sel) = l.selector() {
                    tint(sel, 3.0, &mut h);
                }
            }
            if self.study.study.analysis == Analysis::Thermal {
                for i in 0..self.study.thermal_bcs.len() {
                    if let Some(sel) = self.selector_of(Item::Thermal(i)) {
                        tint(sel, 4.0, &mut h);
                    }
                }
            }
            if let Some(sel) = self.selected.and_then(|i| self.selector_of(i).cloned()) {
                tint(&sel, 1.0, &mut h);
            }
            if !self.face_sel.is_empty() {
                tint(&Selector::Groups(self.face_sel.clone()), 1.0, &mut h);
            }
            if let Some(r) = &self.hover {
                let groups = model
                    .holes
                    .iter()
                    .find(|hl| hl.groups.contains(r))
                    .map_or_else(|| vec![r.clone()], |hl| hl.groups.clone());
                tint(&Selector::Groups(groups), 1.0, &mut h);
            }
            glyphs.extend(self.load_arrows(model));
            // Labels: every support and load in words.
            let items: Vec<Item> = (0..self.study.constraints.len())
                .map(Item::Constraint)
                .chain(
                    (0..self.study.loads.len())
                        .filter(|&i| !matches!(self.study.loads[i], Load::Gravity { .. }))
                        .map(Item::Load),
                )
                .collect();
            for item in items {
                if let Some(sel) = self.selector_of(item)
                    && let Some((c, _)) = face_centroid(model, sel)
                {
                    let (title, _, color) = self.item_summary(item);
                    labels.push((title, color, c));
                }
            }
            for b in sv_core::bolt_geometry(&self.study, &model.mesh) {
                glyphs.extend(sv_render::glyph::bolt(
                    b.hole.start,
                    b.hole.axis,
                    b.hole.length,
                    b.hole.radius,
                    b.washer_diameter,
                    b.head_at_end,
                    !b.support,
                ));
            }
            // FDM: the build plate under the part, so the print orientation is obvious.
            if let Some(pr) = self.study.process.as_ref().filter(|p| p.kind == ProcessKind::Fdm) {
                let d = pr.build_direction;
                let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-12);
                let d = d.map(|v| v / l);
                let lowest = model
                    .mesh
                    .nodes
                    .iter()
                    .map(|p| p[0] * d[0] + p[1] * d[1] + p[2] * d[2])
                    .fold(f64::INFINITY, f64::min);
                let c = model.surface.center();
                let cd = c[0] * d[0] + c[1] * d[1] + c[2] * d[2];
                let base = [0, 1, 2].map(|k| c[k] + (lowest - cd) * d[k]);
                let r = 1.15 * model.surface.radius();
                let thick = 0.02 * r;
                let mut plate = sv_render::glyph::Glyph::new([0.16, 0.17, 0.19, 1.0], false);
                plate.prism(
                    [0, 1, 2].map(|k| base[k] - (thick + 0.002 * r) * d[k]),
                    d,
                    thick,
                    r,
                    r,
                    4,
                    std::f64::consts::FRAC_PI_4,
                );
                glyphs.push(plate);
            }
        }
        self.labels = labels;
        self.renderer.set_highlight(&h);
        self.renderer.set_glyphs(&glyphs);
    }

    /// One arrow per load, sized to the part, placed outside it: a push ends on the face,
    /// a pull or a hanging weight starts at the face and points away.
    fn load_arrows(&self, model: &Model) -> Vec<sv_render::glyph::Glyph> {
        let r = model.surface.radius();
        let len = 0.3 * r;
        let amber = [0.98, 0.62, 0.18, 1.0];
        let mut out = Vec::new();
        for l in &self.study.loads {
            let l = l.resolved();
            let (sel, dir, hang) = match &l {
                Load::Force { on, vector, .. } | Load::Traction { on, vector, .. } => (on, *vector, false),
                Load::Bolt { on, vector, .. } => (on, *vector, true),
                Load::Pressure { on, value, .. } => {
                    let Some((_, n)) = face_centroid(model, on) else { continue };
                    (on, if *value >= 0.0 { n.map(|v| -v) } else { n }, false)
                }
                _ => continue,
            };
            let dl = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
            if dl == 0.0 {
                continue;
            }
            let d = dir.map(|v| v / dl);
            let Some((c, n)) = face_centroid(model, sel) else { continue };
            let pulls = !hang && (n[0] * d[0] + n[1] * d[1] + n[2] * d[2]) > 0.2;
            // Through a bolt: the arrow presses on the bolt head, from outside the part.
            let start = if hang {
                let back = select_faces(&model.mesh, &model.surface.faces, sel)
                    .ok()
                    .map(|fs| {
                        fs.iter()
                            .flat_map(|f| f.nodes.iter().map(|&k| model.mesh.nodes[k as usize]))
                            .map(|p| (p[0] - c[0]) * d[0] + (p[1] - c[1]) * d[1] + (p[2] - c[2]) * d[2])
                            .fold(0.0f64, f64::min)
                    })
                    .unwrap_or(0.0);
                // Clear of the bolt head (about 0.9 × hole diameter tall with its washer).
                let head = self.hole_of(sel).map_or(0.05 * r, |h| 1.8 * h.radius);
                [0, 1, 2].map(|k| c[k] + (back - head) * d[k])
            } else if pulls {
                // Start where the faces end along the direction (a hole: its far mouth).
                let ext = select_faces(&model.mesh, &model.surface.faces, sel)
                    .ok()
                    .map(|fs| {
                        fs.iter()
                            .flat_map(|f| f.nodes.iter().map(|&k| model.mesh.nodes[k as usize]))
                            .map(|p| (p[0] - c[0]) * d[0] + (p[1] - c[1]) * d[1] + (p[2] - c[2]) * d[2])
                            .fold(0.0f64, f64::max)
                    })
                    .unwrap_or(0.0);
                let tail = [0, 1, 2].map(|k| c[k] + (ext + 0.02 * r) * d[k]);
                [0, 1, 2].map(|k| tail[k] + len * d[k])
            } else {
                c
            };
            out.push(sv_render::glyph::arrow(start, d, len, amber));
        }
        out
    }

    fn selector_of(&self, item: Item) -> Option<&Selector> {
        match item {
            Item::Constraint(i) => self.study.constraints.get(i).map(|c| c.selector()),
            Item::Load(i) => self.study.loads.get(i).and_then(|l| l.selector()),
            Item::Thermal(i) => self.study.thermal_bcs.get(i).map(|b| match b {
                sv_core::study::ThermalBcSpec::Temperature { on, .. }
                | sv_core::study::ThermalBcSpec::Heat { on, .. }
                | sv_core::study::ThermalBcSpec::Convection { on, .. } => on,
            }),
        }
    }

    fn selector_of_mut(&mut self, item: Item) -> Option<&mut Selector> {
        match item {
            Item::Constraint(i) => self.study.constraints.get_mut(i).map(|c| c.selector_mut()),
            Item::Load(i) => self.study.loads.get_mut(i).and_then(|l| l.selector_mut()),
            Item::Thermal(i) => self.study.thermal_bcs.get_mut(i).map(|b| match b {
                sv_core::study::ThermalBcSpec::Temperature { on, .. }
                | sv_core::study::ThermalBcSpec::Heat { on, .. }
                | sv_core::study::ThermalBcSpec::Convection { on, .. } => on,
            }),
        }
    }

    /// Toggle a region in the selected item's selection (converting it to a group list).
    fn toggle_region(&mut self, region: String) {
        let Some(item) = self.selected else { return };
        let Some(sel) = self.selector_of_mut(item) else {
            return;
        };
        let mut names = match sel {
            Selector::Groups(v) => v.clone(),
            Selector::Group(g) => vec![g.clone()],
            _ => Vec::new(),
        };
        if let Some(i) = names.iter().position(|n| *n == region) {
            names.remove(i);
        } else {
            names.push(region);
        }
        *sel = Selector::Groups(names);
        self.dirty = true;
        self.on_study_changed();
    }

    // ---------- automation (UI tests) ----------

    pub fn study(&self) -> &Study {
        &self.study
    }
    /// No meshing, solving or breaking test running.
    pub fn idle(&self) -> bool {
        self.job.is_none() && !self.ramp.running()
    }
    pub fn has_model(&self) -> bool {
        self.model.is_some()
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn display(&self) -> Display {
        self.display
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    /// Safety factor of the last static solve.
    pub fn safety_factor(&self) -> Option<f64> {
        self.results.as_ref()?.summary.results.min_safety_factor.as_ref().map(|e| e.value)
    }
    pub fn result_warnings(&self) -> Vec<String> {
        self.results.as_ref().map(|r| r.summary.warnings.clone()).unwrap_or_default()
    }
    /// Breaking test: (steps, first damage factor) once finished.
    pub fn breaking_result(&self) -> Option<(usize, Option<f64>)> {
        self.ramp.result.as_ref().map(|r| (self.ramp.steps.len(), r.first_failure_kg))
    }
    /// The part's round holes: (face groups, axis, diameter).
    pub fn holes(&self) -> Vec<(Vec<String>, [f64; 3], f64)> {
        self.model
            .as_ref()
            .map(|m| m.holes.iter().map(|h| (h.groups.clone(), h.hole.axis, 2.0 * h.hole.radius)).collect())
            .unwrap_or_default()
    }
    /// A screen point in the last drawn viewport where `region` is visible (the centre of
    /// its largest triangle that a ray actually hits), or `None`.
    pub fn screen_point_of(&self, region: &str) -> Option<Pos2> {
        let m = self.model.as_ref()?;
        let rect = self.view_rect?;
        let ri = m.surface.region_names.iter().position(|r| r == region)? as u32;
        let mut tris: Vec<usize> =
            (0..m.surface.triangles.len()).filter(|&t| m.surface.triangle_region[t] == ri).collect();
        let area = |t: usize| {
            let p = m.surface.triangles[t].map(|v| m.mesh.nodes[m.surface.node[v as usize] as usize]);
            let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
            let w = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            let c = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
            c[0] * c[0] + c[1] * c[1] + c[2] * c[2]
        };
        tris.sort_by(|a, b| area(*b).total_cmp(&area(*a)));
        for t in tris.into_iter().take(200) {
            let p = m.surface.triangles[t].map(|v| m.mesh.nodes[m.surface.node[v as usize] as usize]);
            let c = [0, 1, 2].map(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
            if let Some(sp) = self.to_screen(rect, c)
                && rect.shrink(4.0).contains(sp)
                && self.pick_region(rect, sp).is_some_and(|(r, _)| r == region)
            {
                return Some(sp);
            }
        }
        None
    }
    /// Face region names of the part.
    pub fn regions(&self) -> Vec<String> {
        self.model.as_ref().map(|m| m.surface.region_names.clone()).unwrap_or_default()
    }
    /// The region whose faces' centre is lowest/highest along an axis (for picking a
    /// specific face in tests): `axis` 0..2, `max` true for the highest.
    pub fn region_extreme(&self, axis: usize, max: bool) -> Option<String> {
        let m = self.model.as_ref()?;
        let mut best: Option<(f64, String)> = None;
        for (ri, name) in m.surface.region_names.iter().enumerate() {
            let pts: Vec<f64> = (0..m.surface.triangles.len())
                .filter(|&t| m.surface.triangle_region[t] == ri as u32)
                .flat_map(|t| m.surface.triangles[t].map(|v| m.mesh.nodes[m.surface.node[v as usize] as usize][axis]))
                .collect();
            if pts.is_empty() {
                continue;
            }
            let c = pts.iter().sum::<f64>() / pts.len() as f64;
            let flat = pts.iter().all(|p| (p - c).abs() < 1e-6);
            if !flat {
                continue;
            }
            let key = if max { c } else { -c };
            if best.as_ref().is_none_or(|b| key > b.0) {
                best = Some((key, name.clone()));
            }
        }
        best.map(|b| b.1)
    }
    /// The flat region facing `dir` whose centre lies lowest (or highest) along `dir`.
    pub fn region_facing(&self, dir: [f64; 3], highest: bool) -> Option<String> {
        let m = self.model.as_ref()?;
        let mut best: Option<(f64, String)> = None;
        for (ri, name) in m.surface.region_names.iter().enumerate() {
            let sel = Selector::Groups(vec![name.clone()]);
            let Some((c, n)) = face_centroid(m, &sel) else { continue };
            if n[0] * dir[0] + n[1] * dir[1] + n[2] * dir[2] < 0.99 {
                continue;
            }
            let key = c[0] * dir[0] + c[1] * dir[1] + c[2] * dir[2];
            let key = if highest { key } else { -key };
            if best.as_ref().is_none_or(|b| key > b.0) {
                best = Some((key, name.clone()));
            }
            let _ = ri;
        }
        best.map(|b| b.1)
    }
    /// Breaking test: the load factor shown, and the last solved one.
    pub fn breaking_shown(&self) -> (f64, f64) {
        (self.ramp.show, self.ramp.last())
    }
    pub fn strength_scale_active(&self) -> bool {
        self.strength_view()
    }
    pub fn open(&mut self, path: &Path, ctx: &egui::Context) {
        self.open_path(path, ctx);
    }

    // ---------- files ----------

    fn open_path(&mut self, path: &Path, ctx: &egui::Context) {
        self.remember(path);
        self.ramp.reset();
        self.display = Display::Setup;
        self.face_sel.clear();
        self.picking = false;
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if name.ends_with(".toml") {
            match std::fs::read_to_string(path).map_err(anyhow::Error::from).and_then(|t| Study::from_toml(&t)) {
                Ok(mut s) => {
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
                            s.loads
                                .push(Load::Gravity { name: Some("own weight".into()), vector: [0.0, 0.0, -9806.65] });
                        }
                    }
                    if s.study.analysis != Analysis::Static || !s.thermal_bcs.is_empty() {
                        self.mode = Mode::Advanced;
                    }
                    self.study = s;
                    self.study_path = Some(path.to_path_buf());
                    self.base_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
                }
                Err(e) => {
                    self.error = Some(format!("Could not open {}: {e:#}", path.display()));
                    return;
                }
            }
        } else {
            // A geometry file: start a new study around it.
            let mut s = demo_study();
            s.study.name = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "study".into());
            s.geometry = Geometry::File { path: path.to_path_buf() };
            s.constraints.clear();
            s.loads.clear();
            self.study = s;
            self.study_path = None;
            self.base_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        }
        self.selected = None;
        self.dirty = false;
        self.rebuild_model(ctx);
    }

    fn save(&mut self, save_as: bool) {
        let path = match (&self.study_path, save_as) {
            (Some(p), false) => Some(p.clone()),
            _ => rfd::FileDialog::new()
                .add_filter("StrainVue study", &["toml"])
                .set_file_name(format!("{}.svs.toml", self.study.study.name))
                .save_file(),
        };
        let Some(path) = path else { return };
        let result = self.study.to_toml().and_then(|t| std::fs::write(&path, t).map_err(Into::into));
        match result {
            Ok(()) => {
                self.status = format!("Saved {}", path.display());
                self.study_path = Some(path);
                self.dirty = false;
            }
            Err(e) => self.error = Some(format!("Save failed: {e:#}")),
        }
    }

    fn export_vtu(&mut self) {
        if let Some(run) = &self.modal {
            let Some(dir) = rfd::FileDialog::new().set_title("Export modes to folder").pick_folder() else {
                return;
            };
            match sv_core::write_modal_outputs(&dir, run) {
                Ok(paths) => {
                    let _ = std::fs::write(
                        dir.join("summary.json"),
                        serde_json::to_string_pretty(&run.summary).unwrap_or_default(),
                    );
                    self.status = format!("Exported {} and summary.json", paths[0].display());
                }
                Err(e) => self.error = Some(format!("Export failed: {e:#}")),
            }
            return;
        }
        let Some(run) = &self.results else { return };
        let Some(dir) = rfd::FileDialog::new().set_title("Export results to folder").pick_folder() else {
            return;
        };
        match sv_core::write_outputs(&dir, run) {
            Ok(paths) => {
                let _ = std::fs::write(
                    dir.join("summary.json"),
                    serde_json::to_string_pretty(&run.summary).unwrap_or_default(),
                );
                self.status = format!("Exported {} and summary.json", paths[0].display());
            }
            Err(e) => self.error = Some(format!("Export failed: {e:#}")),
        }
    }

    fn export_png(&mut self) {
        let Some(path) =
            rfd::FileDialog::new().add_filter("PNG image", &["png"]).set_file_name("strainvue.png").save_file()
        else {
            return;
        };
        match self.renderer.read_rgba().and_then(|(w, h, px)| sv_render::write_png(&path, w, h, &px)) {
            Ok(()) => self.status = format!("Saved {}", path.display()),
            Err(e) => self.error = Some(format!("PNG export failed: {e:#}")),
        }
    }
}

fn recent_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("APPDATA"))?;
    let base = PathBuf::from(home);
    let dir = if cfg!(target_os = "macos") {
        base.join("Library/Application Support/StrainVue")
    } else if cfg!(windows) {
        base.join("StrainVue")
    } else {
        base.join(".config/strainvue")
    };
    Some(dir.join("recent.txt"))
}

fn load_recent() -> Vec<PathBuf> {
    recent_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| t.lines().map(PathBuf::from).filter(|p| p.exists()).take(8).collect())
        .unwrap_or_default()
}

impl App {
    fn remember(&mut self, path: &Path) {
        let p = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.recent.retain(|r| r != &p);
        self.recent.insert(0, p);
        self.recent.truncate(8);
        if let Some(f) = recent_file() {
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            let _ =
                std::fs::write(f, self.recent.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n"));
        }
    }
}
