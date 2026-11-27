//! Manufacturing-process-aware material modelling (PLAN.md §5).
//!
//! The process turns a library material into material zones with elastic
//! laws and strengths:
//! - FDM: transversely isotropic about the build direction, weaker along it;
//!   solid perimeter/skin walls plus a homogenised infill core.
//! - SLA, SLS/MJF, injection moulding (unfilled), CNC: isotropic.
//! - Casting: isotropic with a casting-quality knock-down on strength.
//!
//! Failure: a quadratic (Tsai-Wu type, equal tension/compression) criterion in
//! material axes, which reduces exactly to von Mises for isotropic zones, plus
//! an interlayer (delamination) criterion for FDM.

use crate::ResolvedMaterial;
use crate::study::{ProcessKind, ProcessSpec};
use anyhow::{Result, bail};
use rayon::prelude::*;
use serde::Serialize;
use sv_fem::material::{Elastic, Isotropic, MaterialField, TransverselyIsotropic, frame_from_axis, rotate_stress};
use sv_mesh::Mesh;

/// Default Z/XY strength ratio when a material has no measured Z value (PLAN.md §5:
/// unfilled ≈ 0.6, fibre-filled ≈ 0.45; conservative, override with `z_strength_factor`).
pub const DEFAULT_Z_STRENGTH_UNFILLED: f64 = 0.6;
pub const DEFAULT_Z_STRENGTH_FILLED: f64 = 0.45;
/// Default Z/XY stiffness ratio when unmeasured (estimate).
pub const DEFAULT_Z_STIFFNESS: f64 = 0.85;
/// Boundary faces with |n·d| above this count as top/bottom skin (normal within ~45° of
/// the build direction); the rest are side walls covered by perimeters.
pub const SKIN_NORMAL_COS: f64 = 0.7;

/// Homogenised stiffness/strength of one sparse-infill pattern, as Gibson–Ashby power laws
/// of the relative density ρ, separately in the layer plane and along the build direction:
///
/// - E_plane,eff = E_plane · `in_plane_factor` · ρ^`stiffness_exponent`
/// - σ_plane,eff = σ_plane · `in_plane_factor` · ρ^`strength_exponent`
/// - E_z,eff = E_z · `z_factor` · ρ^`z_stiffness_exponent`, σ_z,eff likewise with `z_strength_exponent`
///
/// Exponent ≈ 1 means stretching-dominated walls loaded along their length; ≈ 2 (stiffness)
/// and 1.5 (strength) means bending-dominated cells (Gibson & Ashby, *Cellular Solids*, 2nd ed.,
/// CUP 1997, ch. 4–6). The factors are the geometric prefactors (e.g. ρ/3 for a triangular
/// lattice, 1.5ρ³ in-plane for a regular hexagonal honeycomb, ρ for prism walls loaded along
/// their axis). TPMS gyroid values follow Maskery et al., Polymer 152 (2018) 62–71 and
/// Al-Ketan & Abu Al-Rub, Adv. Eng. Mater. 21 (2019) 1900524 (sheet gyroids: n ≈ 1.5–1.8).
/// Pattern rankings for printed PLA agree with Fernandez-Vicente et al., 3D Print. Addit.
/// Manuf. 3 (2016) 183–192 and Lubombo & Huneault, Mater. Today Commun. 17 (2018) 214–228.
/// All entries are estimates for design screening, not measured RVE tables.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct InfillPattern {
    pub id: &'static str,
    pub name: &'static str,
    /// Other slicer spellings (PrusaSlicer / Bambu Studio / OrcaSlicer).
    pub aliases: &'static [&'static str],
    pub stiffness_exponent: f64,
    pub strength_exponent: f64,
    pub in_plane_factor: f64,
    pub z_factor: f64,
    pub z_stiffness_exponent: f64,
    pub z_strength_exponent: f64,
    /// Repeat spacing as a multiple of line_width / ρ (see [`infill_cell`]).
    pub cell_factor: f64,
    pub note: &'static str,
}

#[allow(clippy::too_many_arguments)]
const fn pattern(
    id: &'static str,
    name: &'static str,
    aliases: &'static [&'static str],
    (stiffness_exponent, strength_exponent, in_plane_factor): (f64, f64, f64),
    (z_stiffness_exponent, z_strength_exponent, z_factor): (f64, f64, f64),
    cell_factor: f64,
    note: &'static str,
) -> InfillPattern {
    InfillPattern {
        id,
        name,
        aliases,
        stiffness_exponent,
        strength_exponent,
        in_plane_factor,
        z_factor,
        z_stiffness_exponent,
        z_strength_exponent,
        cell_factor,
        note,
    }
}

/// Infill patterns: (plane n, m, factor), (Z n, m, factor), cell factor.
pub const INFILL_PATTERNS: &[InfillPattern] = &[
    pattern(
        "gyroid",
        "Gyroid",
        &[],
        (1.6, 1.5, 1.0),
        (1.6, 1.5, 1.0),
        2.0 * std::f64::consts::PI / 2.44,
        "sheet-TPMS-like, near isotropic",
    ),
    pattern(
        "grid",
        "Grid",
        &[],
        (1.0, 1.0, 0.4),
        (1.0, 1.0, 0.9),
        2.0,
        "crossed vertical walls: stretch-dominated along the walls, weaker off-axis; continuous in Z",
    ),
    pattern(
        "rectilinear",
        "Rectilinear / lines",
        &["lines", "line", "zig-zag", "zigzag", "alignedrectilinear", "aligned rectilinear", "monotonic"],
        (1.0, 1.0, 0.4),
        (2.0, 1.5, 0.5),
        1.0,
        "one direction per layer: layers touch only at line crossings, so Z is bending-dominated",
    ),
    pattern(
        "triangles",
        "Triangles",
        &["triangle", "tri-hexagon", "trihexagon", "stars"],
        (1.0, 1.0, 0.33),
        (1.0, 1.0, 0.9),
        3.0,
        "triangular lattice: in-plane isotropic, E ≈ ρ/3·E_s (Gibson–Ashby)",
    ),
    pattern(
        "cubic",
        "Cubic",
        &[],
        (1.3, 1.2, 0.5),
        (1.3, 1.2, 0.5),
        3.0,
        "three tilted wall families: 3D plate lattice, near isotropic (estimate)",
    ),
    pattern(
        "adaptive-cubic",
        "Adaptive cubic",
        &["adaptivecubic", "adaptive cubic", "support-cubic", "supportcubic", "support cubic"],
        (1.3, 1.2, 0.5),
        (1.3, 1.2, 0.5),
        3.0,
        "cubic at the nominal density; real density falls away from walls, so the core is overestimated",
    ),
    pattern(
        "honeycomb",
        "Honeycomb",
        &["2d-honeycomb", "2dhoneycomb"],
        (2.75, 2.6, 1.0),
        (1.0, 1.0, 0.9),
        2.0,
        "hexagonal prisms: in-plane bending-dominated (≈1.5ρ³, Gibson–Ashby), stiff along Z",
    ),
    pattern(
        "3d-honeycomb",
        "3D honeycomb",
        &["3dhoneycomb", "3d honeycomb"],
        (2.0, 1.5, 0.8),
        (2.0, 1.5, 0.8),
        2.0,
        "truncated-octahedron cells: bending-dominated, near isotropic (estimate)",
    ),
    pattern(
        "crosshatch",
        "Cross hatch",
        &["cross-hatch", "cross hatch"],
        (1.0, 1.0, 0.4),
        (1.5, 1.3, 0.6),
        1.0,
        "rectilinear blocks with alternating direction; Z between grid and rectilinear (estimate)",
    ),
    pattern(
        "lightning",
        "Lightning",
        &[],
        (1.0, 1.0, 0.02),
        (1.0, 1.0, 0.02),
        1.0,
        "only supports top skins: near-zero structural contribution, walls carry the load",
    ),
];

/// Look up an infill pattern by id or slicer alias (case-insensitive, `_`/space = `-`).
pub fn infill_pattern(name: &str) -> Option<&'static InfillPattern> {
    let n = name.trim().to_ascii_lowercase().replace('_', "-");
    let squash = n.replace(['-', ' '], "");
    INFILL_PATTERNS.iter().find(|p| {
        p.id == n
            || p.id.replace('-', "") == squash
            || p.aliases.iter().any(|a| *a == n || a.replace(['-', ' '], "") == squash)
    })
}

/// Repeat spacing (mm) of an infill pattern at relative density `density` and extrusion
/// `line_width`, following PrusaSlicer/OrcaSlicer (`Fill*.cpp`), where `w/ρ` is the spacing
/// of a single family of parallel lines:
/// - rectilinear, crosshatch, lightning (nominal): `w/ρ` (one line family per layer).
/// - grid: `2w/ρ` (two families share the density in every layer).
/// - triangles, cubic, adaptive cubic: `3w/ρ` (three families).
/// - honeycomb, 3D honeycomb: `2w/ρ` (hexagon width; `distance = w/ρ`, `hex_width = 2·distance`).
/// - gyroid: period `2π·w/(2.44·ρ)` (FillGyroid scales by `density × DensityAdjust = 2.44`).
///
/// Unknown patterns use gyroid.
pub fn infill_cell(pattern: &str, density: f64, line_width: f64) -> f64 {
    let p = infill_pattern(pattern).unwrap_or(&INFILL_PATTERNS[0]);
    p.cell_factor * line_width / density.clamp(1e-3, 1.0)
}

/// One material zone with its strengths in material axes.
#[derive(Clone, Debug, Serialize)]
pub struct Zone {
    pub name: String,
    #[serde(skip)]
    pub elastic: Elastic,
    /// Strength in the layer plane (or isotropic strength).
    pub strength_plane: f64,
    /// Strength along the build direction (equal to `strength_plane` if isotropic).
    pub strength_axis: f64,
    /// Build direction (unit), or `None` for isotropic zones.
    pub axis: Option<[f64; 3]>,
    pub elements: usize,
}

/// Material zones for a mesh.
pub struct ProcessModel {
    pub process: ProcessKind,
    pub zones: Vec<Zone>,
    pub field: MaterialField,
    pub notes: Vec<String>,
    /// Per node: whether its stress decides strength (empty: every node). Nodes right at a
    /// rigid support are left out, see [`ProcessModel::exclude_rigid_supports`].
    pub judged: Vec<bool>,
}

impl ProcessModel {
    /// Whether node `n`'s stress counts for safety factors and first damage.
    pub fn is_judged(&self, n: usize) -> bool {
        self.judged.get(n).copied().unwrap_or(true)
    }

    /// Leave nodes within a band of rigid supports out of the strength verdict: faces held
    /// completely rigid (Fixed, prescribed displacement, a snug screw's bore and washer ring).
    /// A perfectly rigid face makes the stress at its edge grow without bound as the mesh
    /// is refined (a singularity, not a real stress); real clamps, walls and screws give a
    /// little. The band is a physical distance (2 % of the part size, 1–5 mm, and at least
    /// one element), so the verdict does not depend on the mesh. Symmetry (one direction
    /// held) and resting contact stay judged. Returns the band width, or `None` when nothing
    /// is held rigid.
    pub fn exclude_rigid_supports(&mut self, mesh: &Mesh, dirichlet: &sv_fem::bc::Dirichlet) -> Option<f64> {
        let rigid = |n: u32| (0..3).all(|k| dirichlet.value.get(3 * n as usize + k).is_some_and(|v| v.is_some()));
        let tris: Vec<[sv_mesh::Point; 3]> = mesh
            .boundary_faces()
            .iter()
            .filter(|f| f.nodes[..3].iter().all(|&n| rigid(n)))
            .map(|f| mesh.face_triangle(f).0)
            .collect();
        if tris.is_empty() {
            return None;
        }
        let (lo, hi) = mesh.bbox();
        let diag = ((0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>()).sqrt();
        let band = (0.02 * diag).clamp(1.0, 5.0).max(typical_surface_element_size(mesh));
        let d = sv_mesh::distance_to_triangles(&mesh.nodes, &tris, band * 1.01);
        self.judged = d.iter().map(|&x| !(x <= band)).collect();
        if self.judged.iter().all(|j| !j) {
            self.judged.clear();
            return None;
        }
        Some(band)
    }
}

fn unit(v: [f64; 3]) -> Result<[f64; 3]> {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n == 0.0 {
        bail!("process.build_direction must be nonzero");
    }
    Ok(v.map(|x| x / n))
}

pub fn build(mesh: &Mesh, mat: &ResolvedMaterial, spec: Option<&ProcessSpec>) -> Result<ProcessModel> {
    let default_spec = ProcessSpec::default();
    let spec = spec.unwrap_or(&default_spec);
    let ne = mesh.tets.len();
    let strength = mat.yield_strength.or(mat.ultimate);
    let iso = Elastic::Isotropic(Isotropic::new(mat.youngs, mat.poisson));
    let mut notes = Vec::new();
    let single = |name: &str, s: Option<f64>, elastic: Elastic| {
        let s = s.unwrap_or(f64::INFINITY);
        (
            vec![Zone { name: name.into(), elastic, strength_plane: s, strength_axis: s, axis: None, elements: ne }],
            vec![0u16; ne],
        )
    };
    let (zones, of_element) = match spec.kind {
        ProcessKind::Generic | ProcessKind::Cnc | ProcessKind::Sla | ProcessKind::Injection => {
            if spec.kind == ProcessKind::Sla {
                notes.push("SLA resin treated as isotropic (vendor data shows small orientation effects)".into());
            }
            if spec.kind == ProcessKind::Injection {
                notes.push(
                    "injection moulding: isotropic model; fibre orientation of filled grades is not mapped".into(),
                );
            }
            single("bulk", strength, iso)
        }
        ProcessKind::Sls => {
            notes.push("SLS/MJF: near-isotropic strength; ductility along the build direction is lower".into());
            single("bulk", strength, iso)
        }
        ProcessKind::Casting => {
            let q = spec.casting_quality;
            if !(0.0..=1.0).contains(&q) || q == 0.0 {
                bail!("process.casting_quality must be in (0, 1]");
            }
            notes.push(format!("casting: strength × {q} for porosity (estimate; fatigue is affected more)"));
            single("cast bulk", strength.map(|s| s * q), iso)
        }
        ProcessKind::Fdm => {
            let axis = unit(spec.build_direction)?;
            let ez = spec
                .z_stiffness_factor
                .map(|f| f * mat.youngs)
                .or(mat.youngs_z)
                .unwrap_or(DEFAULT_Z_STIFFNESS * mat.youngs);
            let sxy = strength.unwrap_or(f64::INFINITY);
            let default_factor = if mat.fiber_filled { DEFAULT_Z_STRENGTH_FILLED } else { DEFAULT_Z_STRENGTH_UNFILLED };
            let sz = match (spec.z_strength_factor, mat.strength_z) {
                (Some(f), _) => sxy * f,
                (None, Some(z)) => z,
                (None, None) => {
                    notes.push(format!("no measured Z strength: using {default_factor} × XY (conservative default)"));
                    sxy * default_factor
                }
            };
            let nu = mat.poisson;
            let law = |scale_plane: f64, scale_axis: f64| {
                let (ep, ez) = (scale_plane * mat.youngs, scale_axis * ez);
                let r = ez / ep;
                Elastic::TransverselyIsotropic(TransverselyIsotropic {
                    e_plane: ep,
                    e_axis: ez,
                    nu_plane: nu,
                    // ν_zp = ν·E_z/E_p keeps ν_pz = ν (symmetric compliance) when E_z ≤ E_p; when the
                    // axis is stiffer (e.g. honeycomb prisms) cap ν_zp at ν to stay positive definite.
                    nu_axis_plane: nu * r.min(1.0),
                    g_axis: ep.min(ez) / (2.0 * (1.0 + nu)),
                    axis,
                })
            };
            let rho = spec.infill_density;
            if !(0.0..=1.0).contains(&rho) || rho == 0.0 {
                bail!("process.infill_density must be in (0, 1]");
            }
            if rho >= 0.999 {
                (
                    vec![Zone {
                        name: "solid print".into(),
                        elastic: law(1.0, 1.0),
                        strength_plane: sxy,
                        strength_axis: sz,
                        axis: Some(axis),
                        elements: ne,
                    }],
                    vec![0u16; ne],
                )
            } else {
                let shell = Shell::of(spec)?;
                let is_wall = wall_elements(mesh, axis, &shell);
                let of: Vec<u16> = is_wall.iter().map(|&w| if w { 0 } else { 1 }).collect();
                let walls = is_wall.iter().filter(|&&w| w).count();
                let pat = match infill_pattern(&spec.infill_pattern) {
                    Some(p) => p,
                    None => {
                        notes.push(format!("unknown infill pattern '{}': modelled as gyroid", spec.infill_pattern));
                        &INFILL_PATTERNS[0]
                    }
                };
                let (fe_p, fs_p) = (
                    pat.in_plane_factor * rho.powf(pat.stiffness_exponent),
                    pat.in_plane_factor * rho.powf(pat.strength_exponent),
                );
                let (fe_z, fs_z) = (
                    pat.z_factor * rho.powf(pat.z_stiffness_exponent),
                    pat.z_factor * rho.powf(pat.z_strength_exponent),
                );
                notes.push(format!(
                    "shell: {:.2} mm perimeters, {:.2} mm top / {:.2} mm bottom skin",
                    shell.perimeter, shell.top, shell.bottom
                ));
                notes.push(format!(
                    "{} infill {:.0}%: E × {:.3} in plane, × {:.3} along Z (estimate: {})",
                    pat.name,
                    100.0 * rho,
                    fe_p,
                    fe_z,
                    pat.note
                ));
                if walls == ne {
                    notes.push("shell covers the whole part: modelled as solid".into());
                }
                let t = shell.perimeter.min(shell.top).min(shell.bottom);
                let h = typical_surface_element_size(mesh);
                if t > 0.0 && h > 1.5 * t {
                    notes.push(format!(
                        "WARNING: surface elements (~{h:.1} mm) are coarser than the {t:.2} mm shell, so the wall/infill \
                         split is approximate; set mesh.size near {t:.1} mm"
                    ));
                }
                (
                    vec![
                        Zone {
                            name: "walls (perimeters, top/bottom)".into(),
                            elastic: law(1.0, 1.0),
                            strength_plane: sxy,
                            strength_axis: sz,
                            axis: Some(axis),
                            elements: walls,
                        },
                        Zone {
                            name: format!("infill {}", pat.name.to_lowercase()),
                            elastic: law(fe_p, fe_z),
                            strength_plane: sxy * fs_p,
                            strength_axis: sz * fs_z,
                            axis: Some(axis),
                            elements: ne - walls,
                        },
                    ],
                    of,
                )
            }
        }
    };
    let field = MaterialField::new(zones.iter().map(|z| z.elastic).collect(), of_element);
    Ok(ProcessModel { process: spec.kind, zones, field, notes, judged: Vec::new() })
}

/// Solid shell thicknesses of an FDM part (mm).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Shell {
    /// Perimeters on side walls (faces roughly parallel to the build direction).
    pub perimeter: f64,
    /// Top skin (faces whose outward normal points along the build direction).
    pub top: f64,
    /// Bottom skin (faces whose outward normal points against the build direction).
    pub bottom: f64,
}

impl Shell {
    pub fn of(spec: &ProcessSpec) -> Result<Shell> {
        let s = Shell {
            perimeter: spec.perimeter_thickness(),
            top: spec.top_skin_thickness(),
            bottom: spec.bottom_skin_thickness(),
        };
        if !(s.perimeter >= 0.0 && s.top >= 0.0 && s.bottom >= 0.0) {
            bail!("process: wall/skin thickness must be ≥ 0 (check wall_thickness, line_width, layer_height)");
        }
        Ok(s)
    }
}

/// Which elements are solid shell: the centroid lies within the perimeter thickness of a
/// side face (|n·d| ≤ [`SKIN_NORMAL_COS`]), or within the top/bottom skin thickness of a
/// face whose outward normal points along / against the build direction `axis` (unit).
pub fn wall_elements(mesh: &Mesh, axis: [f64; 3], shell: &Shell) -> Vec<bool> {
    let faces = mesh.boundary_faces();
    let mut groups: [Vec<[sv_mesh::Point; 3]>; 3] = Default::default();
    for f in &faces {
        let (t, n) = mesh.face_triangle(f);
        let c = n[0] * axis[0] + n[1] * axis[1] + n[2] * axis[2];
        let g = if c > SKIN_NORMAL_COS {
            1
        } else if c < -SKIN_NORMAL_COS {
            2
        } else {
            0
        };
        groups[g].push(t);
    }
    let centroids = mesh.element_centroids();
    let mut wall = vec![false; centroids.len()];
    for (tris, t) in groups.iter().zip([shell.perimeter, shell.top, shell.bottom]) {
        if t <= 0.0 || tris.is_empty() {
            continue;
        }
        let d = sv_mesh::distance_to_triangles(&centroids, tris, t);
        for (w, d) in wall.iter_mut().zip(d) {
            *w |= d <= t;
        }
    }
    wall
}

/// Median corner-edge length of boundary faces.
fn typical_surface_element_size(mesh: &Mesh) -> f64 {
    let mut l: Vec<f64> = mesh
        .boundary_faces()
        .iter()
        .map(|f| {
            let (a, b) = (mesh.nodes[f.nodes[0] as usize], mesh.nodes[f.nodes[1] as usize]);
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        })
        .collect();
    if l.is_empty() {
        return 0.0;
    }
    let mid = l.len() / 2;
    *l.select_nth_unstable_by(mid, f64::total_cmp).1
}

/// Quadratic failure index FI (safety factor = 1/√FI) with equal tension and
/// compression strengths X (plane) and Z (axis), shear strengths X/√3 and Z/√3.
/// For X = Z this is exactly (σ_vM / X)².
pub fn failure_index(s: &[f64; 6], zone: &Zone) -> f64 {
    let (x, z) = (zone.strength_plane, zone.strength_axis);
    if !x.is_finite() {
        return 0.0;
    }
    let l = match zone.axis {
        Some(a) => rotate_stress(&frame_from_axis(a), s),
        None => *s,
    };
    let [s1, s2, s3, t12, t23, t31] = l;
    (s1 * s1 + s2 * s2 - s1 * s2 + 3.0 * t12 * t12) / (x * x)
        + (s3 * s3 - s3 * (s1 + s2) * (z / x)) / (z * z)
        + 3.0 * (t23 * t23 + t31 * t31) / (z * z)
}

/// Interlayer (delamination) index: tension across layers and interlayer shear, vs Z strength.
pub fn interlayer_index(s: &[f64; 6], zone: &Zone) -> Option<f64> {
    let a = zone.axis?;
    let l = rotate_stress(&frame_from_axis(a), s);
    let z = zone.strength_axis;
    let tension = l[2].max(0.0) / z;
    let shear2 = 3.0 * (l[4] * l[4] + l[5] * l[5]) / (z * z);
    Some((tension * tension + shear2).sqrt())
}

/// Per-node minimum safety factors over adjacent elements: (strength, interlayer).
/// Each element's stress is checked against its own zone's strength, using stresses
/// recovered within that zone (never averaged across a stiffness jump).
pub fn nodal_safety(
    mesh: &Mesh,
    model: &ProcessModel,
    u: &[f64],
    averaged: &[[f64; 6]],
) -> (Vec<f64>, Option<Vec<f64>>) {
    let zoned = (model.zones.len() > 1).then(|| sv_fem::error::zone_nodal_stress(mesh, &model.field, u));
    // Note: `model.field` must carry the same thermal strain as the solve.
    let n = mesh.nodes.len();
    let mut sf = vec![f64::INFINITY; n];
    let fdm = model.zones.iter().any(|z| z.axis.is_some());
    let mut il = vec![f64::INFINITY; n];
    for (e, t) in mesh.tets.iter().enumerate() {
        let zi = model.field.of_element[e] as usize;
        let zone = &model.zones[zi];
        let stress = zoned.as_ref().map_or(averaged, |z| &z[zi][..]);
        for &node in t {
            let s = &stress[node as usize];
            let fi = failure_index(s, zone);
            let v = if fi > 0.0 { 1.0 / fi.sqrt() } else { f64::INFINITY };
            let k = node as usize;
            sf[k] = sf[k].min(v);
            if let Some(d) = interlayer_index(s, zone) {
                il[k] = il[k].min(if d > 0.0 { 1.0 / d } else { f64::INFINITY });
            }
        }
    }
    (sf, fdm.then_some(il))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sv_fem::material::von_mises;

    fn iso_zone(x: f64) -> Zone {
        Zone {
            name: "z".into(),
            elastic: Elastic::Isotropic(Isotropic::new(1.0, 0.3)),
            strength_plane: x,
            strength_axis: x,
            axis: None,
            elements: 0,
        }
    }

    #[test]
    fn isotropic_failure_index_is_von_mises() {
        let s = [30.0, -12.0, 7.0, 5.0, -3.0, 9.0];
        let fi = failure_index(&s, &iso_zone(100.0));
        assert!((fi.sqrt() - von_mises(&s) / 100.0).abs() < 1e-12);
    }

    #[test]
    fn uniaxial_along_build_direction_uses_z_strength() {
        let mut z = iso_zone(50.0);
        z.strength_axis = 25.0;
        z.axis = Some([0.0, 0.0, 1.0]);
        let fi = failure_index(&[0.0, 0.0, 25.0, 0.0, 0.0, 0.0], &z);
        assert!((fi - 1.0).abs() < 1e-12);
        let fi_plane = failure_index(&[50.0, 0.0, 0.0, 0.0, 0.0, 0.0], &z);
        assert!((fi_plane - 1.0).abs() < 1e-12);
        assert!((interlayer_index(&[0.0, 0.0, 25.0, 0.0, 0.0, 0.0], &z).unwrap() - 1.0).abs() < 1e-12);
        // Compression across layers does not delaminate.
        assert_eq!(interlayer_index(&[0.0, 0.0, -25.0, 0.0, 0.0, 0.0], &z).unwrap(), 0.0);
    }

    #[test]
    fn skins_and_perimeters_follow_the_build_direction() {
        let mesh = sv_mesh::to_tet10(&sv_mesh::box_tet4([20.0, 20.0, 10.0], [16, 16, 24]));
        let spec = ProcessSpec { kind: ProcessKind::Fdm, infill_density: 0.15, ..Default::default() };
        let shell = Shell::of(&spec).unwrap();
        assert_eq!(shell, Shell { perimeter: 2.0 * 0.42, top: 5.0 * 0.2, bottom: 3.0 * 0.2 });
        let wall = wall_elements(&mesh, [0.0, 0.0, 1.0], &shell);
        let c = mesh.element_centroids();
        let (mut top_only, mut bottom_gap) = (0, 0);
        for (p, &w) in c.iter().zip(&wall) {
            let side = p[0].min(20.0 - p[0]).min(p[1]).min(20.0 - p[1]);
            let expect = side <= shell.perimeter || 10.0 - p[2] <= shell.top || p[2] <= shell.bottom;
            assert_eq!(w, expect, "centroid {p:?}");
            // Same depth below the top is skin, above the bottom is infill.
            if side > 2.0 {
                let depth = 10.0 - p[2];
                top_only += (depth > 0.6 && depth < 1.0 && w) as usize;
                bottom_gap += (p[2] > 0.6 && p[2] < 1.0 && !w) as usize;
            }
        }
        assert!(top_only > 0 && bottom_gap > 0);
        // Build along X: the x faces become skins (1.0 / 0.6 mm), z faces perimeters.
        let wall_x = wall_elements(&mesh, [1.0, 0.0, 0.0], &shell);
        for (p, &w) in c.iter().zip(&wall_x) {
            let side = p[1].min(20.0 - p[1]).min(p[2]).min(10.0 - p[2]);
            let expect = side <= shell.perimeter || 20.0 - p[0] <= shell.top || p[0] <= shell.bottom;
            assert_eq!(w, expect, "centroid {p:?}");
        }
        // Legacy wall_thickness overrides only the perimeters.
        let legacy = ProcessSpec { wall_thickness: Some(1.6), ..spec };
        assert_eq!(Shell::of(&legacy).unwrap().perimeter, 1.6);
    }

    #[test]
    fn infill_patterns_resolve_and_scale() {
        for p in INFILL_PATTERNS {
            assert_eq!(infill_pattern(p.id).unwrap().id, p.id);
            for a in p.aliases {
                assert_eq!(infill_pattern(a).unwrap().id, p.id, "{a}");
            }
            // Never stiffer than solid, monotone in density.
            for rho in [0.1, 0.5, 0.99] {
                assert!(p.in_plane_factor * f64::powf(rho, p.stiffness_exponent) <= 1.0);
                assert!(p.z_factor * f64::powf(rho, p.z_stiffness_exponent) <= 1.0);
            }
        }
        for name in [
            "gyroid",
            "grid",
            "rectilinear",
            "lines",
            "cubic",
            "adaptivecubic",
            "Adaptive Cubic",
            "triangles",
            "honeycomb",
            "3dhoneycomb",
            "crosshatch",
            "lightning",
        ] {
            assert!(infill_pattern(name).is_some(), "{name}");
        }
        assert!(infill_pattern("hilbertcurve").is_none());
        assert!((infill_cell("rectilinear", 0.2, 0.42) - 2.1).abs() < 1e-12);
        assert!((infill_cell("grid", 0.2, 0.42) - 4.2).abs() < 1e-12);
        assert!((infill_cell("cubic", 0.15, 0.45) - 9.0).abs() < 1e-12);
        assert_eq!(infill_cell("nonsense", 0.2, 0.42), infill_cell("gyroid", 0.2, 0.42));
        // Honeycomb prisms are far stiffer along Z than in plane; lightning is ~zero.
        let h = infill_pattern("honeycomb").unwrap();
        assert!(
            h.z_factor * 0.2f64.powf(h.z_stiffness_exponent)
                > 5.0 * h.in_plane_factor * 0.2f64.powf(h.stiffness_exponent)
        );
        let l = infill_pattern("lightning").unwrap();
        assert!(l.in_plane_factor * 0.15 < 0.01);
    }

    #[test]
    fn old_process_toml_still_loads() {
        let old: ProcessSpec = toml::from_str(
            "type = \"fdm\"\ninfill_density = 0.2\ninfill_pattern = \"gyroid\"\nwall_thickness = 1.6\nlayer_height = 0.2\n",
        )
        .unwrap();
        assert_eq!(old.wall_thickness, Some(1.6));
        assert_eq!(old.perimeter_thickness(), 1.6);
        assert_eq!((old.wall_loops, old.top_layers, old.bottom_layers, old.line_width), (2, 5, 3, 0.42));
        // New files without wall_thickness do not write it.
        let mut new = ProcessSpec { kind: ProcessKind::Fdm, ..Default::default() };
        new.apply_printer(crate::printers::find("prusa-mk4s").unwrap());
        let text = toml::to_string(&new).unwrap();
        assert!(!text.contains("wall_thickness"), "{text}");
        let back: ProcessSpec = toml::from_str(&text).unwrap();
        assert_eq!(back.printer.as_deref(), Some("prusa-mk4s"));
        assert_eq!((back.line_width, back.bottom_layers, back.infill_pattern.as_str()), (0.45, 3, "grid"));
        assert!((back.perimeter_thickness() - 0.9).abs() < 1e-12);
    }
}

/// Which criterion governs a failure load.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureMode {
    /// Material strength reached (yield for metals, tensile strength for polymers).
    Strength,
    /// FDM layers separate.
    Delamination,
}

/// Smallest multiplier m ≥ 0 such that the stress from `u_const + m·u_unit` reaches a failure
/// criterion anywhere, with strengths scaled by `strength_scale` (e.g. UTS/yield).
/// Returns (m, node, mode), or `None` if no criterion is reached for m ≤ `max_m`.
pub fn critical_multiplier(
    mesh: &Mesh,
    model: &ProcessModel,
    u_unit: &[f64],
    u_const: Option<&[f64]>,
    strength_scale: f64,
    max_m: f64,
) -> Option<(f64, usize, FailureMode)> {
    let zs1 = sv_fem::error::zone_nodal_stress(mesh, &model.field, u_unit);
    let zsg = u_const.map(|u| sv_fem::error::zone_nodal_stress(mesh, &model.field, u));
    let zones: Vec<Zone> = model
        .zones
        .iter()
        .map(|z| Zone {
            strength_plane: z.strength_plane * strength_scale,
            strength_axis: z.strength_axis * strength_scale,
            ..z.clone()
        })
        .collect();
    // Node × zone pairs actually used by elements.
    let mut pairs: Vec<(u32, u16)> = mesh
        .tets
        .iter()
        .enumerate()
        .flat_map(|(e, t)| {
            let z = model.field.of_element[e];
            t.iter().map(move |&n| (n, z))
        })
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    // Strength is judged away from rigid supports (see `exclude_rigid_supports`).
    pairs.retain(|&(n, _)| model.is_judged(n as usize));
    let worst = |m: f64, s1: &[f64; 6], sg: Option<&[f64; 6]>, zone: &Zone| -> (f64, FailureMode) {
        let s: [f64; 6] = std::array::from_fn(|k| sg.map_or(0.0, |g| g[k]) + m * s1[k]);
        let fi = failure_index(&s, zone).max(0.0).sqrt();
        let il = interlayer_index(&s, zone).unwrap_or(0.0);
        if il > fi { (il, FailureMode::Delamination) } else { (fi, FailureMode::Strength) }
    };
    let results: Vec<(f64, usize, FailureMode)> = pairs
        .par_iter()
        .filter_map(|&(n, z)| {
            let zone = &zones[z as usize];
            let s1 = &zs1[z as usize][n as usize];
            let sg = zsg.as_ref().map(|g| &g[z as usize][n as usize]);
            if worst(0.0, s1, sg, zone).0 >= 1.0 {
                return Some((0.0, n as usize, worst(0.0, s1, sg, zone).1));
            }
            if worst(max_m, s1, sg, zone).0 < 1.0 {
                return None;
            }
            // Index is convex in m along the load path: bisection is safe.
            let (mut lo, mut hi) = (0.0, max_m);
            for _ in 0..60 {
                let mid = 0.5 * (lo + hi);
                if worst(mid, s1, sg, zone).0 >= 1.0 { hi = mid } else { lo = mid }
            }
            Some((hi, n as usize, worst(hi, s1, sg, zone).1))
        })
        .collect();
    results.into_iter().min_by(|a, b| a.0.total_cmp(&b.0))
}

/// Utilisation of the state `u` against the failure criteria (1 = failure), with strengths
/// scaled by `strength_scale`: per node (the worst zone at the node) and the peak.
pub fn utilisation(
    mesh: &Mesh,
    model: &ProcessModel,
    u: &[f64],
    strength_scale: f64,
) -> (Vec<f32>, f64, usize, FailureMode) {
    let zs = sv_fem::error::zone_nodal_stress(mesh, &model.field, u);
    let mut out = vec![0.0f32; mesh.nodes.len()];
    let mut peak = (0.0, 0, FailureMode::Strength);
    for (e, t) in mesh.tets.iter().enumerate() {
        let zi = model.field.of_element[e] as usize;
        let z = &model.zones[zi];
        let zone = Zone {
            strength_plane: z.strength_plane * strength_scale,
            strength_axis: z.strength_axis * strength_scale,
            ..z.clone()
        };
        for &n in t {
            let s = &zs[zi][n as usize];
            let fi = failure_index(s, &zone).max(0.0).sqrt();
            let il = interlayer_index(s, &zone).unwrap_or(0.0);
            let (v, mode) = if il > fi { (il, FailureMode::Delamination) } else { (fi, FailureMode::Strength) };
            let k = n as usize;
            if v as f32 > out[k] {
                out[k] = v as f32;
            }
            if v > peak.0 && model.is_judged(k) {
                peak = (v, k, mode);
            }
        }
    }
    (out, peak.0, peak.1, peak.2)
}
