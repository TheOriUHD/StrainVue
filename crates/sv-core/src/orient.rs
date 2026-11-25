//! FDM print-orientation search (PLAN.md §5): solve the same part for candidate
//! build directions and rank them by structural safety and support needs.

use crate::study::{ProcessKind, Study};
use anyhow::{Result, bail};
use rayon::prelude::*;
use serde::Serialize;
use sv_mesh::Mesh;

#[derive(Clone, Debug, Serialize)]
pub struct Candidate {
    pub build_direction: [f64; 3],
    pub label: String,
    /// min(strength safety, interlayer safety).
    pub governing_safety: f64,
    pub strength_safety: f64,
    pub interlayer_safety: f64,
    /// Downward-facing area steeper than the overhang limit, excluding the bed contact face (mm²).
    pub overhang_area: f64,
    pub max_displacement: f64,
}

/// Axis, face-diagonal and body-diagonal directions (sign does not matter for
/// a transversely isotropic material, but it does for overhangs, so both signs of
/// the principal axes are tried).
pub fn candidate_directions() -> Vec<([f64; 3], String)> {
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let t = 1.0 / 3f64.sqrt();
    vec![
        ([0.0, 0.0, 1.0], "+Z".into()),
        ([0.0, 0.0, -1.0], "-Z".into()),
        ([1.0, 0.0, 0.0], "+X".into()),
        ([-1.0, 0.0, 0.0], "-X".into()),
        ([0.0, 1.0, 0.0], "+Y".into()),
        ([0.0, -1.0, 0.0], "-Y".into()),
        ([s, 0.0, s], "+X+Z".into()),
        ([-s, 0.0, s], "-X+Z".into()),
        ([0.0, s, s], "+Y+Z".into()),
        ([0.0, -s, s], "-Y+Z".into()),
        ([s, s, 0.0], "+X+Y".into()),
        ([s, -s, 0.0], "+X-Y".into()),
        ([t, t, t], "+X+Y+Z".into()),
    ]
}

/// Area of downward-facing surface steeper than `overhang_deg` from vertical,
/// excluding faces lying on the build plate.
pub fn overhang_area(mesh: &Mesh, dir: [f64; 3], overhang_deg: f64) -> f64 {
    let faces = mesh.boundary_faces();
    let height = |p: [f64; 3]| p[0] * dir[0] + p[1] * dir[1] + p[2] * dir[2];
    let bed = mesh.nodes.iter().map(|&p| height(p)).fold(f64::INFINITY, f64::min);
    let (lo, hi) = mesh.bbox();
    let tol = 1e-4 * ((0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>()).sqrt();
    let limit = overhang_deg.to_radians().sin(); // outward normal · up < −sin(angle from vertical)
    faces
        .iter()
        .map(|f| {
            let p = [0, 1, 2].map(|i| mesh.nodes[f.nodes[i] as usize]);
            let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
            let v = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let area2 = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if area2 == 0.0 {
                return 0.0;
            }
            let up = (n[0] * dir[0] + n[1] * dir[1] + n[2] * dir[2]) / area2;
            let on_bed = p.iter().all(|&q| (height(q) - bed).abs() < tol);
            if up < -limit && !on_bed { 0.5 * area2 } else { 0.0 }
        })
        .sum()
}

/// Evaluate all candidate orientations; best (highest governing safety) first.
pub fn search(study: &Study, mesh: &Mesh) -> Result<Vec<Candidate>> {
    match &study.process {
        Some(p) if p.kind == ProcessKind::Fdm => {}
        _ => bail!("orientation search needs [process] type = \"fdm\""),
    }
    // Directions are solved one after another (each solve already uses every core).
    let mut out = Vec::new();
    for (dir, label) in candidate_directions() {
        let mut s = study.clone();
        s.process.as_mut().unwrap().build_direction = dir;
        let run = crate::run_static_with_mesh(&s, mesh.clone())?;
        let r = &run.summary.results;
        let sf = r.min_safety_factor.as_ref().map_or(f64::INFINITY, |e| e.value);
        let il = r.min_interlayer_safety.as_ref().map_or(f64::INFINITY, |e| e.value);
        out.push(Candidate {
            build_direction: dir,
            label,
            governing_safety: sf.min(il),
            strength_safety: sf,
            interlayer_safety: il,
            overhang_area: 0.0,
            max_displacement: r.max_displacement.value,
        });
    }
    out.par_iter_mut().for_each(|c| c.overhang_area = overhang_area(mesh, c.build_direction, 45.0));
    out.sort_by(|a, b| {
        b.governing_safety.total_cmp(&a.governing_safety).then(a.overhang_area.total_cmp(&b.overhang_area))
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_has_no_overhang_and_bridge_does() {
        let cube = sv_mesh::to_tet10(&sv_mesh::box_tet4([10.0, 10.0, 10.0], [2, 2, 2]));
        assert!(overhang_area(&cube, [0.0, 0.0, 1.0], 45.0) < 1e-9);
        // An upside-down "table": a slab on a narrower leg overhangs.
        let m = sv_mesh::mapped_tet10([4, 4, 4], |q| {
            let z = 10.0 * q[2];
            let half = if z > 5.0 { 10.0 } else { 3.0 };
            [half * (2.0 * q[0] - 1.0), half * (2.0 * q[1] - 1.0), z]
        });
        assert!(overhang_area(&m, [0.0, 0.0, 1.0], 45.0) > 0.0);
    }
}
