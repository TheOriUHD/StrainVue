//! Study file schema (`.svs.toml`). Units: mm, N, MPa, tonne/mm³, s.
//!
//! The desktop app saves exactly this format, so every study can also be
//! run headless with `sv solve`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Study {
    #[serde(default)]
    pub study: StudyInfo,
    pub geometry: Geometry,
    #[serde(default)]
    pub mesh: MeshSettings,
    pub material: MaterialSpec,
    /// Manufacturing process (default: generic isotropic).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessSpec>,
    #[serde(default, rename = "constraint")]
    pub constraints: Vec<Constraint>,
    #[serde(default, rename = "load")]
    pub loads: Vec<Load>,
    #[serde(default)]
    pub solver: SolverSettings,
    #[serde(default)]
    pub modal: ModalSettings,
    #[serde(default)]
    pub buckling: BucklingSettings,
    #[serde(default)]
    pub thermal: ThermalSettings,
    #[serde(default, rename = "thermal_bc", skip_serializing_if = "Vec::is_empty")]
    pub thermal_bcs: Vec<ThermalBcSpec>,
    /// Guided load test: where the load goes, its direction and the mass to hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_test: Option<LoadTestSettings>,
    #[serde(default)]
    pub output: OutputSettings,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyInfo {
    #[serde(default = "default_name")]
    pub name: String,
    #[serde(default)]
    pub analysis: Analysis,
}

impl Default for StudyInfo {
    fn default() -> Self {
        Self { name: default_name(), analysis: Analysis::Static }
    }
}

fn default_name() -> String {
    "study".into()
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Analysis {
    #[default]
    Static,
    Modal,
    Buckling,
    Thermal,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Geometry {
    /// Axis-aligned box from the origin.
    Box { size: [f64; 3], cells: [usize; 3] },
    /// Hollow cylinder along z (full 360°) from z = 0.
    Tube { inner_radius: f64, outer_radius: f64, length: f64, cells: [usize; 3] },
    /// A mesh or CAD file: .msh (Gmsh), .step/.stp/.iges/.brep/.stl (meshed by sv-geom).
    File { path: PathBuf },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshSettings {
    /// Target element size (mm) for CAD meshing; 0 = automatic.
    #[serde(default)]
    pub size: f64,
    /// Element order (only 2 is supported for solving).
    #[serde(default = "two")]
    pub order: u8,
}

impl Default for MeshSettings {
    fn default() -> Self {
        Self { size: 0.0, order: 2 }
    }
}

fn two() -> u8 {
    2
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialSpec {
    /// Library material id (see `sv materials`); explicit fields below override it.
    #[serde(default)]
    pub name: Option<String>,
    pub youngs: Option<f64>,
    pub poisson: Option<f64>,
    #[serde(rename = "yield")]
    pub yield_strength: Option<f64>,
    pub ultimate: Option<f64>,
    pub density: Option<f64>,
    /// Thermal conductivity W/(m·K) and expansion 1/K (override the library).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conductivity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expansion: Option<f64>,
    /// Printed materials: modulus and strength along the build direction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youngs_z: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength_z: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProcessKind {
    /// Isotropic bulk material, no process effects.
    #[default]
    Generic,
    /// Fused deposition (FFF) 3D printing: anisotropic, walls + infill.
    Fdm,
    /// Resin printing (SLA/DLP/MSLA).
    Sla,
    /// Powder bed fusion (SLS, MJF).
    Sls,
    /// Machined from wrought stock.
    Cnc,
    /// Cast metal.
    Casting,
    /// Injection-moulded polymer.
    Injection,
}

impl ProcessKind {
    pub const ALL: [ProcessKind; 7] = [
        ProcessKind::Generic,
        ProcessKind::Fdm,
        ProcessKind::Sla,
        ProcessKind::Sls,
        ProcessKind::Cnc,
        ProcessKind::Casting,
        ProcessKind::Injection,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ProcessKind::Generic => "Generic (isotropic)",
            ProcessKind::Fdm => "3D print: FDM / FFF",
            ProcessKind::Sla => "3D print: SLA / resin",
            ProcessKind::Sls => "3D print: SLS / MJF",
            ProcessKind::Cnc => "CNC machined",
            ProcessKind::Casting => "Casting",
            ProcessKind::Injection => "Injection moulded",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessSpec {
    #[serde(rename = "type", default)]
    pub kind: ProcessKind,
    /// FDM build (layer stacking) direction.
    #[serde(default = "z_up")]
    pub build_direction: [f64; 3],
    /// FDM infill relative density in (0, 1]; 1 = solid.
    #[serde(default = "one")]
    pub infill_density: f64,
    #[serde(default = "gyroid")]
    pub infill_pattern: String,
    /// FDM solid wall/skin thickness (mm).
    #[serde(default = "wall")]
    pub wall_thickness: f64,
    /// FDM layer height (mm), for display.
    #[serde(default = "layer")]
    pub layer_height: f64,
    /// Override the Z/XY strength ratio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_strength_factor: Option<f64>,
    /// Override the Z/XY stiffness ratio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_stiffness_factor: Option<f64>,
    /// Casting strength knock-down in (0, 1].
    #[serde(default = "casting_q")]
    pub casting_quality: f64,
}

impl Default for ProcessSpec {
    fn default() -> Self {
        Self {
            kind: ProcessKind::Generic,
            build_direction: z_up(),
            infill_density: 1.0,
            infill_pattern: gyroid(),
            wall_thickness: wall(),
            layer_height: layer(),
            z_strength_factor: None,
            z_stiffness_factor: None,
            casting_quality: casting_q(),
        }
    }
}

fn layer() -> f64 {
    0.2
}
fn z_up() -> [f64; 3] {
    [0.0, 0.0, 1.0]
}
fn one() -> f64 {
    1.0
}
fn gyroid() -> String {
    "gyroid".into()
}
fn wall() -> f64 {
    1.2
}
fn casting_q() -> f64 {
    0.8
}

/// Which part of the boundary a constraint or load acts on.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Selector {
    /// Boundary faces lying in the plane `axis = value`.
    Plane { axis: Axis, value: f64 },
    /// Boundary faces entirely inside an axis-aligned box.
    Box { min: [f64; 3], max: [f64; 3] },
    /// Boundary faces on a cylinder (axis through `point` along `direction`).
    Cylinder { point: [f64; 3], direction: [f64; 3], radius: f64 },
    /// A named surface group from the mesh/CAD file (`face:<id>` for CAD faces,
    /// `region:<k>` for auto-detected regions of generated or STL meshes).
    Group(String),
    /// Several named surface groups.
    Groups(Vec<String>),
    /// The whole boundary.
    All,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Constraint {
    /// All displacement components zero.
    Fixed {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
    },
    /// Prescribed components; omitted components stay free.
    Displacement {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        ux: Option<f64>,
        uy: Option<f64>,
        uz: Option<f64>,
    },
    /// No motion normal to a planar, axis-aligned face (symmetry plane / roller).
    Frictionless {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
    },
    /// Bolted to a rigid support: the hole wall and the washer rings at both
    /// ends of the hole are held (select the hole's cylindrical faces).
    Bolt {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        /// Washer/head outer diameter (mm); default twice the hole diameter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        washer_diameter: Option<f64>,
        /// Tightening preload (N). Set it to model the bolt as an elastic clamp that
        /// presses the part onto its support (the joint can then open under load);
        /// leave it out for an ideal rigid bolt.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preload: Option<f64>,
        /// Property class: 8.8 (default), 10.9 or 12.9.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grade: Option<String>,
    },
    /// Rests against a rigid support: pushes back but never pulls, so the part can
    /// lift off (frictionless, compression-only contact).
    Contact {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
    },
}

impl Constraint {
    pub fn name(&self) -> &Option<String> {
        match self {
            Constraint::Fixed { name, .. }
            | Constraint::Displacement { name, .. }
            | Constraint::Frictionless { name, .. }
            | Constraint::Bolt { name, .. }
            | Constraint::Contact { name, .. } => name,
        }
    }
    pub fn name_mut(&mut self) -> &mut Option<String> {
        match self {
            Constraint::Fixed { name, .. }
            | Constraint::Displacement { name, .. }
            | Constraint::Frictionless { name, .. }
            | Constraint::Bolt { name, .. }
            | Constraint::Contact { name, .. } => name,
        }
    }
    pub fn selector(&self) -> &Selector {
        match self {
            Constraint::Fixed { on, .. }
            | Constraint::Displacement { on, .. }
            | Constraint::Frictionless { on, .. }
            | Constraint::Bolt { on, .. }
            | Constraint::Contact { on, .. } => on,
        }
    }
    pub fn selector_mut(&mut self) -> &mut Selector {
        match self {
            Constraint::Fixed { on, .. }
            | Constraint::Displacement { on, .. }
            | Constraint::Frictionless { on, .. }
            | Constraint::Bolt { on, .. }
            | Constraint::Contact { on, .. } => on,
        }
    }
    /// Short display name of the kind.
    pub fn kind_label(&self) -> &'static str {
        match self {
            Constraint::Fixed { .. } => "Clamped",
            Constraint::Displacement { .. } => "Moved",
            Constraint::Frictionless { .. } => "Slides",
            Constraint::Bolt { preload: Some(_), .. } => "Screw, tightened",
            Constraint::Bolt { .. } => "Screw",
            Constraint::Contact { .. } => "Sits on",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Load {
    /// Total force vector (N) spread uniformly over the selected area.
    Force {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        vector: [f64; 3],
    },
    /// Surface traction (MPa) vector.
    Traction {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        vector: [f64; 3],
    },
    /// Normal pressure (MPa); positive pushes into the surface.
    Pressure {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        value: f64,
    },
    /// Acceleration field (mm/s²) acting on the material density, e.g. [0, 0, -9810].
    Gravity { name: Option<String>, vector: [f64; 3] },
    /// Force (N) transmitted by a bolt through a hole (select the hole's cylindrical
    /// faces): sideways components bear on the hole wall, the component along the
    /// bolt presses the head/washer onto the face around the hole.
    Bolt {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        vector: [f64; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        washer_diameter: Option<f64>,
    },
    /// A mass (kg) hanging on the selected faces: m·g newtons along `direction`
    /// (default down, −Z). With `via_bolt` the faces are a hole and the weight hangs on
    /// a bolt through it.
    Weight {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        mass: f64,
        #[serde(default = "down")]
        direction: [f64; 3],
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        via_bolt: bool,
    },
}

/// Standard gravity (m/s²): 1 kg weighs this many newtons.
pub const STANDARD_GRAVITY: f64 = 9.80665;

impl Load {
    pub fn name(&self) -> &Option<String> {
        match self {
            Load::Force { name, .. }
            | Load::Traction { name, .. }
            | Load::Pressure { name, .. }
            | Load::Gravity { name, .. }
            | Load::Bolt { name, .. }
            | Load::Weight { name, .. } => name,
        }
    }
    pub fn name_mut(&mut self) -> &mut Option<String> {
        match self {
            Load::Force { name, .. }
            | Load::Traction { name, .. }
            | Load::Pressure { name, .. }
            | Load::Gravity { name, .. }
            | Load::Bolt { name, .. }
            | Load::Weight { name, .. } => name,
        }
    }
    /// Faces the load acts on (`None` for gravity, which acts on the whole part).
    pub fn selector(&self) -> Option<&Selector> {
        match self {
            Load::Force { on, .. }
            | Load::Traction { on, .. }
            | Load::Pressure { on, .. }
            | Load::Bolt { on, .. }
            | Load::Weight { on, .. } => Some(on),
            Load::Gravity { .. } => None,
        }
    }
    pub fn selector_mut(&mut self) -> Option<&mut Selector> {
        match self {
            Load::Force { on, .. }
            | Load::Traction { on, .. }
            | Load::Pressure { on, .. }
            | Load::Bolt { on, .. }
            | Load::Weight { on, .. } => Some(on),
            Load::Gravity { .. } => None,
        }
    }
    /// A weight as the equivalent force (or bolt force); other loads unchanged.
    pub fn resolved(&self) -> Load {
        match self {
            Load::Weight { name, on, mass, direction, via_bolt } => {
                let l = (direction[0].powi(2) + direction[1].powi(2) + direction[2].powi(2)).sqrt().max(1e-300);
                let vector = direction.map(|d| d / l * mass * STANDARD_GRAVITY);
                if *via_bolt {
                    Load::Bolt { name: name.clone(), on: on.clone(), vector, washer_diameter: None }
                } else {
                    Load::Force { name: name.clone(), on: on.clone(), vector }
                }
            }
            l => l.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadTestSettings {
    /// Faces carrying the load (or the hole, with `through_bolt`).
    #[serde(rename = "where")]
    pub on: Selector,
    #[serde(default)]
    pub through_bolt: bool,
    /// Direction of the force on the part; default down (−Z, gravity).
    #[serde(default = "down")]
    pub direction: [f64; 3],
    /// Mass the part must hold (kg).
    #[serde(default = "ten")]
    pub target_kg: f64,
    #[serde(default = "yes_bool")]
    pub self_weight: bool,
}

fn down() -> [f64; 3] {
    [0.0, 0.0, -1.0]
}
fn ten() -> f64 {
    10.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BucklingSettings {
    /// Number of buckling modes.
    #[serde(default = "three")]
    pub modes: usize,
}

impl Default for BucklingSettings {
    fn default() -> Self {
        Self { modes: three() }
    }
}

fn three() -> usize {
    3
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThermalSettings {
    /// Stress-free temperature (°C).
    #[serde(default = "twenty")]
    pub reference_temperature: f64,
    /// Also compute thermal stresses (needs constraints).
    #[serde(default = "yes_bool")]
    pub stress: bool,
}

impl Default for ThermalSettings {
    fn default() -> Self {
        Self { reference_temperature: twenty(), stress: true }
    }
}

fn twenty() -> f64 {
    20.0
}
fn yes_bool() -> bool {
    true
}

/// Thermal boundary condition. Units: °C, W, W/(m²·K).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum ThermalBcSpec {
    /// Fixed surface temperature (°C).
    Temperature {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        value: f64,
    },
    /// Heat input in W over the faces (negative removes heat).
    Heat {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        power: f64,
    },
    /// Convection: coefficient h in W/(m²·K) to an ambient temperature in °C.
    Convection {
        name: Option<String>,
        #[serde(rename = "where")]
        on: Selector,
        h: f64,
        ambient: f64,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModalSettings {
    /// Number of natural frequencies to compute.
    #[serde(default = "six")]
    pub modes: usize,
}

impl Default for ModalSettings {
    fn default() -> Self {
        Self { modes: six() }
    }
}

fn six() -> usize {
    6
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolverSettings {
    #[serde(default)]
    pub method: sv_fem::Method,
    #[serde(default = "default_tol")]
    pub tolerance: f64,
    #[serde(default = "default_iter")]
    pub max_iterations: usize,
    /// "cpu", "gpu" (first GPU), "gpu:<index>" (see `sv devices`), or "auto".
    #[serde(default = "default_device")]
    pub device: String,
}

fn default_device() -> String {
    "auto".into()
}

impl Default for SolverSettings {
    fn default() -> Self {
        Self {
            method: sv_fem::Method::Amg,
            tolerance: default_tol(),
            max_iterations: default_iter(),
            device: default_device(),
        }
    }
}

fn default_tol() -> f64 {
    1e-10
}
fn default_iter() -> usize {
    20_000
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputSettings {
    /// Output directory, relative to the study file.
    #[serde(default = "default_out")]
    pub directory: PathBuf,
    #[serde(default = "yes")]
    pub vtu: bool,
}

impl Default for OutputSettings {
    fn default() -> Self {
        Self { directory: default_out(), vtu: true }
    }
}

fn default_out() -> PathBuf {
    PathBuf::from("results")
}
fn yes() -> bool {
    true
}

impl Study {
    pub fn from_toml(text: &str) -> anyhow::Result<Study> {
        Ok(toml::from_str(text)?)
    }

    pub fn to_toml(&self) -> anyhow::Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }
}

#[cfg(test)]
mod weight_tests {
    use super::*;

    #[test]
    fn weight_resolves_to_force() {
        let w =
            Load::Weight { name: None, on: Selector::All, mass: 10.0, direction: [0.0, 0.0, -2.0], via_bolt: false };
        let Load::Force { vector, .. } = w.resolved() else { panic!() };
        assert!((vector[2] + 98.0665).abs() < 1e-9 && vector[0] == 0.0);
        let b = Load::Weight { name: None, on: Selector::All, mass: 1.0, direction: [1.0, 0.0, 0.0], via_bolt: true };
        assert!(matches!(b.resolved(), Load::Bolt { .. }));
    }
}
