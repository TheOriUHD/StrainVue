//! Application state and logic. Layout and drawing live in `app/ui.rs`.

mod ui;

use crate::fields::Field;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use eframe::{egui_wgpu, wgpu};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use sv_core::study::{Analysis, Constraint, Geometry, Load, MaterialSpec, ProcessKind, Selector, Study};
use sv_core::{ModalOutput, RunOutput, select_faces};
use sv_mesh::Mesh;
use sv_render::camera::Camera;
use sv_render::surface::{Surface, slice};
use sv_render::{ColorMode, Renderer, ViewParams};

const FEATURE_ANGLE: f64 = sv_core::FEATURE_ANGLE_DEG;

struct Model {
    mesh: Arc<Mesh>,
    surface: Surface,
}

enum JobResult {
    Model(anyhow::Result<Mesh>, f64),
    Solved(anyhow::Result<Box<RunOutput>>, f64),
    Modal(anyhow::Result<Box<ModalOutput>>, f64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Constraint(usize),
    Load(usize),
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
    status: String,
    error: Option<String>,
    /// Grid environment (ground grid, gradient backdrop) vs free space.
    show_grid: bool,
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
            job: None,
            selected: None,
            picking: false,
            show_results: false,
            field: Field::VonMises,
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
            status: "Ready".into(),
            error: None,
            show_grid: true,
        };
        crate::theme::apply(&cc.egui_ctx);
        match initial {
            Some(p) => app.open_path(&p, &cc.egui_ctx),
            None => app.rebuild_model(&cc.egui_ctx),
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
        self.field_values = None;
        self.show_results = false;
    }

    fn solve(&mut self, ctx: &egui::Context) {
        let Some(model) = &self.model else { return };
        let study = self.study.clone();
        let mesh = (*model.mesh).clone();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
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
                self.status = format!("Mesh: {} nodes, {} TET10 elements ({dt:.2} s)", mesh.nodes.len(), mesh.tets.len());
                self.model = Some(Model { mesh: Arc::new(mesh), surface });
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
                self.show_results = true;
                self.picking = false;
                self.upload_results();
            }
            JobResult::Modal(Ok(run), dt) => {
                self.status = format!("{} modes in {dt:.2} s (first {:.1} Hz)", run.summary.frequencies_hz.len(), run.summary.frequencies_hz.first().copied().unwrap_or(0.0));
                self.modal = Some(*run);
                self.results = None;
                self.mode_index = 0;
                self.show_results = true;
                self.animate = true;
                self.picking = false;
                self.upload_mode();
            }
            JobResult::Modal(Err(e), _) | JobResult::Solved(Err(e), _) => {
                self.error = Some(format!("{e:#}"));
                self.status = "Solve failed".into();
            }
        }
    }

    // ---------- results & display ----------

    fn upload_results(&mut self) {
        let (Some(model), Some(run)) = (&self.model, &self.results) else { return };
        let sol = &run.solution;
        let disp: Vec<[f32; 3]> =
            model.surface.node.iter().map(|&n| [0, 1, 2].map(|c| sol.displacement[3 * n as usize + c] as f32)).collect();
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
        let (Some(model), Some(run)) = (&self.model, &self.modal) else { return };
        let Some(mode) = run.solution.modes.get(self.mode_index) else { return };
        let disp: Vec<[f32; 3]> = model.surface.node.iter().map(|&n| [0, 1, 2].map(|c| mode[3 * n as usize + c] as f32)).collect();
        self.renderer.set_displacement(Some(&disp));
        let mag: Vec<f64> = mode.chunks(3).map(|u| (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()).collect();
        self.renderer.set_scalar(&model.surface.gather(&mag).iter().map(|&v| v as f32).collect::<Vec<_>>());
        self.field_values = Some(mag);
        self.cap_key = None;
    }

    fn field_range(&self) -> (f64, f64) {
        let Some(v) = &self.field_values else { return (0.0, 1.0) };
        let (lo, hi) = v.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| (a.min(x), b.max(x)));
        if hi > lo { (lo, hi) } else { (lo, lo + 1.0) }
    }

    fn auto_deform(&self) -> f32 {
        match (&self.results, &self.modal, &self.model) {
            (Some(r), _, Some(m)) => sv_render::auto_deform_scale(&r.solution.displacement, m.surface.radius(), 0.05),
            (_, Some(r), Some(m)) => r.solution.modes.get(self.mode_index).map_or(0.0, |d| sv_render::auto_deform_scale(d, m.surface.radius(), 0.10)),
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
        let (Some(model), Some((n, d))) = (&self.model, self.clip_plane()) else { return };
        let (disp, scalar) = match (&self.results, &self.modal, &self.field_values, self.show_results) {
            (Some(r), _, Some(v), true) => (Some(r.solution.displacement.as_slice()), Some(v.as_slice())),
            (_, Some(r), Some(v), true) => (r.solution.modes.get(self.mode_index).map(|m| m.as_slice()), Some(v.as_slice())),
            _ => (None, None),
        };
        let s = slice(&model.mesh, n, d, disp, scalar);
        self.renderer.set_cap(Some(&s));
        self.cap_key = Some(key);
    }

    /// Highlight faces of the selected constraint/load.
    fn update_highlight(&mut self) {
        let Some(model) = &self.model else { return };
        let mut h = vec![0f32; model.surface.node.len()];
        if let Some(sel) = self.selected.and_then(|i| self.selector_of(i).cloned())
            && let Ok(faces) = select_faces(&model.mesh, &model.surface.faces, &sel) {
                let keys: std::collections::HashSet<[u32; 3]> = faces.iter().map(|f| f.key()).collect();
                for (t, &f) in model.surface.triangles.iter().zip(&model.surface.triangle_face) {
                    if keys.contains(&model.surface.faces[f as usize].key()) {
                        for &v in t {
                            h[v as usize] = 1.0;
                        }
                    }
                }
            }
        self.renderer.set_highlight(&h);
    }

    fn selector_of(&self, item: Item) -> Option<&Selector> {
        match item {
            Item::Constraint(i) => self.study.constraints.get(i).map(|c| match c {
                Constraint::Fixed { on, .. } | Constraint::Displacement { on, .. } | Constraint::Frictionless { on, .. } => on,
            }),
            Item::Load(i) => self.study.loads.get(i).and_then(|l| match l {
                Load::Force { on, .. } | Load::Traction { on, .. } | Load::Pressure { on, .. } => Some(on),
                Load::Gravity { .. } => None,
            }),
        }
    }

    fn selector_of_mut(&mut self, item: Item) -> Option<&mut Selector> {
        match item {
            Item::Constraint(i) => self.study.constraints.get_mut(i).map(|c| match c {
                Constraint::Fixed { on, .. } | Constraint::Displacement { on, .. } | Constraint::Frictionless { on, .. } => on,
            }),
            Item::Load(i) => self.study.loads.get_mut(i).and_then(|l| match l {
                Load::Force { on, .. } | Load::Traction { on, .. } | Load::Pressure { on, .. } => Some(on),
                Load::Gravity { .. } => None,
            }),
        }
    }

    /// Toggle a region in the selected item's selection (converting it to a group list).
    fn toggle_region(&mut self, region: String) {
        let Some(item) = self.selected else { return };
        let Some(sel) = self.selector_of_mut(item) else { return };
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
        self.update_highlight();
    }

    // ---------- files ----------

    fn open_path(&mut self, path: &Path, ctx: &egui::Context) {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if name.ends_with(".toml") {
            match std::fs::read_to_string(path).map_err(anyhow::Error::from).and_then(|t| Study::from_toml(&t)) {
                Ok(s) => {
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
            let Some(dir) = rfd::FileDialog::new().set_title("Export modes to folder").pick_folder() else { return };
            match sv_core::write_modal_outputs(&dir, run) {
                Ok(paths) => {
                    let _ = std::fs::write(dir.join("summary.json"), serde_json::to_string_pretty(&run.summary).unwrap_or_default());
                    self.status = format!("Exported {} and summary.json", paths[0].display());
                }
                Err(e) => self.error = Some(format!("Export failed: {e:#}")),
            }
            return;
        }
        let Some(run) = &self.results else { return };
        let Some(dir) = rfd::FileDialog::new().set_title("Export results to folder").pick_folder() else { return };
        match sv_core::write_outputs(&dir, run) {
            Ok(paths) => {
                let _ = std::fs::write(dir.join("summary.json"), serde_json::to_string_pretty(&run.summary).unwrap_or_default());
                self.status = format!("Exported {} and summary.json", paths[0].display());
            }
            Err(e) => self.error = Some(format!("Export failed: {e:#}")),
        }
    }

    fn export_png(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("PNG image", &["png"]).set_file_name("strainvue.png").save_file() else {
            return;
        };
        match self.renderer.read_rgba().and_then(|(w, h, px)| sv_render::write_png(&path, w, h, &px)) {
            Ok(()) => self.status = format!("Saved {}", path.display()),
            Err(e) => self.error = Some(format!("PNG export failed: {e:#}")),
        }
}
}
