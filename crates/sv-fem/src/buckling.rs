//! Linear (eigenvalue) buckling: (K + λ K_G) φ = 0.
//!
//! K_G is the geometric (stress) stiffness of the prestress from a linear
//! static solve. Solved as K_G φ = ν K φ with LOBPCG (K is SPD, K_G indefinite);
//! buckling load factors are λ = −1/ν for the most negative ν. A factor of 3
//! means the loads can be tripled before the structure buckles.

use crate::amg::{AmgOptions, build_elasticity_amg};
use crate::assembly::{Coloring, Csr, NodeGraph, SharedMut, assemble_stiffness};
use crate::bc::{Dirichlet, apply_dirichlet};
use crate::material::MaterialField;
use crate::modal::lobpcg;
use crate::{AssemblyError, tet10};
use rayon::prelude::*;
use serde::Serialize;
use sv_mesh::Mesh;

/// Geometric stiffness K_G = ∫ Gᵀ S G dV from element displacements `u`
/// (with an optional per-node temperature change and thermal expansion per zone).
pub fn geometric_stiffness(
    mesh: &Mesh,
    materials: &MaterialField,
    u: &[f64],
    graph: &NodeGraph,
    coloring: &Coloring,
) -> Csr {
    let mut kg = graph.csr_pattern();
    let vals = SharedMut::new(&mut kg.vals);
    let row_ptr = &kg.row_ptr;
    coloring.for_each(|e| {
        let t = &mesh.tets[e];
        let x = mesh.element_coords(e);
        let mut ue = [0.0; 30];
        for (a, &n) in t.iter().enumerate() {
            ue[3 * a..3 * a + 3].copy_from_slice(&u[3 * n as usize..3 * n as usize + 3]);
        }
        let mut kge = [[0.0; 10]; 10];
        for (p, w) in tet10::GAUSS4 {
            let (g, det) = tet10::gradients(&x, p);
            let s = materials.stress_at(t, e, &x, &ue, p);
            // Symmetric stress tensor from Voigt (xx, yy, zz, xy, yz, zx).
            let st = [[s[0], s[3], s[5]], [s[3], s[1], s[4]], [s[5], s[4], s[2]]];
            for a in 0..10 {
                for b in 0..10 {
                    let mut v = 0.0;
                    for j in 0..3 {
                        for k in 0..3 {
                            v += g[a][j] * st[j][k] * g[b][k];
                        }
                    }
                    kge[a][b] += v * w * det;
                }
            }
        }
        for a in 0..10 {
            let ga = t[a] as usize;
            let adj = &graph.adj[ga];
            for b in 0..10 {
                let p = adj.binary_search(&t[b]).expect("pattern");
                for i in 0..3 {
                    // SAFETY: rows of node `ga`; colouring keeps elements of one colour disjoint.
                    unsafe { *vals.get(row_ptr[3 * ga + i] + 3 * p + i) += kge[a][b] };
                }
            }
        }
    });
    kg
}

fn constrain_zero(m: &mut Csr, fixed: &[bool]) {
    let vals = SharedMut::new(&mut m.vals);
    let (row_ptr, cols) = (&m.row_ptr, &m.cols);
    (0..m.nrows).into_par_iter().for_each(|r| {
        for k in row_ptr[r]..row_ptr[r + 1] {
            if fixed[r] || fixed[cols[k] as usize] {
                // SAFETY: each task writes only row r.
                unsafe { *vals.get(k) = 0.0 };
            }
        }
    });
}

#[derive(Clone, Debug, Serialize)]
pub struct BucklingStats {
    pub iterations: usize,
    pub residuals: Vec<f64>,
    pub solve_s: f64,
}

pub struct BucklingSolution {
    /// Buckling load factors (multiples of the applied loads), ascending. Empty if
    /// nothing is in compression enough to buckle.
    pub factors: Vec<f64>,
    /// Mode shapes, largest nodal displacement scaled to 1.
    pub modes: Vec<Vec<f64>>,
    pub stats: BucklingStats,
}

/// Buckling of the prestress state `u` (from a linear static solve with the same constraints).
pub fn solve_buckling(
    mesh: &Mesh,
    materials: &MaterialField,
    bc: &Dirichlet,
    u: &[f64],
    count: usize,
    amg: &AmgOptions,
) -> Result<BucklingSolution, AssemblyError> {
    solve_buckling_tol(mesh, materials, bc, u, count, amg, 1e-6)
}

/// As [`solve_buckling`] with an explicit eigen-residual tolerance (1e-3 is plenty for
/// engineering estimates and several times faster).
pub fn solve_buckling_tol(
    mesh: &Mesh,
    materials: &MaterialField,
    bc: &Dirichlet,
    u: &[f64],
    count: usize,
    amg: &AmgOptions,
    tol: f64,
) -> Result<BucklingSolution, AssemblyError> {
    let t0 = std::time::Instant::now();
    let graph = NodeGraph::build(mesh);
    let coloring = Coloring::build(mesh);
    let mut k = assemble_stiffness(mesh, materials, &graph, &coloring)?;
    let mut homogeneous = bc.clone();
    for v in homogeneous.value.iter_mut().flatten() {
        *v = 0.0;
    }
    let mut dummy = vec![0.0; k.nrows];
    apply_dirichlet(&mut k, &mut dummy, &homogeneous);
    let fixed: Vec<bool> = homogeneous.value.iter().map(Option::is_some).collect();
    let mut kg = geometric_stiffness(mesh, materials, u, &graph, &coloring);
    constrain_zero(&mut kg, &fixed);
    let mut pre = build_elasticity_amg(&k, &mesh.nodes, amg);
    // Ask for a few extra pairs: positive ν (tension-stiffened modes) are discarded.
    let (nu, x, iterations, residuals) = lobpcg(&kg, &k, &mut pre, count + 2, tol, 400);
    let mut pairs: Vec<(f64, &Vec<f64>, f64)> = nu
        .iter()
        .zip(&x)
        .zip(&residuals)
        .filter(|((v, _), _)| **v < 0.0)
        .map(|((v, m), r)| (-1.0 / v, m, *r))
        .collect();
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    pairs.truncate(count);
    let modes = pairs
        .iter()
        .map(|(_, v, _)| {
            let umax =
                v.chunks(3).map(|c| (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt()).fold(0.0, f64::max).max(1e-300);
            v.iter().map(|a| a / umax).collect()
        })
        .collect();
    Ok(BucklingSolution {
        factors: pairs.iter().map(|p| p.0).collect(),
        stats: BucklingStats {
            iterations,
            residuals: pairs.iter().map(|p| p.2).collect(),
            solve_s: t0.elapsed().as_secs_f64(),
        },
        modes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::{Elastic, Isotropic};

    /// Clamped-free column under end compression: P_cr = π²EI / (4L²).
    #[test]
    fn euler_column() {
        let (l, b, e) = (200.0, 10.0, 210_000.0);
        let mesh = sv_mesh::to_tet10(&sv_mesh::box_tet4([l, b, b], [40, 2, 2]));
        let mat = MaterialField::uniform(Elastic::Isotropic(Isotropic::new(e, 0.3)), mesh.tets.len());
        let mut bc = Dirichlet::new(3 * mesh.nodes.len());
        for (n, p) in mesh.nodes.iter().enumerate() {
            if p[0] == 0.0 {
                bc.fix_node(n, [0.0; 3]);
            }
        }
        let faces: Vec<_> = mesh
            .boundary_faces()
            .into_iter()
            .filter(|f| f.nodes.iter().all(|&n| mesh.nodes[n as usize][0] == l))
            .collect();
        let p = 1000.0;
        let mut load = vec![0.0; 3 * mesh.nodes.len()];
        crate::bc::add_total_force(&mesh, &faces, [-p, 0.0, 0.0], &mut load);
        let stat = crate::solve_linear_static(&mesh, &Isotropic::new(e, 0.3), &bc, &load, &Default::default()).unwrap();
        let sol = solve_buckling(&mesh, &mat, &bc, &stat.displacement, 2, &Default::default()).unwrap();
        let i = b.powi(4) / 12.0;
        let pcr = std::f64::consts::PI.powi(2) * e * i / (4.0 * l * l);
        let f = sol.factors[0] * p;
        assert!((f - pcr).abs() < 0.03 * pcr, "buckling load {f} vs Euler {pcr} (factors {:?})", sol.factors);
        // Square section: two equal modes.
        assert!((sol.factors[1] - sol.factors[0]).abs() < 0.01 * sol.factors[0]);
    }
}
