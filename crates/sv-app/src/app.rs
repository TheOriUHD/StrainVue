//! Application state and logic. Layout and drawing live in `app/ui.rs`.

mod autosave;
mod breaking;
mod dialogs;
mod engine;
mod history;
mod home;
mod material;
mod measure;
mod menu;
#[cfg(target_os = "macos")]
mod native_menu;
mod project;
mod settings_window;
mod setup;
mod study_type;
pub mod splash;
mod tools;
mod ui;
mod widgets;

pub use tools::Tool;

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
use sv_render::surface::Surface;
use sv_render::{ColorMode, Renderer, ViewParams};

const FEATURE_ANGLE: f64 = sv_core::FEATURE_ANGLE_DEG;

struct Model {
    /// The mesh before the placement (what gets re-placed when the part is aligned).
    raw: Arc<Mesh>,
    mesh: Arc<Mesh>,
    surface: Surface,
    /// Round holes found in the part (for bolt pickers).
    holes: Vec<sv_core::bolts::FoundHole>,
}

/// Run a background job; a panic inside it becomes an error the app can show, instead
/// of a thread that dies silently and a job that never ends.
pub(crate) fn guarded<T>(f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(p) => {
            let what = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown error".into());
            Err(anyhow::anyhow!("internal error: {what}"))
        }
    }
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
    /// The project file, once saved (a `.strainvue`); `None` for a new project or an
    /// example study.
    project_path: Option<PathBuf>,
    project_name: String,
    /// A project is open (otherwise the home screen shows).
    in_project: bool,
    base_dir: PathBuf,
    dirty: bool,
    /// Results were computed for an older setup.
    stale: bool,
    tool: Tool,
    /// Place tool: the next click lays that face flat on the floor.
    lay_flat: bool,
    /// Measure tool: picked points and the last face clicked.
    /// Measure tool: what is picked (up to two), what is under the pointer, and the
    /// part's recognised faces/edges/corners (keyed to the mesh they came from).
    measure_picks: Vec<measure::Pick>,
    measure_hover: Option<measure::Pick>,
    measure_geo: Option<(usize, measure::Geometry)>,
    /// Put the next loaded part on the floor, centred (fresh imports).
    autoplace: bool,
    /// A question waiting for an answer (unsaved changes).
    pending: Option<project::Pending>,
    /// An open file dialog, answered on a later frame.
    dialog: Option<dialogs::DialogJob>,
    title: String,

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
    /// Progress and Stop of the running solve, and when it started.
    job_monitor: Option<(Arc<sv_fem::monitor::Monitor>, std::time::Instant)>,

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
    cap_key: Option<(ClipAxis, u32, bool, Field, bool, u64)>,
    /// Per node: depth into the printed infill (mm, ≤ 0 in the walls), for the section
    /// view; keyed by the mesh and print settings it was made for.
    infill_core: Option<(u64, InfillShell)>,
    probe: Option<String>,
    /// Face under the pointer (click target feedback).
    hover: Option<String>,
    /// Words on the model: (text, colour, anchor point).
    /// (text, colour, the points it labels: one per separate area).
    labels: Vec<(String, egui::Color32, Vec<[f64; 3]>)>,
    /// Faces clicked but not yet used (a hole counts as all its faces).
    face_sel: Vec<String>,
    face_sel_pos: Option<Pos2>,
    /// Splitting a face: its centre and size being chosen.
    split_draft: Option<setup::SplitDraft>,
    status: String,
    error: Option<String>,
    /// Grid environment (ground grid, gradient backdrop) vs free space.
    show_grid: bool,
    /// Bolt display mode.
    hardware: sv_render::HardwareMode,
    /// Help → Keyboard shortcuts is open.
    show_shortcuts: bool,
    /// A new project asks what kind of study it is (`ask_type_on_new`: the desktop app).
    choose_type: bool,
    ask_type_on_new: bool,
    /// The user's settings (defaults in tests) and the Settings window.
    settings: crate::settings::Settings,
    settings_ui: settings_window::SettingsUi,
    /// Home screen state: which view, the example and recent-file previews.
    home: home::Home,
    /// The macOS menu bar, when the app runs as the desktop app.
    #[cfg(target_os = "macos")]
    native_menu: Option<native_menu::NativeMenu>,
    /// Help → About is open.
    show_about: bool,
    /// Orthographic projection (View menu).
    ortho: bool,
    history: history::History,
    autosave: autosave::Autosave,
    /// The window may close (the unsaved-changes question was answered).
    allow_close: bool,
    display: Display,
    ramp: breaking::RampState,
    /// Background solver that keeps the breaking test's system ready.
    engine: engine::Engine,
    /// Bumped whenever the placed mesh changes (keys the engine and the cache).
    mesh_gen: u64,
    /// Finished breaking tests, oldest first.
    ramp_cache: Vec<((u64, u64, u64), breaking::CachedRamp)>,
    /// Setup last seen and since when (warm-up starts once it has settled).
    warm_seen: Option<((u64, u64, u64), std::time::Instant)>,
    recent: Vec<PathBuf>,
    /// Mesh to carry face picks over from once the re-mesh in progress arrives.
    remap_from: Option<Arc<Mesh>>,
    /// Start-up splash, while it shows.
    splash: Option<splash::Splash>,
    /// The window's start-up shape: the splash, then growing into the main window.
    window: WindowPhase,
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

/// One connected area of a selection (faces that touch each other).
pub(super) struct Patch {
    pub groups: Vec<String>,
    pub centroid: [f64; 3],
    pub area: f64,
}

/// The separate areas a selection covers: its face groups joined where they share a node.
/// A load on two hooks is one load on two patches.
fn patches_of(model: &Model, sel: &Selector) -> Vec<Patch> {
    let Selector::Groups(groups) = sel else { return Vec::new() };
    let mut items: Vec<(String, std::collections::HashSet<u32>, [f64; 3], f64)> = Vec::new();
    for g in groups {
        let one = Selector::Groups(vec![g.clone()]);
        let Ok(faces) = select_faces(&model.mesh, &model.surface.faces, &one) else { continue };
        let nodes: std::collections::HashSet<u32> = faces.iter().flat_map(|f| f.nodes[..3].to_vec()).collect();
        let (mut c, mut a) = ([0.0; 3], 0.0);
        for f in &faces {
            let (t, _) = model.mesh.face_triangle(f);
            let u = [0, 1, 2].map(|k| t[1][k] - t[0][k]);
            let v = [0, 1, 2].map(|k| t[2][k] - t[0][k]);
            let x = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let ar = 0.5 * (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
            for k in 0..3 {
                c[k] += ar * (t[0][k] + t[1][k] + t[2][k]) / 3.0;
            }
            a += ar;
        }
        items.push((g.clone(), nodes, c, a));
    }
    // Union-find over groups that share a node.
    let n = items.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(p: &mut [usize], i: usize) -> usize {
        let mut r = i;
        while p[r] != r {
            r = p[r];
        }
        p[i] = r;
        r
    }
    for i in 0..n {
        for j in i + 1..n {
            if !items[i].1.is_disjoint(&items[j].1) {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut out: Vec<(usize, Patch)> = Vec::new();
    for i in 0..n {
        let r = root(&mut parent, i);
        let (g, _, c, a) = &items[i];
        match out.iter_mut().find(|(k, _)| *k == r) {
            Some((_, p)) => {
                p.groups.push(g.clone());
                for k in 0..3 {
                    p.centroid[k] += c[k];
                }
                p.area += a;
            }
            None => out.push((r, Patch { groups: vec![g.clone()], centroid: *c, area: *a })),
        }
    }
    out.into_iter()
        .map(|(_, mut p)| {
            p.centroid = p.centroid.map(|v| v / p.area.max(1e-300));
            p
        })
        .filter(|p| p.area > 0.0)
        .collect()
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
            study: project::empty_study(),
            project_path: None,
            project_name: "Untitled".into(),
            in_project: false,
            base_dir: std::env::current_dir().unwrap_or_default(),
            dirty: false,
            stale: false,
            tool: Tool::Setup,
            lay_flat: false,
            measure_picks: Vec::new(),
            measure_hover: None,
            measure_geo: None,
            autoplace: false,
            pending: None,
            dialog: None,
            title: String::new(),
            model: None,
            results: None,
            modal: None,
            mode_index: 0,
            thermal: None,
            buckling: None,
            buckling_view: None,
            job: None,
            job_monitor: None,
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
            infill_core: None,
            probe: None,
            hover: None,
            labels: Vec::new(),
            face_sel: Vec::new(),
            face_sel_pos: None,
            split_draft: None,
            status: "Ready".into(),
            error: None,
            show_grid: true,
            hardware: sv_render::HardwareMode::Solid,
            show_shortcuts: false,
            choose_type: false,
            ask_type_on_new: false,
            settings: Default::default(),
            settings_ui: Default::default(),
            home: home::Home::default(),
            #[cfg(target_os = "macos")]
            native_menu: None,
            show_about: false,
            ortho: false,
            history: Default::default(),
            autosave: Default::default(),
            allow_close: false,
            display: Display::Setup,
            ramp: Default::default(),
            engine: Default::default(),
            mesh_gen: 0,
            ramp_cache: Vec::new(),
            warm_seen: None,
            recent: load_recent(),
            splash: None,
            window: WindowPhase::Normal,
            remap_from: None,
            scene_key: 0,
            view_rect: None,
        };
        crate::theme::apply(&cc.egui_ctx);
        crate::open_files::set_wake(&cc.egui_ctx);
        match initial {
            Some(p) => app.open_path(&p, &cc.egui_ctx),
            None => {
                // Home screen: start or open a project.
                app.status = "Create or open a project".into();
            }
        }
        app
    }

    /// Show the start-up splash (the desktop app; tests start without it).
    pub fn with_splash(mut self, cc: &eframe::CreationContext<'_>) -> App {
        self.splash = Some(splash::Splash::new(&cc.egui_ctx, &self.render_state));
        self
    }

    /// The desktop app: the window starts as the splash itself (borderless, card-sized,
    /// see `main.rs`) and becomes the main window once start-up is done.
    pub fn with_splash_window(mut self, cc: &eframe::CreationContext<'_>) -> App {
        self = self.with_splash(cc);
        if let Some(s) = &mut self.splash {
            s.windowed = true;
            self.window = WindowPhase::Splash;
        }
        self
    }

    /// Commands live in the system menu bar (macOS), not in a menu row in the window.
    pub(super) fn has_native_menu(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.native_menu.is_some();
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// Keep the splash up until it is clicked (for screenshots).
    pub fn hold_splash(&mut self) {
        if let Some(s) = &mut self.splash {
            s.hold = true;
        }
    }

    /// The splash is still showing.
    pub fn splash_showing(&self) -> bool {
        self.splash.is_some()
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
            let r = guarded(|| sv_core::build_unplaced_mesh(&study, &base));
            let _ = tx.send(JobResult::Model(r, t.elapsed().as_secs_f64()));
            ctx.request_repaint();
        });
        self.job = Some((rx, "Meshing…"));
        self.job_monitor = None;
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
        let monitor = sv_fem::monitor::Monitor::new();
        self.job_monitor = Some((monitor.clone(), std::time::Instant::now()));
        if study.study.analysis == Analysis::Thermal {
            std::thread::spawn(move || {
                sv_fem::monitor::install(Some(monitor));
                let t = std::time::Instant::now();
                let r = guarded(|| sv_core::analyses::run_thermal_with_mesh(&study, mesh).map(Box::new));
                let _ = tx.send(JobResult::Thermal(r, t.elapsed().as_secs_f64()));
                ctx.request_repaint();
            });
            self.job = Some((rx, "Solving heat flow…"));
            self.error = None;
            return;
        }
        if study.study.analysis == Analysis::Buckling {
            std::thread::spawn(move || {
                sv_fem::monitor::install(Some(monitor));
                let t = std::time::Instant::now();
                let r = guarded(|| sv_core::analyses::run_buckling_with_mesh(&study, mesh).map(Box::new));
                let _ = tx.send(JobResult::Buckling(r, t.elapsed().as_secs_f64()));
                ctx.request_repaint();
            });
            self.job = Some((rx, "Solving buckling…"));
            self.error = None;
            return;
        }
        if study.study.analysis == Analysis::Modal {
            std::thread::spawn(move || {
                sv_fem::monitor::install(Some(monitor));
                let t = std::time::Instant::now();
                let r = guarded(|| sv_core::run_modal_with_mesh(&study, mesh).map(Box::new));
                let _ = tx.send(JobResult::Modal(r, t.elapsed().as_secs_f64()));
                ctx.request_repaint();
            });
            self.job = Some((rx, "Computing modes…"));
            self.error = None;
            return;
        }
        std::thread::spawn(move || {
            sv_fem::monitor::install(Some(monitor));
            let t = std::time::Instant::now();
            let r = guarded(|| sv_core::run_static_with_mesh(&study, mesh).map(Box::new));
            let _ = tx.send(JobResult::Solved(r, t.elapsed().as_secs_f64()));
            ctx.request_repaint();
        });
        self.job = Some((rx, "Solving…"));
        self.error = None;
    }

    /// A solve is running (not meshing): it can be stopped.
    fn solving(&self) -> bool {
        self.job.is_some() && self.job_monitor.is_some()
    }

    /// Stop the running solve: the app is free at once; the solver thread notices within
    /// an iteration and its answer is thrown away.
    fn stop_solve(&mut self) {
        if let Some((m, _)) = self.job_monitor.take() {
            m.cancel();
            self.job = None;
            self.status = "Solve stopped".into();
        }
    }

    fn poll_job(&mut self) {
        let Some((rx, _)) = &self.job else { return };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                // The job's thread ended without an answer.
                self.job = None;
                self.job_monitor = None;
                self.error = Some("The job stopped without a result (internal error).".into());
                self.status = "Failed".into();
                return;
            }
        };
        self.job = None;
        self.job_monitor = None;
        match result {
            JobResult::Model(Ok(mesh), dt) => {
                self.status =
                    format!("Mesh: {} nodes, {} TET10 elements ({dt:.2} s)", mesh.nodes.len(), mesh.tets.len());
                self.install_model(mesh, true);
                // Re-meshed with bodies merged (or split again): faces are numbered anew, so
                // carry the picks over by position.
                if let (Some(old), Some(m)) = (self.remap_from.take(), &self.model) {
                    let new = m.mesh.clone();
                    let lost = sv_core::remap_face_picks(&mut self.study, &old, &new);
                    if !lost.is_empty() {
                        self.status = format!(
                            "{}; {} picked face{} no longer exist: pick again",
                            self.status,
                            lost.len(),
                            if lost.len() == 1 { "" } else { "s" }
                        );
                    }
                    self.dirty = true;
                    self.on_study_changed();
                }
                self.history.absorb(&self.study);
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
                self.stale = false;
                self.tool = Tool::Check;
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
                self.stale = false;
                self.tool = Tool::Check;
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
                self.stale = false;
                self.tool = Tool::Check;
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
                self.stale = false;
                self.tool = Tool::Check;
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

    /// Show a freshly meshed (unplaced) part: place it, build the view, find its holes.
    fn install_model(&mut self, raw: Mesh, fit: bool) {
        if std::mem::take(&mut self.autoplace) {
            self.study.placement = project::resting_placement(&raw, self.study.placement);
        }
        // Split faces are applied to a copy: `raw` stays as meshed, so splits can change.
        let mut split = raw.clone();
        sv_core::apply_splits(&mut split, &self.study.mesh.splits);
        let mesh = sv_core::place_mesh(split, &self.study.placement);
        let surface = Surface::new(&mesh, FEATURE_ANGLE);
        self.renderer.set_surface(&surface);
        if fit {
            self.camera = Camera::fit(surface.center(), surface.radius());
        }
        let holes = sv_core::bolts::find_holes(&mesh);
        self.model = Some(Model { raw: Arc::new(raw), mesh: Arc::new(mesh), surface, holes });
        self.mesh_gen += 1;
        self.cap_key = None;
        self.scene_key = 0;
        self.update_highlight();
    }

    /// The placement changed: move the part (no remeshing); results no longer apply.
    pub(super) fn apply_placement(&mut self) {
        let Some(m) = &self.model else { return };
        let raw = (*m.raw).clone();
        self.results = None;
        self.modal = None;
        self.thermal = None;
        self.buckling = None;
        self.buckling_view = None;
        self.field_values = None;
        self.measure_picks.clear();
        self.install_model(raw, false);
        // Keep the view direction, frame the part where it now is.
        if let Some(m) = &self.model {
            let rot = self.camera.rotation;
            self.camera = Camera::fit(m.surface.center(), m.surface.radius());
            self.camera.rotation = rot;
        }
        self.renderer.set_displacement(None);
        self.dirty = true;
        self.on_study_changed();
    }

    /// Once the setup has been unchanged for a moment, get the breaking test ready in the
    /// background (silently; errors surface only if the test is actually run).
    fn warm_tick(&mut self, ctx: &egui::Context) {
        let Some(model) = &self.model else { return };
        let ready = self.in_project
            && !self.study.constraints.is_empty()
            && self.study.loads.iter().any(|l| !matches!(l, Load::Gravity { .. }))
            && !self.ramp.running();
        if !ready {
            return;
        }
        let job = engine::Job { generation: self.mesh_gen, mesh: model.mesh.clone(), study: self.study.clone() };
        let key = job.key();
        let now = std::time::Instant::now();
        match self.warm_seen {
            Some((k, since)) if k == key => {
                let settle = std::time::Duration::from_millis(400);
                if now.duration_since(since) >= settle {
                    self.engine.warm(job);
                } else {
                    ctx.request_repaint_after(settle - now.duration_since(since));
                }
            }
            _ => {
                self.warm_seen = Some((key, now));
                ctx.request_repaint_after(std::time::Duration::from_millis(400));
            }
        }
    }

    /// Under a "separate bodies" error: offer to merge them.
    pub(super) fn merge_offer(&mut self, ui: &mut egui::Ui, err: &str) {
        if !err.contains("separate bodies")
            || self.study.mesh.merge_gap > 0.0
            || !matches!(self.study.geometry, Geometry::File { .. })
        {
            return;
        }
        ui.add_space(8.0);
        if crate::theme::primary_button(ui, "Merge touching bodies", !self.busy()).clicked() {
            self.set_merge(true, ui.ctx());
        }
        ui.add_space(2.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "Fuses the parts where they sit within 0.2 mm of each other and meshes them as one, \
                     like a single printed piece. Supports and loads stay on their faces.",
                )
                .size(12.0)
                .color(crate::theme::TEXT_DIM),
            )
            .wrap(),
        );
    }

    /// Merge (or separate again) the part's bodies: re-mesh, keeping the face picks.
    pub(super) fn set_merge(&mut self, on: bool, ctx: &egui::Context) {
        self.study.mesh.merge_gap = if on { 0.2 } else { 0.0 };
        self.remap_from = self.model.as_ref().map(|m| m.mesh.clone());
        self.error = None;
        self.ramp.reset();
        self.ramp.error = None;
        self.dirty = true;
        self.rebuild_model(ctx);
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
        let infill_key = self.infill_key();
        let key = (
            self.clip_axis,
            (self.clip_frac * 10_000.0) as u32,
            self.clip_flip,
            self.field,
            self.show_results,
            infill_key.unwrap_or(0),
        );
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
        if let Some(k) = infill_key
            && self.infill_core.as_ref().is_none_or(|c| c.0 != k)
        {
            self.infill_core = self.compute_infill_core().map(|v| (k, v));
        }
        let (Some(model), Some((n, d))) = (&self.model, self.clip_plane()) else {
            return;
        };
        let shell = infill_key.and(self.infill_core.as_ref()).map(|c| &c.1);
        let (disp, scalar) = match (&self.results, &self.modal, &self.field_values, self.show_results) {
            (Some(r), _, Some(v), true) => (Some(r.solution.displacement.as_slice()), Some(v.as_slice())),
            (_, Some(r), Some(v), true) => {
                (r.solution.modes.get(self.mode_index).map(|m| m.as_slice()), Some(v.as_slice()))
            }
            _ => (None, None),
        };
        let mut s = sv_render::surface::slice(&model.mesh, n, d, disp, scalar);
        if let Some(shell) = shell {
            // Walls are thinner than the elements: refine the cut and measure the depth into
            // the infill exactly at every point, so the wall line is crisp and true.
            s = refine_slice(s, (0.35 * shell.thinnest()).max(0.12));
            s.core = shell.depth(&s.position).into_iter().map(|v| v as f32).collect();
        }
        self.renderer.set_cap(Some(&s));
        self.cap_key = Some(key);
    }

    /// The print settings the section view's infill depends on (None: not a print with infill).
    pub(super) fn infill_key(&self) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let p = self.study.process.as_ref().filter(|p| p.kind == ProcessKind::Fdm && p.infill_density < 0.999)?;
        self.model.as_ref()?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.mesh_gen.hash(&mut h);
        let shell = sv_core::process::Shell::of(p).ok()?;
        format!("{:?}{:?}", [shell.perimeter, shell.top, shell.bottom], p.build_direction).hash(&mut h);
        Some(h.finish() | 1)
    }

    /// The part's outer faces sorted the way the solver splits walls from infill: side
    /// faces (perimeters), faces looking along the build direction (top skin) and against it
    /// (bottom skin), each with its thickness.
    fn compute_infill_core(&self) -> Option<InfillShell> {
        let p = self.study.process.as_ref()?;
        let m = self.model.as_ref()?;
        let shell = sv_core::process::Shell::of(p).ok()?;
        let d = p.build_direction;
        let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-12);
        let axis = d.map(|v| v / l);
        let mut groups: [Vec<[[f64; 3]; 3]>; 3] = Default::default();
        for f in &m.mesh.boundary_faces() {
            let (t, n) = m.mesh.face_triangle(f);
            let c = n[0] * axis[0] + n[1] * axis[1] + n[2] * axis[2];
            let k = if c > sv_core::process::SKIN_NORMAL_COS {
                1
            } else if c < -sv_core::process::SKIN_NORMAL_COS {
                2
            } else {
                0
            };
            groups[k].push(t);
        }
        Some(InfillShell { groups, thickness: [shell.perimeter, shell.top, shell.bottom] })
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
            self.split_draft,
            self.face_sel,
            self.hover,
            self.display,
            self.picking
        )
        .hash(&mut h);
        if self.tool == Tool::Measure {
            format!("{:?}{:?}", self.measure_picks, self.measure_hover).hash(&mut h);
        }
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
                            // Hover and selection paint over the support/load colours.
                            h[v as usize] = if value == 1.0 || value == 5.0 { value } else { h[v as usize].max(value) };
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
            if let Some(r) = &self.hover {
                let groups = model
                    .holes
                    .iter()
                    .find(|hl| hl.groups.contains(r))
                    .map_or_else(|| vec![r.clone()], |hl| hl.groups.clone());
                tint(&Selector::Groups(groups), 1.0, &mut h);
            }
            if let Some(sel) = self.selected.and_then(|i| self.selector_of(i).cloned()) {
                tint(&sel, 5.0, &mut h);
            }
            if let Some(d) = &self.split_draft {
                // The face lifted; the part that becomes its own face lit.
                tint(&Selector::Groups(vec![d.face.clone()]), 1.0, &mut h);
                if let Some(c) = d.center {
                    let keys: std::collections::HashSet<[u32; 3]> =
                        sv_core::split_part(&model.mesh, &d.face, model.mesh.nodes[c], d.radius).into_iter().collect();
                    for (t, &f) in model.surface.triangles.iter().zip(&model.surface.triangle_face) {
                        if keys.contains(&model.surface.faces[f as usize].key()) {
                            for &v in t {
                                h[v as usize] = 5.0;
                            }
                        }
                    }
                }
            } else if !self.face_sel.is_empty() {
                tint(&Selector::Groups(self.face_sel.clone()), 5.0, &mut h);
            }
            // Measure: picked faces lit, the face under the pointer lifted.
            if self.tool == Tool::Measure
                && let Some((_, g)) = &self.measure_geo
            {
                let lit = |f: usize| {
                    if self.measure_picks.contains(&measure::Pick::Face(f)) {
                        5.0
                    } else if self.measure_hover == Some(measure::Pick::Face(f)) {
                        1.0
                    } else {
                        0.0
                    }
                };
                for (t, tri) in model.surface.triangles.iter().enumerate() {
                    let v = lit(g.face_of[model.surface.triangle_region[t] as usize]);
                    if v > 0.0 {
                        for &k in tri {
                            h[k as usize] = v;
                        }
                    }
                }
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
                let Some(sel) = self.selector_of(item) else { continue };
                let patches = patches_of(model, sel);
                let (mut title, _, color) = self.item_summary(item);
                // One load over separate areas is one load: one label pointing at each.
                if patches.len() > 1 && matches!(item, Item::Load(_)) {
                    title = format!("{title} · shared");
                }
                let anchors: Vec<[f64; 3]> = if patches.is_empty() {
                    face_centroid(model, sel).map(|c| vec![c.0]).unwrap_or_default()
                } else {
                    patches.iter().map(|p| p.centroid).collect()
                };
                if !anchors.is_empty() {
                    labels.push((title, color, anchors));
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
            // One arrow on each separate area, sized by the share it carries.
            let patches = patches_of(model, sel);
            let biggest = patches.iter().map(|p| p.area).fold(0.0, f64::max);
            for patch in patches {
                let len = len * (0.55 + 0.45 * patch.area / biggest.max(1e-12));
                let sel = &Selector::Groups(patch.groups.clone());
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
        }
        out
    }

    /// The separate areas a selection covers (see [`patches_of`]).
    pub(super) fn patches(&self, sel: &Selector) -> Vec<Patch> {
        self.model.as_ref().map(|m| patches_of(m, sel)).unwrap_or_default()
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

    /// The visible face (not part of a hole) with the most mesh faces, and how many it has.
    pub fn largest_plain_face(&self) -> Option<(String, usize)> {
        let m = self.model.as_ref()?;
        m.mesh
            .groups
            .iter()
            .filter(|g| !m.holes.iter().any(|h| h.groups.contains(&g.name)))
            .filter(|g| self.screen_point_of(&g.name).is_some())
            .max_by_key(|g| g.faces.len())
            .map(|g| (g.name.clone(), g.faces.len()))
    }
    /// Mesh faces in a face group of the placed mesh.
    pub fn group_size(&self, name: &str) -> usize {
        self.model.as_ref().and_then(|m| m.mesh.groups.iter().find(|g| g.name == name)).map_or(0, |g| g.faces.len())
    }
    pub fn status(&self) -> &str {
        &self.status
    }
    pub fn selected_faces(&self) -> Vec<String> {
        self.face_sel.clone()
    }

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
    /// Measure tool, for tests: (faces, straight edges, full circular edges, corners).
    pub fn measure_counts(&mut self) -> (usize, usize, usize, usize) {
        self.ensure_measure_geo();
        let Some((_, g)) = &self.measure_geo else { return (0, 0, 0, 0) };
        let lines = g.edges.iter().filter(|e| matches!(e.kind, measure::EdgeKind::Line { .. })).count();
        let circles = g
            .edges
            .iter()
            .filter(|e| matches!(e.kind, measure::EdgeKind::Circle { sweep, .. } if sweep > 350.0))
            .count();
        (g.faces.len(), lines, circles, g.corners.len())
    }
    /// Measure tool: the picks' names, then "label: value" for each result row.
    pub fn measure_summary(&self) -> Vec<String> {
        let Some((_, g)) = &self.measure_geo else { return Vec::new() };
        let mut out: Vec<String> = self.measure_picks.iter().map(|p| g.name(*p)).collect();
        let rows = match self.measure_picks[..] {
            [a] => g.single(a),
            [a, b] => g.pair(a, b).0,
            _ => Vec::new(),
        };
        out.extend(rows.into_iter().map(|r| format!("{}: {}", r.label, r.value)));
        out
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
    /// For recording the README animations: start the breaking test.
    #[doc(hidden)]
    pub fn media_start_breaking_test(&mut self, ctx: &egui::Context) {
        self.start_breaking_test(ctx);
    }
    /// For recording: show the breaking test at load factor `m` (paused there).
    #[doc(hidden)]
    pub fn media_breaking_at(&mut self, m: f64) {
        self.ramp.playing = false;
        self.ramp.show = m.clamp(0.0, self.ramp.last());
    }
    /// For recording: run one check, then show the deformation `mult` times the
    /// automatic scale, animated (one cycle per 1.6 s of frame time).
    #[doc(hidden)]
    pub fn media_check(&mut self, ctx: &egui::Context) {
        self.solve(ctx);
        self.set_tool(Tool::Check, ctx);
    }
    #[doc(hidden)]
    pub fn media_deform(&mut self, mult: f32, animate: bool) {
        self.deform_mult = mult;
        self.animate = animate;
        self.anim_phase = 0.0;
    }
    /// For recording: the view direction (degrees), framing the part.
    #[doc(hidden)]
    pub fn media_view(&mut self, yaw: f64, pitch: f64) {
        self.fit_view(Some((yaw, pitch)));
    }
    /// For recording: switch to a step.
    #[doc(hidden)]
    pub fn media_tool(&mut self, t: Tool, ctx: &egui::Context) {
        self.set_tool(t, ctx);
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
    /// Import a part into the open project (a new one if none is open).
    pub fn import(&mut self, path: &Path, ctx: &egui::Context) {
        if !self.in_project {
            self.new_project();
        }
        self.import_part(path, ctx);
    }
    pub fn in_project(&self) -> bool {
        self.in_project
    }
    pub fn project_name(&self) -> &str {
        &self.project_name
    }
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }
    /// Outward unit normal of a face region, where the part is placed now.
    pub fn face_normal(&self, region: &str) -> Option<[f64; 3]> {
        face_centroid(self.model.as_ref()?, &Selector::Groups(vec![region.to_string()])).map(|c| c.1)
    }
    /// The placed part's bounding box.
    pub fn part_bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        self.model.as_ref().map(|m| m.surface.bbox)
    }
    /// Name an export would get.
    pub fn export_name(&self) -> String {
        self.export_stem()
    }
}

/// Outer faces of a print by kind (sides, top, bottom) and the wall thickness on each.
struct InfillShell {
    groups: [Vec<[[f64; 3]; 3]>; 3],
    thickness: [f64; 3],
}

impl InfillShell {
    fn thinnest(&self) -> f64 {
        self.thickness.iter().copied().filter(|t| *t > 0.0).fold(f64::INFINITY, f64::min).min(5.0)
    }

    /// Depth past the walls (mm) at each point: ≤ 0 inside a wall or skin.
    fn depth(&self, points: &[[f64; 3]]) -> Vec<f64> {
        let mut core = vec![1.0f64; points.len()];
        for (tris, t) in self.groups.iter().zip(self.thickness) {
            if t <= 0.0 || tris.is_empty() {
                continue;
            }
            // Only the sign near the wall matters: search a little past it.
            let dist = sv_mesh::distance_to_triangles(points, tris, 2.0 * t + 1.0);
            for (c, d) in core.iter_mut().zip(dist) {
                if d.is_finite() {
                    *c = c.min(d - t);
                }
            }
        }
        core
    }
}

/// Split every triangle of a section cut until no edge is longer than `h`, interpolating
/// displacement and field values (positions stay on the cut plane).
fn refine_slice(s: sv_render::surface::Slice, h: f64) -> sv_render::surface::Slice {
    let mut out = sv_render::surface::Slice::default();
    let budget = 1_500_000usize;
    for t in &s.triangles {
        let [a, b, c] = t.map(|i| i as usize);
        let len = |i: usize, j: usize| {
            let (p, q) = (s.position[i], s.position[j]);
            ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
        };
        let longest = len(a, b).max(len(b, c)).max(len(c, a));
        let n = ((longest / h).ceil() as usize).clamp(1, 64);
        if out.triangles.len() + n * n > budget {
            break;
        }
        let base = out.position.len() as u32;
        // Barycentric grid: vertex (i, j) at a + i/n (b - a) + j/n (c - a).
        let index = |i: usize, j: usize| base + (j * (2 * n + 3 - j) / 2 + i) as u32;
        for j in 0..=n {
            for i in 0..=(n - j) {
                let (u, v) = (i as f64 / n as f64, j as f64 / n as f64);
                let w = 1.0 - u - v;
                let mix3 = |x: [f64; 3], y: [f64; 3], z: [f64; 3]| [0, 1, 2].map(|k| w * x[k] + u * y[k] + v * z[k]);
                out.position.push(mix3(s.position[a], s.position[b], s.position[c]));
                let (uf, vf, wf) = (u as f32, v as f32, w as f32);
                let (da, db, dc) = (s.displacement[a], s.displacement[b], s.displacement[c]);
                out.displacement.push([0, 1, 2].map(|k| wf * da[k] + uf * db[k] + vf * dc[k]));
                out.scalar.push(wf * s.scalar[a] + uf * s.scalar[b] + vf * s.scalar[c]);
            }
        }
        for j in 0..n {
            for i in 0..(n - j) {
                out.triangles.push([index(i, j), index(i + 1, j), index(i, j + 1)]);
                if i + 1 < n - j {
                    out.triangles.push([index(i + 1, j), index(i + 1, j + 1), index(i, j + 1)]);
                }
            }
        }
    }
    out
}

pub(super) fn recent_file() -> Option<PathBuf> {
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

/// Files in the system's temporary folder (test runs, unpacked downloads) are not worth
/// offering again: they vanish, and a list of them crowds out real projects.
fn is_temporary(p: &Path) -> bool {
    let tmp = std::env::temp_dir();
    let tmp = tmp.canonicalize().unwrap_or(tmp);
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf()).starts_with(&tmp)
}

fn load_recent() -> Vec<PathBuf> {
    recent_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| t.lines().map(PathBuf::from).filter(|p| p.exists() && !is_temporary(p)).take(8).collect())
        .unwrap_or_default()
}

impl App {
    fn remember(&mut self, path: &Path) {
        let p = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if is_temporary(&p) {
            return;
        }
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

/// How far the window is from the splash to the main window.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum WindowPhase {
    /// The window is the splash.
    Splash,
    /// The splash has faded out; the (transparent, so invisible) window is being
    /// resized into the main window. Since when.
    Growing(std::time::Instant),
    Normal,
}

/// Size of the main window, fitted to the screen.
pub const MAIN_SIZE: [f32; 2] = [1480.0, 920.0];
pub const MAIN_MIN_SIZE: [f32; 2] = [900.0, 600.0];
