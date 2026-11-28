//! StrainVue finite element core (CPU reference path).
//!
//! Phase 0 scope: linear elastic statics on TET10 meshes, deterministic
//! parallel assembly on all CPU cores, Jacobi-PCG in FP64, nodal stress
//! recovery and reaction forces.

pub mod amg;
pub mod assembly;
pub mod bc;
pub mod buckling;
pub mod error;
pub mod material;
pub mod modal;
pub mod monitor;
pub mod solver;
pub mod sparse;
pub mod system;
pub mod tet10;
pub mod thermal;

use assembly::{Coloring, NodeGraph, SharedMut};
use bc::Dirichlet;
use material::{Elastic, Isotropic, MaterialField, von_mises};
use serde::Serialize;
use solver::{PcgOptions, SolveStats};

/// Linear solver choice for the accurate (FP64) path.
#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// PCG preconditioned by smoothed-aggregation AMG (default).
    #[default]
    Amg,
    /// PCG preconditioned by the diagonal; slow, kept as a reference.
    Jacobi,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SolverOptions {
    pub method: Method,
    pub pcg: PcgOptions,
    pub amg: amg::AmgOptions,
}
use std::time::Instant;
use sv_mesh::Mesh;

pub use assembly::AssemblyError;

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Timings {
    pub setup_s: f64,
    pub assembly_s: f64,
    pub preconditioner_s: f64,
    pub boundary_conditions_s: f64,
    pub solve_s: f64,
    pub post_s: f64,
}

impl Timings {
    pub fn total_s(&self) -> f64 {
        self.setup_s + self.assembly_s + self.preconditioner_s + self.boundary_conditions_s + self.solve_s + self.post_s
    }
}

/// Result of a linear static solve.
pub struct StaticSolution {
    /// Nodal displacements, 3 per node.
    pub displacement: Vec<f64>,
    /// Nodal stresses (element values averaged at nodes), Voigt order.
    pub stress: Vec<[f64; 6]>,
    pub von_mises: Vec<f64>,
    /// Internal minus external force per DOF; nonzero only at constrained DOFs.
    pub reaction: Vec<f64>,
    pub stats: SolveStats,
    pub error: error::ErrorEstimate,
    /// AMG hierarchy (unknowns and nonzeros per level); empty for Jacobi.
    pub amg_levels: Vec<amg::LevelInfo>,
    pub timings: Timings,
    pub ndof: usize,
    pub nnz: usize,
    pub colors: usize,
}

/// Callback that solves K u = rhs for [`solve_linear_static_with`].
pub type LinearSolveFn<'a> = dyn FnMut(&assembly::Csr, &[f64], &mut [f64]) -> LinearSolveReport + 'a;

/// Outcome of the linear solve inside [`solve_linear_static_with`].
pub struct LinearSolveReport {
    pub stats: SolveStats,
    pub amg_levels: Vec<amg::LevelInfo>,
    pub preconditioner_s: f64,
    pub solve_s: f64,
}

/// The default CPU linear solve: PCG with AMG or Jacobi in FP64.
pub fn cpu_linear_solve(
    k: &assembly::Csr,
    rhs: &[f64],
    u: &mut [f64],
    coords: &[[f64; 3]],
    opts: &SolverOptions,
) -> LinearSolveReport {
    match opts.method {
        Method::Jacobi => {
            let t = Instant::now();
            monitor::stage("Solving", None);
            let mut m = solver::Jacobi::new(k);
            let stats = solver::pcg(k, rhs, u, &mut m, &opts.pcg);
            LinearSolveReport {
                stats,
                amg_levels: Vec::new(),
                preconditioner_s: 0.0,
                solve_s: t.elapsed().as_secs_f64(),
            }
        }
        Method::Amg => {
            let t = Instant::now();
            monitor::stage("Building the solver", None);
            let mut m = amg::build_elasticity_amg(k, coords, &opts.amg);
            let preconditioner_s = t.elapsed().as_secs_f64();
            let t = Instant::now();
            monitor::stage("Solving", None);
            let stats = solver::pcg(k, rhs, u, &mut m, &opts.pcg);
            LinearSolveReport {
                stats,
                amg_levels: m.info.clone(),
                preconditioner_s,
                solve_s: t.elapsed().as_secs_f64(),
            }
        }
    }
}

/// Solve K u = f with prescribed displacements on the CPU.
pub fn solve_linear_static(
    mesh: &Mesh,
    material: &Isotropic,
    bc: &Dirichlet,
    load: &[f64],
    opts: &SolverOptions,
) -> Result<StaticSolution, AssemblyError> {
    let field = MaterialField::uniform(Elastic::Isotropic(*material), mesh.tets.len());
    solve_linear_static_with(mesh, &field, bc, load, &mut |k, rhs, u| cpu_linear_solve(k, rhs, u, &mesh.nodes, opts))
}

/// Solve K u = f with a caller-supplied linear solver (e.g. a GPU backend).
/// `u` arrives holding the prescribed values and zeros elsewhere.
pub fn solve_linear_static_with(
    mesh: &Mesh,
    materials: &MaterialField,
    bc: &Dirichlet,
    load: &[f64],
    linear_solve: &mut LinearSolveFn<'_>,
) -> Result<StaticSolution, AssemblyError> {
    let ndof = 3 * mesh.nodes.len();
    assert_eq!(bc.value.len(), ndof);
    assert_eq!(load.len(), ndof);
    assert_eq!(materials.of_element.len(), mesh.tets.len(), "one material zone per element");
    let mut timings = Timings::default();

    let t = Instant::now();
    monitor::stage("Assembling the equations", None);
    let graph = NodeGraph::build(mesh);
    let coloring = Coloring::build(mesh);
    timings.setup_s = t.elapsed().as_secs_f64();

    let t = Instant::now();
    let mut k = assembly::assemble_stiffness(mesh, materials, &graph, &coloring)?;
    timings.assembly_s = t.elapsed().as_secs_f64();

    let t = Instant::now();
    let mut rhs = load.to_vec();
    materials.add_thermal_load(mesh, &mut rhs);
    bc::apply_dirichlet(&mut k, &mut rhs, bc);
    let mut u: Vec<f64> = bc.value.iter().map(|v| v.unwrap_or(0.0)).collect();
    timings.boundary_conditions_s = t.elapsed().as_secs_f64();

    let nnz = k.nnz();
    let report = linear_solve(&k, &rhs, &mut u);
    timings.preconditioner_s = report.preconditioner_s;
    timings.solve_s = report.solve_s;
    let (stats, amg_levels) = (report.stats, report.amg_levels);
    drop(k);

    let t = Instant::now();
    monitor::stage("Working out stresses", None);
    let stress = nodal_stress(mesh, materials, &u, &coloring);
    let vm = stress.iter().map(von_mises).collect();
    let error = error::zz_estimate(mesh, materials, &u, &stress);
    let mut reaction = internal_force(mesh, materials, &u, &coloring);
    for (i, r) in reaction.iter_mut().enumerate() {
        *r = if bc.value[i].is_some() { *r - load[i] } else { 0.0 };
    }
    timings.post_s = t.elapsed().as_secs_f64();

    Ok(StaticSolution {
        displacement: u,
        stress,
        von_mises: vm,
        reaction,
        stats,
        error,
        amg_levels,
        timings,
        ndof,
        nnz,
        colors: coloring.colors.len(),
    })
}

fn element_displacement(mesh: &Mesh, u: &[f64], e: usize) -> [f64; 30] {
    let mut ue = [0.0; 30];
    for (a, &n) in mesh.tets[e].iter().enumerate() {
        ue[3 * a..3 * a + 3].copy_from_slice(&u[3 * n as usize..3 * n as usize + 3]);
    }
    ue
}

/// Element stresses evaluated at element nodes, averaged over adjacent elements.
pub fn nodal_stress(mesh: &Mesh, materials: &MaterialField, u: &[f64], coloring: &Coloring) -> Vec<[f64; 6]> {
    let mut sum = vec![[0.0; 6]; mesh.nodes.len()];
    let mut count = vec![0u32; mesh.nodes.len()];
    let (s_ptr, c_ptr) = (SharedMut::new(&mut sum), SharedMut::new(&mut count));
    coloring.for_each(|e| {
        let x = mesh.element_coords(e);
        let ue = element_displacement(mesh, u, e);
        for (a, &n) in mesh.tets[e].iter().enumerate() {
            let s = materials.stress_at(&mesh.tets[e], e, &x, &ue, tet10::NODE_NATURAL[a]);
            // SAFETY: elements of one colour share no nodes.
            unsafe {
                let acc = s_ptr.get(n as usize);
                for c in 0..6 {
                    acc[c] += s[c];
                }
                *c_ptr.get(n as usize) += 1;
            }
        }
    });
    sum.iter().zip(&count).map(|(s, &c)| s.map(|v| v / c.max(1) as f64)).collect()
}

/// Assembled internal force vector ∫ Bᵀ σ dV.
pub fn internal_force(mesh: &Mesh, materials: &MaterialField, u: &[f64], coloring: &Coloring) -> Vec<f64> {
    let mut f = vec![0.0; u.len()];
    let fp = SharedMut::new(&mut f);
    coloring.for_each(|e| {
        let x = mesh.element_coords(e);
        let ue = element_displacement(mesh, u, e);
        let mut fe = [0.0; 30];
        for (p, w) in tet10::GAUSS4 {
            let (g, det) = tet10::gradients(&x, p);
            let b = tet10::b_matrix(&g);
            let s = materials.stress_at(&mesh.tets[e], e, &x, &ue, p);
            for c in 0..30 {
                fe[c] += w * det * (0..6).map(|k| b[k][c] * s[k]).sum::<f64>();
            }
        }
        for (a, &n) in mesh.tets[e].iter().enumerate() {
            for c in 0..3 {
                // SAFETY: elements of one colour share no nodes.
                unsafe { *fp.get(3 * n as usize + c) += fe[3 * a + c] };
            }
        }
    });
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use sv_mesh::{box_tet4, to_tet10};

    /// Linear displacement field u = A x + c.
    fn linear_field(p: [f64; 3]) -> [f64; 3] {
        let a = [[1.0e-3, 2.0e-4, -3.0e-4], [-1.0e-4, -5.0e-4, 4.0e-4], [2.5e-4, 1.5e-4, 8.0e-4]];
        let c = [0.01, -0.02, 0.005];
        [0, 1, 2].map(|i| c[i] + (0..3).map(|j| a[i][j] * p[j]).sum::<f64>())
    }

    /// Patch test: prescribe a linear field on the boundary of a distorted mesh;
    /// the interior must reproduce it exactly and the stress must be constant.
    #[test]
    fn patch_test_distorted_mesh() {
        // Distort interior vertices before promotion so elements stay straight-sided
        // (constant Jacobian, so 4-point quadrature is exact).
        let lo = [0.0; 3];
        let hi = [2.0, 1.0, 1.5];
        let on_boundary = |p: &[f64; 3]| (0..3).any(|a| (p[a] - lo[a]).abs() < 1e-12 || (p[a] - hi[a]).abs() < 1e-12);
        let mut m4 = box_tet4(hi, [3, 3, 3]);
        for (i, p) in m4.nodes.iter_mut().enumerate() {
            if !on_boundary(p) {
                let s = (i as f64 * 0.731).sin();
                p[0] += 0.08 * s;
                p[1] += 0.05 * (i as f64 * 1.37).cos();
                p[2] -= 0.06 * s;
            }
        }
        let mesh = to_tet10(&m4);
        let mat = Isotropic::new(70_000.0, 0.33);
        let mut bc = Dirichlet::new(3 * mesh.nodes.len());
        for (n, p) in mesh.nodes.iter().enumerate() {
            if on_boundary(p) {
                bc.fix_node(n, linear_field(*p));
            }
        }
        let load = vec![0.0; 3 * mesh.nodes.len()];
        let opts = SolverOptions { pcg: PcgOptions { rel_tol: 1e-13, max_iter: 10_000 }, ..Default::default() };
        let sol = solve_linear_static(&mesh, &mat, &bc, &load, &opts).unwrap();
        assert!(sol.stats.converged);
        for (n, p) in mesh.nodes.iter().enumerate() {
            let exact = linear_field(*p);
            for c in 0..3 {
                assert!((sol.displacement[3 * n + c] - exact[c]).abs() < 1e-10, "node {n}");
            }
        }
        let s0 = sol.stress[0];
        for s in &sol.stress {
            for c in 0..6 {
                assert!((s[c] - s0[c]).abs() < 1e-6 * s0.iter().map(|v| v.abs()).fold(0.0, f64::max));
            }
        }
    }

    #[test]
    fn assembly_is_deterministic_across_thread_counts() {
        let mesh = to_tet10(&box_tet4([3.0, 1.0, 1.0], [6, 2, 2]));
        let d = MaterialField::uniform(Elastic::Isotropic(Isotropic::new(1000.0, 0.25)), mesh.tets.len());
        let build = |threads| {
            rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                let g = NodeGraph::build(&mesh);
                let c = Coloring::build(&mesh);
                assembly::assemble_stiffness(&mesh, &d, &g, &c).unwrap().vals
            })
        };
        let a = build(1);
        let b = build(8);
        assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()));
    }
}
