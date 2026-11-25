//! Application state and UI.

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
        };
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

    // ---------- UI ----------

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.heading("StrainVue");
            ui.separator();
            if ui.button("Open…").on_hover_text("Open a study (.svs.toml) or a part (STEP, IGES, BREP, STL, MSH)").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("Studies and parts", &["toml", "step", "stp", "iges", "igs", "brep", "stl", "msh"])
                    .pick_file()
                {
                    self.open_path(&p, &ctx);
                }
            if ui.button("Demo").on_hover_text("Load the demo cantilever").clicked() {
                self.study = demo_study();
                self.study_path = None;
                self.selected = None;
                self.rebuild_model(&ctx);
            }
            if ui.button("Save").clicked() {
                self.save(false);
            }
            if ui.button("Save as…").clicked() {
                self.save(true);
            }
            ui.separator();
            let can_solve = self.model.is_some() && !self.busy();
            if ui.add_enabled(can_solve, egui::Button::new(egui::RichText::new("Solve").strong())).clicked() {
                self.solve(&ctx);
            }
            ui.separator();
            if ui.add_enabled(self.results.is_some() || self.modal.is_some(), egui::Button::new("Export VTU…")).clicked() {
                self.export_vtu();
            }
            if ui.add_enabled(self.model.is_some(), egui::Button::new("Export PNG…")).clicked() {
                self.export_png();
            }
            ui.separator();
            if let Some((_, label)) = &self.job {
                ui.spinner();
                ui.label(*label);
            } else {
                ui.label(&self.status);
            }
        });
    }

    fn study_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.heading(format!("Study: {}{}", self.study.study.name, if self.dirty { " *" } else { "" }));
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.label("Analysis");
            self.dirty |= ui.selectable_value(&mut self.study.study.analysis, Analysis::Static, "Static stress").changed();
            self.dirty |= ui.selectable_value(&mut self.study.study.analysis, Analysis::Modal, "Modal (vibration)").changed();
        });
        if self.study.study.analysis == Analysis::Modal {
            ui.horizontal(|ui| {
                ui.label("Modes");
                self.dirty |= ui.add(egui::DragValue::new(&mut self.study.modal.modes).range(1..=30)).changed();
            });
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new("Geometry & mesh").default_open(true).show(ui, |ui| {
            let desc = match &self.study.geometry {
                Geometry::Box { size, cells } => format!("Box {}×{}×{} mm, {:?} cells", size[0], size[1], size[2], cells),
                Geometry::Tube { inner_radius, outer_radius, length, .. } => format!("Tube r {inner_radius}–{outer_radius} mm, L {length} mm"),
                Geometry::File { path } => path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            };
            ui.label(desc);
            let mut remesh = false;
            if let Geometry::File { .. } = self.study.geometry {
                ui.horizontal(|ui| {
                    ui.label("Max element size");
                    remesh |= ui.add(egui::DragValue::new(&mut self.study.mesh.size).range(0.0..=1e6).speed(0.1).suffix(" mm")).lost_focus();
                });
                ui.label(egui::RichText::new("0 = automatic").weak());
            }
            if let Geometry::Box { cells, .. } = &mut self.study.geometry {
                ui.horizontal(|ui| {
                    ui.label("Cells");
                    for c in cells.iter_mut() {
                        remesh |= ui.add(egui::DragValue::new(c).range(1..=400)).lost_focus();
                    }
                });
            }
            if ui.add_enabled(!self.busy(), egui::Button::new("Remesh")).clicked() || remesh {
                self.dirty = true;
                self.rebuild_model(&ctx);
            }
            if let Some(m) = &self.model {
                ui.label(format!("{} nodes · {} TET10 · {} regions", m.mesh.nodes.len(), m.mesh.tets.len(), m.surface.region_names.len()));
            }
        });

        egui::CollapsingHeader::new("Material").default_open(true).show(ui, |ui| {
            let current = self.study.material.name.clone().unwrap_or_else(|| "custom".into());
            egui::ComboBox::from_id_salt("material").selected_text(&current).width(220.0).show_ui(ui, |ui| {
                for m in sv_core::materials::LIBRARY {
                    if ui.selectable_label(current == m.id, format!("{} ({})", m.name, m.id)).clicked() {
                        self.study.material = MaterialSpec { name: Some(m.id.into()), youngs: None, poisson: None, yield_strength: None, ultimate: None, density: None, youngs_z: None, strength_z: None };
                        // Suggest the material's usual process.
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
                if ui.selectable_label(current == "custom", "Custom…").clicked() {
                    let r = sv_core::resolve_material(&self.study.material).ok();
                    self.study.material = MaterialSpec {
                        name: None,
                        youngs: Some(r.as_ref().map_or(200_000.0, |m| m.youngs)),
                        poisson: Some(r.as_ref().map_or(0.3, |m| m.poisson)),
                        yield_strength: r.as_ref().and_then(|m| m.yield_strength),
                        ultimate: r.as_ref().and_then(|m| m.ultimate),
                        density: r.as_ref().and_then(|m| m.density),
                        youngs_z: r.as_ref().and_then(|m| m.youngs_z),
                        strength_z: r.as_ref().and_then(|m| m.strength_z),
                    };
                    self.dirty = true;
                }
            });
            if self.study.material.name.is_none() {
                let m = &mut self.study.material;
                let edit = |ui: &mut egui::Ui, label: &str, v: &mut Option<f64>, suffix: &str, speed: f64| {
                    ui.horizontal(|ui| {
                        ui.label(label);
                        let mut x = v.unwrap_or(0.0);
                        if ui.add(egui::DragValue::new(&mut x).speed(speed).suffix(suffix)).changed() {
                            *v = Some(x);
                        }
                    });
                };
                edit(ui, "Young's modulus", &mut m.youngs, " MPa", 100.0);
                edit(ui, "Poisson's ratio", &mut m.poisson, "", 0.001);
                edit(ui, "Yield strength", &mut m.yield_strength, " MPa", 1.0);
                edit(ui, "Density", &mut m.density, " t/mm³", 1e-10);
            } else if let Ok(m) = sv_core::resolve_material(&self.study.material) {
                ui.label(format!("E {} MPa · ν {} · yield {} MPa", m.youngs, m.poisson, m.yield_strength.map_or("–".into(), |v| v.to_string())));
            }
        });

        egui::CollapsingHeader::new("Manufacturing").default_open(true).show(ui, |ui| {
            let p = self.study.process.get_or_insert_with(Default::default);
            egui::ComboBox::from_id_salt("process").selected_text(p.kind.label()).width(220.0).show_ui(ui, |ui| {
                for k in ProcessKind::ALL {
                    self.dirty |= ui.selectable_value(&mut p.kind, k, k.label()).changed();
                }
            });
            match p.kind {
                ProcessKind::Fdm => {
                    ui.horizontal(|ui| {
                        ui.label("Build direction");
                        for (label, dir) in [("+X", [1.0, 0.0, 0.0]), ("+Y", [0.0, 1.0, 0.0]), ("+Z", [0.0, 0.0, 1.0])] {
                            self.dirty |= ui.selectable_value(&mut p.build_direction, dir, label).changed();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Infill");
                        let mut pct = p.infill_density * 100.0;
                        if ui.add(egui::Slider::new(&mut pct, 5.0..=100.0).suffix(" %")).changed() {
                            p.infill_density = pct / 100.0;
                            self.dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Walls");
                        self.dirty |= ui.add(egui::DragValue::new(&mut p.wall_thickness).range(0.0..=50.0).speed(0.05).suffix(" mm")).changed();
                    });
                    ui.label(egui::RichText::new("Layers are weaker in the build direction: results include interlayer safety.").weak());
                }
                ProcessKind::Casting => {
                    ui.horizontal(|ui| {
                        ui.label("Casting quality");
                        self.dirty |= ui.add(egui::Slider::new(&mut p.casting_quality, 0.3..=1.0)).changed();
                    });
                }
                _ => {}
            }
        });

        egui::CollapsingHeader::new("Constraints").default_open(true).show(ui, |ui| {
            let mut remove = None;
            for i in 0..self.study.constraints.len() {
                let item = Item::Constraint(i);
                let sel_info = self.selection_info(item);
                let c = &mut self.study.constraints[i];
                let (name, kind) = match c {
                    Constraint::Fixed { name, .. } => (name.clone(), "Fixed"),
                    Constraint::Displacement { name, .. } => (name.clone(), "Displacement"),
                    Constraint::Frictionless { name, .. } => (name.clone(), "Frictionless"),
                };
                let label = format!("{} · {kind} · {sel_info}", name.unwrap_or_else(|| format!("Constraint {}", i + 1)));
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.selected == Some(item), label).clicked() {
                        self.selected = Some(item);
                        self.picking = true;
                        self.show_results = false;
                    }
                    if ui.small_button("x").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                });
                if self.selected == Some(item) {
                    ui.indent(i, |ui| {
                        let c = &mut self.study.constraints[i];
                        let on = match c {
                            Constraint::Fixed { on, .. } | Constraint::Displacement { on, .. } | Constraint::Frictionless { on, .. } => on.clone(),
                        };
                        let nm = match c {
                            Constraint::Fixed { name, .. } | Constraint::Displacement { name, .. } | Constraint::Frictionless { name, .. } => name.clone(),
                        };
                        ui.horizontal(|ui| {
                            if ui.selectable_label(matches!(c, Constraint::Fixed { .. }), "Fixed").clicked() {
                                *c = Constraint::Fixed { name: nm.clone(), on: on.clone() };
                                self.dirty = true;
                            }
                            if ui.selectable_label(matches!(c, Constraint::Frictionless { .. }), "Frictionless").clicked() {
                                *c = Constraint::Frictionless { name: nm.clone(), on: on.clone() };
                                self.dirty = true;
                            }
                            if ui.selectable_label(matches!(c, Constraint::Displacement { .. }), "Displacement").clicked() {
                                *c = Constraint::Displacement { name: nm.clone(), on: on.clone(), ux: Some(0.0), uy: None, uz: None };
                                self.dirty = true;
                            }
                        });
                        if let Constraint::Displacement { ux, uy, uz, .. } = c {
                            for (label, v) in [("ux", ux), ("uy", uy), ("uz", uz)] {
                                ui.horizontal(|ui| {
                                    let mut on = v.is_some();
                                    if ui.checkbox(&mut on, label).changed() {
                                        *v = on.then_some(0.0);
                                        self.dirty = true;
                                    }
                                    if let Some(x) = v {
                                        self.dirty |= ui.add(egui::DragValue::new(x).speed(0.01).suffix(" mm")).changed();
                                    }
                                });
                            }
                        }
                    });
                }
            }
            if let Some(i) = remove {
                self.study.constraints.remove(i);
                self.selected = None;
                self.dirty = true;
                self.update_highlight();
            }
            if ui.button("+ Add constraint").clicked() {
                self.study.constraints.push(Constraint::Fixed { name: None, on: Selector::Groups(vec![]) });
                self.selected = Some(Item::Constraint(self.study.constraints.len() - 1));
                self.picking = true;
                self.show_results = false;
                self.dirty = true;
                self.update_highlight();
            }
        });

        egui::CollapsingHeader::new("Loads").default_open(true).show(ui, |ui| {
            let mut remove = None;
            for i in 0..self.study.loads.len() {
                let item = Item::Load(i);
                let sel_info = self.selection_info(item);
                let l = &self.study.loads[i];
                let (name, kind) = match l {
                    Load::Force { name, .. } => (name.clone(), "Force"),
                    Load::Traction { name, .. } => (name.clone(), "Traction"),
                    Load::Pressure { name, .. } => (name.clone(), "Pressure"),
                    Load::Gravity { name, .. } => (name.clone(), "Gravity"),
                };
                let label = format!("{} · {kind} · {sel_info}", name.unwrap_or_else(|| format!("Load {}", i + 1)));
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.selected == Some(item), label).clicked() {
                        self.selected = Some(item);
                        self.picking = !matches!(self.study.loads[i], Load::Gravity { .. });
                        self.show_results = false;
                    }
                    if ui.small_button("x").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                });
                if self.selected == Some(item) {
                    ui.indent(("load", i), |ui| {
                        let l = &mut self.study.loads[i];
                        let on = match l {
                            Load::Force { on, .. } | Load::Traction { on, .. } | Load::Pressure { on, .. } => on.clone(),
                            Load::Gravity { .. } => Selector::Groups(vec![]),
                        };
                        let nm = match l {
                            Load::Force { name, .. } | Load::Traction { name, .. } | Load::Pressure { name, .. } | Load::Gravity { name, .. } => name.clone(),
                        };
                        ui.horizontal(|ui| {
                            if ui.selectable_label(matches!(l, Load::Force { .. }), "Force").clicked() {
                                *l = Load::Force { name: nm.clone(), on: on.clone(), vector: [0.0, 0.0, -100.0] };
                                self.dirty = true;
                            }
                            if ui.selectable_label(matches!(l, Load::Pressure { .. }), "Pressure").clicked() {
                                *l = Load::Pressure { name: nm.clone(), on: on.clone(), value: 1.0 };
                                self.dirty = true;
                            }
                            if ui.selectable_label(matches!(l, Load::Gravity { .. }), "Gravity").clicked() {
                                *l = Load::Gravity { name: nm.clone(), vector: [0.0, 0.0, -9810.0] };
                                self.dirty = true;
                            }
                        });
                        let unit = match l {
                            Load::Force { .. } => " N",
                            Load::Traction { .. } => " MPa",
                            _ => " mm/s²",
                        };
                        match l {
                            Load::Force { vector, .. } | Load::Traction { vector, .. } | Load::Gravity { vector, .. } => {
                                ui.horizontal(|ui| {
                                    for (k, axis) in ["x", "y", "z"].iter().enumerate() {
                                        ui.label(*axis);
                                        self.dirty |= ui.add(egui::DragValue::new(&mut vector[k]).speed(1.0).suffix(unit)).changed();
                                    }
                                });
                            }
                            Load::Pressure { value, .. } => {
                                ui.horizontal(|ui| {
                                    ui.label("p");
                                    self.dirty |= ui.add(egui::DragValue::new(value).speed(0.1).suffix(" MPa")).changed();
                                });
                            }
                        }
                    });
                }
            }
            if let Some(i) = remove {
                self.study.loads.remove(i);
                self.selected = None;
                self.dirty = true;
                self.update_highlight();
            }
            if ui.button("+ Add load").clicked() {
                self.study.loads.push(Load::Force { name: None, on: Selector::Groups(vec![]), vector: [0.0, 0.0, -100.0] });
                self.selected = Some(Item::Load(self.study.loads.len() - 1));
                self.picking = true;
                self.show_results = false;
                self.dirty = true;
                self.update_highlight();
            }
        });

        if self.picking && self.selected.is_some() {
            ui.add_space(6.0);
            ui.colored_label(Color32::from_rgb(255, 150, 40), "Click faces in the view to add or remove them.");
            if ui.button("Done picking").clicked() {
                self.picking = false;
                self.selected = None;
                self.update_highlight();
            }
        }
        if let Some(e) = &self.error {
            ui.add_space(8.0);
            ui.colored_label(Color32::from_rgb(220, 70, 60), e);
            if ui.small_button("Dismiss").clicked() {
                self.error = None;
            }
        }
    }

    fn selection_info(&self, item: Item) -> String {
        let Some(sel) = self.selector_of(item) else { return "whole part".into() };
        let n = self.model.as_ref().and_then(|m| select_faces(&m.mesh, &m.surface.faces, sel).ok()).map(|f| f.len());
        match (sel, n) {
            (Selector::Groups(g), _) if g.is_empty() => "no faces".into(),
            (Selector::Groups(g), _) => format!("{} face{}", g.len(), if g.len() == 1 { "" } else { "s" }),
            (Selector::Group(g), _) => g.clone(),
            (_, Some(n)) => format!("{n} mesh faces"),
            _ => "?".into(),
        }
    }

    fn modal_panel(&mut self, ui: &mut egui::Ui) {
        let Some(run) = &self.modal else { return };
        let s = &run.summary;
        let mut pick = None;
        ui.horizontal(|ui| {
            if ui.selectable_label(self.show_results, "Show modes").clicked() {
                self.show_results = true;
                self.picking = false;
                self.selected = None;
            }
            if ui.selectable_label(!self.show_results, "Show setup").clicked() {
                self.show_results = false;
            }
        });
        ui.label(format!("Mass {:.4} kg · {} DOF · {:.2} s", s.total_mass_kg, s.mesh.dofs, s.solver.assembly_s + s.solver.preconditioner_s + s.solver.solve_s));
        egui::Grid::new("modes").num_columns(2).striped(true).show(ui, |ui| {
            for (i, f) in s.frequencies_hz.iter().enumerate() {
                if ui.selectable_label(self.mode_index == i, format!("Mode {}", i + 1)).clicked() {
                    pick = Some(i);
                }
                ui.label(format!("{f:.2} Hz"));
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Amplitude");
            ui.add(egui::Slider::new(&mut self.deform_mult, 0.0..=5.0).text("× auto"));
        });
        ui.checkbox(&mut self.animate, "Animate vibration");
        ui.checkbox(&mut self.show_edges, "Feature edges");
        for w in &s.warnings {
            ui.colored_label(Color32::from_rgb(240, 170, 40), format!("Warning: {w}"));
        }
        if let Some(i) = pick {
            self.mode_index = i;
            self.show_results = true;
            self.upload_mode();
        }
    }

    fn results_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Results");
        if self.modal.is_some() {
            self.modal_panel(ui);
            return;
        }
        let Some(run) = &self.results else {
            ui.label("Solve the study to see results.");
            return;
        };
        let s = &run.summary;
        let r = &s.results;
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui.selectable_label(self.show_results, "Show results").clicked() {
                self.show_results = true;
                self.picking = false;
                self.selected = None;
                changed = true;
            }
            if ui.selectable_label(!self.show_results, "Show setup").clicked() {
                self.show_results = false;
                changed = true;
            }
        });
        let available: Vec<Field> = Field::ALL.into_iter().filter(|f| f.values(run).is_some()).collect();
        egui::ComboBox::from_label("Field").selected_text(self.field.label()).show_ui(ui, |ui| {
            for f in available {
                changed |= ui.selectable_value(&mut self.field, f, f.label()).changed();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Bands");
            changed |= ui.add(egui::Slider::new(&mut self.bands, 0..=24).text("(0 = smooth)")).changed();
        });
        ui.horizontal(|ui| {
            ui.label("Deformation");
            ui.add(egui::Slider::new(&mut self.deform_mult, 0.0..=5.0).text("× auto"));
        });
        ui.horizontal(|ui| {
            ui.label("Load scale");
            changed |= ui.add(egui::Slider::new(&mut self.load_scale, 0.05..=10.0).logarithmic(true).text("× loads")).changed();
        });
        if let Some(cap) = r.load_capacity_factor {
            ui.label(format!("First failure at {:.2} × the defined loads", cap));
            if ui.small_button("Scale to failure").clicked() {
                self.load_scale = cap;
                changed = true;
            }
        }
        ui.checkbox(&mut self.animate, "Animate load");
        ui.checkbox(&mut self.show_edges, "Feature edges");
        ui.separator();
        egui::Grid::new("summary").num_columns(2).striped(true).show(ui, |ui| {
            let k = self.load_scale;
            ui.label("Max von Mises");
            ui.label(format!("{:.3} MPa", k * r.max_von_mises.value));
            ui.end_row();
            ui.label("Max displacement");
            ui.label(format!("{:.5} mm", k * r.max_displacement.value));
            ui.end_row();
            if let Some(sf) = r.min_safety_factor.as_ref().map(|e| sv_core::Extremum { value: e.value / k, ..e.clone() }) {
                ui.label("Min safety factor");
                let color = if sf.value < 1.0 {
                    Color32::from_rgb(230, 60, 50)
                } else if sf.value < 2.0 {
                    Color32::from_rgb(240, 170, 40)
                } else {
                    Color32::from_rgb(60, 170, 90)
                };
                ui.colored_label(color, format!("{:.2}", sf.value));
                ui.end_row();
            }
            if let Some(il) = r.min_interlayer_safety.as_ref().map(|e| sv_core::Extremum { value: e.value / k, ..e.clone() }) {
                ui.label("Min interlayer safety");
                let color = if il.value < 1.0 { Color32::from_rgb(230, 60, 50) } else if il.value < 2.0 { Color32::from_rgb(240, 170, 40) } else { Color32::from_rgb(60, 170, 90) };
                ui.colored_label(color, format!("{:.2}", il.value));
                ui.end_row();
            }
            ui.label("Error estimate");
            ui.label(format!("{:.2} %", 100.0 * r.error_estimate));
            ui.end_row();
            ui.label("Equilibrium");
            ui.label(format!("{:.1e}", r.equilibrium_error));
            ui.end_row();
            ui.label("Solver");
            ui.label(format!("{} it · {:.2} s", s.solver.iterations, s.timings.total_s()));
            ui.end_row();
        });
        for f in &r.reactions {
            ui.label(format!("Reaction {}: [{:.1}, {:.1}, {:.1}] N", f.name, f.force[0], f.force[1], f.force[2]));
        }
        for n in &s.process.notes {
            ui.label(egui::RichText::new(format!("Note: {n}")).weak());
        }
        for w in &s.warnings {
            ui.colored_label(Color32::from_rgb(240, 170, 40), format!("Warning: {w}"));
        }
        if let Some(p) = &self.probe {
            ui.separator();
            ui.label(egui::RichText::new(p).monospace());
        }
        if changed {
            self.upload_results();
        }
    }

    fn view_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("View");
        ui.horizontal(|ui| {
            let fit = |app: &mut App, yaw: f64, pitch: f64| {
                if let Some(m) = &app.model {
                    app.camera = Camera::fit(m.surface.center(), m.surface.radius());
                    app.camera.yaw = yaw.to_radians();
                    app.camera.pitch = pitch.to_radians();
                }
            };
            if ui.button("Iso").clicked() {
                fit(self, -135.0, 30.0);
            }
            if ui.button("Front").clicked() {
                fit(self, -90.0, 0.0);
            }
            if ui.button("Top").clicked() {
                fit(self, -90.0, 89.0);
            }
            if ui.button("Right").clicked() {
                fit(self, 0.0, 0.0);
            }
        });
        ui.checkbox(&mut self.clip_on, "Section cut");
        if self.clip_on {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.clip_axis, ClipAxis::X, "X");
                ui.selectable_value(&mut self.clip_axis, ClipAxis::Y, "Y");
                ui.selectable_value(&mut self.clip_axis, ClipAxis::Z, "Z");
                ui.checkbox(&mut self.clip_flip, "Flip");
            });
            ui.add(egui::Slider::new(&mut self.clip_frac, 0.0..=1.0).text("position"));
        }
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        let size = ((rect.width() * ppp).round().max(1.0) as u32, (rect.height() * ppp).round().max(1.0) as u32);
        let h = rect.height().max(1.0) as f64;

        // Camera controls.
        if response.dragged_by(egui::PointerButton::Primary) && !ui.input(|i| i.modifiers.shift) {
            let d = response.drag_delta();
            self.camera.orbit(d.x as f64 / h * std::f64::consts::PI, d.y as f64 / h * std::f64::consts::PI);
        }
        if response.dragged_by(egui::PointerButton::Secondary)
            || response.dragged_by(egui::PointerButton::Middle)
            || (response.dragged_by(egui::PointerButton::Primary) && ui.input(|i| i.modifiers.shift))
        {
            let d = response.drag_delta();
            self.camera.pan(d.x as f64 / h, d.y as f64 / h);
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y + 100.0 * (i.zoom_delta() - 1.0));
            if scroll != 0.0 {
                self.camera.zoom((-scroll as f64 * 0.002).exp());
            }
        }

        // Picking.
        if response.clicked()
            && let (Some(pos), Some(model)) = (response.interact_pointer_pos(), &self.model) {
                let ndc = [
                    2.0 * ((pos.x - rect.left()) / rect.width()) as f64 - 1.0,
                    1.0 - 2.0 * ((pos.y - rect.top()) / rect.height()) as f64,
                ];
                let aspect = rect.width() as f64 / rect.height() as f64;
                let (o, d) = self.camera.ray(ndc, aspect, self.renderer.radius());
                if let Some((tri, _, u, v)) = model.surface.pick(o, d) {
                    let region = model.surface.region_names[model.surface.triangle_region[tri] as usize].clone();
                    if self.picking && self.selected.is_some() {
                        self.toggle_region(region);
                    } else {
                        let t = model.surface.triangles[tri];
                        let w = [1.0 - u - v, u, v];
                        let corner = (0..3).max_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap();
                        let node = model.surface.node[t[corner] as usize] as usize;
                        let p = model.mesh.nodes[node];
                        let mut text = format!("{region}\nnode {node} at ({:.3}, {:.3}, {:.3})", p[0], p[1], p[2]);
                        if let (Some(vals), true) = (&self.field_values, self.show_results) {
                            text += &format!("\n{} = {:.5} {}", self.field.label(), vals[node], self.field.unit());
                        }
                        self.probe = Some(text);
                    }
                }
            }

        // Animation.
        let auto = self.auto_deform();
        let mut deform = if self.show_results { auto * self.deform_mult } else { 0.0 };
        if self.animate && self.show_results {
            self.anim_phase = (self.anim_phase + ui.input(|i| i.stable_dt) as f64 / 1.6).fract();
            let phase = std::f64::consts::TAU * self.anim_phase;
            // Static loads ramp 0 → 1 → 0; vibration modes swing ±.
            deform *= if self.modal.is_some() { phase.sin() } else { 0.5 - 0.5 * phase.cos() } as f32;
            ui.ctx().request_repaint();
        }

        self.update_cap();
        let (lo, hi) = self.field_range();
        let params = ViewParams {
            camera: self.camera,
            deform_scale: deform,
            color: if self.show_results && self.field_values.is_some() {
                ColorMode::Contour { min: lo as f32, max: hi as f32, bands: self.bands }
            } else {
                ColorMode::Plain
            },
            clip: self.clip_plane(),
            show_edges: self.show_edges,
            background: [0.93, 0.94, 0.96, 1.0],
        };
        if self.model.is_some() {
            let view = self.renderer.render(size, &params).clone();
            let device = &self.render_state.device;
            let mut egui_renderer = self.render_state.renderer.write();
            match self.texture {
                Some((id, s)) if s == size => {
                    let _ = id;
                }
                Some((id, _)) => {
                    egui_renderer.update_egui_texture_from_wgpu_texture(device, &view, wgpu::FilterMode::Linear, id);
                    self.texture = Some((id, size));
                }
                None => {
                    let id = egui_renderer.register_native_texture(device, &view, wgpu::FilterMode::Linear);
                    self.texture = Some((id, size));
                }
            }
            drop(egui_renderer);
            if let Some((id, _)) = self.texture {
                ui.painter().image(id, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
        } else {
            ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(237, 240, 245));
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "Open a part or study to begin", egui::FontId::proportional(18.0), Color32::GRAY);
        }

        if self.show_results && self.field_values.is_some() {
            self.legend(ui, rect, lo, hi);
        }
        let hint = if self.picking { "Click faces to select · drag to orbit · right-drag to pan · scroll to zoom" } else { "Drag to orbit · right-drag or shift-drag to pan · scroll to zoom · click to probe" };
        ui.painter().text(rect.left_bottom() + Vec2::new(10.0, -10.0), egui::Align2::LEFT_BOTTOM, hint, egui::FontId::proportional(12.0), Color32::from_gray(90));
    }

    fn legend(&self, ui: &egui::Ui, rect: Rect, lo: f64, hi: f64) {
        let p = ui.painter();
        let bar = Rect::from_min_size(rect.left_top() + Vec2::new(16.0, 40.0), Vec2::new(22.0, (rect.height() * 0.5).clamp(160.0, 360.0)));
        let steps = if self.bands == 0 { 64 } else { self.bands as usize };
        for i in 0..steps {
            let t0 = i as f32 / steps as f32;
            let t1 = (i + 1) as f32 / steps as f32;
            let c = turbo(if self.bands == 0 { t0 } else { (t0 + t1) * 0.5 });
            let r = Rect::from_min_max(Pos2::new(bar.left(), bar.bottom() - t1 * bar.height()), Pos2::new(bar.right(), bar.bottom() - t0 * bar.height()));
            p.rect_filled(r, 0.0, c);
        }
        p.rect_stroke(bar, 0.0, Stroke::new(1.0, Color32::from_gray(60)), egui::StrokeKind::Outside);
        let ticks = if self.bands == 0 { 6 } else { self.bands.min(12) as usize };
        for i in 0..=ticks {
            let t = i as f64 / ticks as f64;
            let v = lo + t * (hi - lo);
            let y = bar.bottom() - t as f32 * bar.height();
            p.text(Pos2::new(bar.right() + 6.0, y), egui::Align2::LEFT_CENTER, fmt_value(v), egui::FontId::monospace(11.0), Color32::from_gray(30));
        }
        p.text(
            bar.left_top() - Vec2::new(0.0, 10.0),
            egui::Align2::LEFT_BOTTOM,
            if self.modal.is_some() { format!("Mode {} shape (relative)", self.mode_index + 1) } else { format!("{} [{}]", self.field.label(), self.field.unit()) },
            egui::FontId::proportional(13.0),
            Color32::from_gray(20),
        );
    }
}

fn fmt_value(v: f64) -> String {
    let a = v.abs();
    if a != 0.0 && !(1e-3..1e5).contains(&a) { format!("{v:.3e}") } else { format!("{v:.4}") }
}

/// Same polynomial turbo map as the shader (sRGB-ish output).
fn turbo(x: f32) -> Color32 {
    let x = x.clamp(0.0, 1.0);
    let v4 = [1.0, x, x * x, x * x * x];
    let v2 = [v4[2] * v4[2], v4[3] * v4[2]];
    let d4 = |c: [f32; 4]| c.iter().zip(v4).map(|(a, b)| a * b).sum::<f32>();
    let d2 = |c: [f32; 2]| c[0] * v2[0] + c[1] * v2[1];
    let r = d4([0.13572138, 4.6153926, -42.660_324, 132.131_09]) + d2([-152.942_4, 59.286_38]);
    let g = d4([0.09140261, 2.194_188_4, 4.842_966_6, -14.185_034]) + d2([4.277_298_5, 2.829_566]);
    let b = d4([0.1066733, 12.641_946, -60.582_047, 110.362_77]) + d2([-89.903_11, 27.348_25]);
    let q = |c: f32| (c.clamp(0.0, 1.0) * 255.0) as u8;
    Color32::from_rgb(q(r), q(g), q(b))
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_job();
        // Accept dropped files.
        let dropped: Vec<PathBuf> = ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if let Some(p) = dropped.first() {
            let ctx = ui.ctx().clone();
            self.open_path(p, &ctx);
        }
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(4.0);
            self.toolbar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::left("study").resizable(true).default_size(330.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.study_panel(ui));
        });
        egui::Panel::right("results").resizable(true).default_size(300.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                self.results_panel(ui);
                ui.separator();
                self.view_panel(ui);
            });
        });
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
    }
}
