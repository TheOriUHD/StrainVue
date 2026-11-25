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
/// Infill homogenisation exponent: E_eff = E·ρ^n (estimate between stretching- and
/// bending-dominated lattices; replace with RVE tables per pattern, PLAN.md §5).
pub const INFILL_EXPONENT: f64 = 1.5;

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
            let law = |scale: f64| {
                let (ep, ez) = (scale * mat.youngs, scale * ez);
                Elastic::TransverselyIsotropic(TransverselyIsotropic {
                    e_plane: ep,
                    e_axis: ez,
                    nu_plane: nu,
                    // Keeps the compliance symmetric: ν_zp / E_z = ν / E_p.
                    nu_axis_plane: nu * ez / ep,
                    g_axis: ez / (2.0 * (1.0 + nu)),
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
                        elastic: law(1.0),
                        strength_plane: sxy,
                        strength_axis: sz,
                        axis: Some(axis),
                        elements: ne,
                    }],
                    vec![0u16; ne],
                )
            } else {
                let t = spec.wall_thickness;
                if t < 0.0 {
                    bail!("process.wall_thickness must be ≥ 0");
                }
                let dist = mesh.distance_to_boundary(&mesh.element_centroids());
                let of: Vec<u16> = dist.iter().map(|&d| if d <= t { 0 } else { 1 }).collect();
                let walls = of.iter().filter(|&&z| z == 0).count();
                let f = rho.powf(INFILL_EXPONENT);
                notes.push(format!(
                    "{} infill at {:.0}%: core stiffness and strength × {:.3} (ρ^{INFILL_EXPONENT}, estimate)",
                    spec.infill_pattern,
                    100.0 * rho,
                    f
                ));
                if walls == ne {
                    notes.push("wall thickness covers the whole part: modelled as solid".into());
                }
                let h = typical_surface_element_size(mesh);
                if h > 1.5 * t {
                    notes.push(format!(
                        "WARNING: surface elements (~{h:.1} mm) are coarser than the {t} mm walls, so the wall/infill split is \
                         approximate; set mesh.size to about {t} mm for printed parts"
                    ));
                }
                (
                    vec![
                        Zone {
                            name: "walls (perimeters, top/bottom)".into(),
                            elastic: law(1.0),
                            strength_plane: sxy,
                            strength_axis: sz,
                            axis: Some(axis),
                            elements: walls,
                        },
                        Zone {
                            name: format!("infill {}", spec.infill_pattern),
                            elastic: law(f),
                            strength_plane: sxy * f,
                            strength_axis: sz * f,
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
    Ok(ProcessModel { process: spec.kind, zones, field, notes })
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
            if v > peak.0 {
                peak = (v, k, mode);
            }
        }
    }
    (out, peak.0, peak.1, peak.2)
}
