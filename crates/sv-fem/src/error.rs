//! Zienkiewicz–Zhu a-posteriori error estimate.
//!
//! The recovered stress σ* is the nodal-averaged field interpolated with the
//! element shape functions. Per element, η² = ∫ (σ* − σₕ)ᵀ S (σ* − σₕ) dV with
//! S the compliance; the global relative error is √(Ση² / (Ση² + ‖u‖²_E)).

use crate::material::MaterialField;
use crate::tet10;
use rayon::prelude::*;
use serde::Serialize;
use sv_mesh::Mesh;

#[derive(Clone, Debug, Serialize)]
pub struct ErrorEstimate {
    /// Global relative energy-norm error estimate (0.05 = 5%).
    pub relative: f64,
    /// Per-element relative contribution η_e / √(Ση² + ‖u‖²_E / n_e), for maps.
    #[serde(skip)]
    pub element: Vec<f64>,
}

/// Nodal stresses recovered per material zone: stress jumps at zone interfaces are real,
/// so averaging across them would be wrong. Returns `[zone][node]`.
pub fn zone_nodal_stress(mesh: &Mesh, materials: &MaterialField, u: &[f64]) -> Vec<Vec<[f64; 6]>> {
    let nz = materials.zones.len();
    let n = mesh.nodes.len();
    let mut sum = vec![vec![[0.0; 6]; n]; nz];
    let mut count = vec![vec![0u32; n]; nz];
    for (e, t) in mesh.tets.iter().enumerate() {
        let z = materials.of_element[e] as usize;
        let x = mesh.element_coords(e);
        let mut ue = [0.0; 30];
        for (a, &node) in t.iter().enumerate() {
            ue[3 * a..3 * a + 3].copy_from_slice(&u[3 * node as usize..3 * node as usize + 3]);
        }
        for (a, &node) in t.iter().enumerate() {
            let s = materials.stress_at(t, e, &x, &ue, tet10::NODE_NATURAL[a]);
            for c in 0..6 {
                sum[z][node as usize][c] += s[c];
            }
            count[z][node as usize] += 1;
        }
    }
    sum.into_iter()
        .zip(count)
        .map(|(s, c)| s.into_iter().zip(c).map(|(v, k)| v.map(|x| x / k.max(1) as f64)).collect())
        .collect()
}

pub fn zz_estimate(mesh: &Mesh, materials: &MaterialField, u: &[f64], nodal_stress: &[[f64; 6]]) -> ErrorEstimate {
    let zoned = (materials.zones.len() > 1).then(|| zone_nodal_stress(mesh, materials, u));
    let per: Vec<(f64, f64)> = (0..mesh.tets.len())
        .into_par_iter()
        .with_min_len(64)
        .map(|e| {
            let t = &mesh.tets[e];
            let compliance = materials.compliance_of(e);
            let x = mesh.element_coords(e);
            let mut ue = [0.0; 30];
            for (a, &n) in t.iter().enumerate() {
                ue[3 * a..3 * a + 3].copy_from_slice(&u[3 * n as usize..3 * n as usize + 3]);
            }
            let (mut eta2, mut energy) = (0.0, 0.0);
            for (p, w) in tet10::GAUSS4 {
                let det = tet10::gradients(&x, p).1;
                let sh = materials.stress_at(t, e, &x, &ue, p);
                let n = tet10::shape(p);
                let mut ss = [0.0; 6];
                let recovered = zoned.as_ref().map_or(nodal_stress, |z| &z[materials.of_element[e] as usize][..]);
                for (a, &node) in t.iter().enumerate() {
                    for c in 0..6 {
                        ss[c] += n[a] * recovered[node as usize][c];
                    }
                }
                let diff: [f64; 6] = std::array::from_fn(|c| ss[c] - sh[c]);
                let q = |v: &[f64; 6]| {
                    (0..6).map(|i| v[i] * (0..6).map(|j| compliance[i][j] * v[j]).sum::<f64>()).sum::<f64>()
                };
                eta2 += w * det * q(&diff);
                energy += w * det * q(&sh);
            }
            (eta2, energy)
        })
        .collect();
    let eta2: f64 = per.iter().map(|p| p.0).sum();
    let energy: f64 = per.iter().map(|p| p.1).sum();
    let denom = (eta2 + energy).max(f64::MIN_POSITIVE);
    let ne = per.len().max(1) as f64;
    ErrorEstimate {
        relative: (eta2 / denom).sqrt(),
        element: per.iter().map(|p| (p.0 / (denom / ne)).sqrt()).collect(),
    }
}
