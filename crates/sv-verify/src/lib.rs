//! Verification cases: StrainVue results checked against closed-form solutions.
//!
//! Each case returns a [`CaseReport`] with every check's computed value,
//! reference value, relative error and tolerance, so the CLI and CI can
//! show exactly how close the solver is.

use serde::Serialize;
use sv_fem::bc::{self, Dirichlet};
use sv_fem::material::Isotropic;
use sv_fem::solver::{PcgOptions, SolveStats};
use sv_fem::{StaticSolution, Timings};
use sv_mesh::{Mesh, box_tet4, to_tet10};

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub name: String,
    pub unit: &'static str,
    pub computed: f64,
    pub reference: f64,
    pub rel_error: f64,
    pub tolerance: f64,
    pub pass: bool,
}

impl Check {
    fn new(name: &str, unit: &'static str, computed: f64, reference: f64, tolerance: f64) -> Self {
        let rel_error = (computed - reference).abs() / reference.abs();
        Self { name: name.into(), unit, computed, reference, rel_error, tolerance, pass: rel_error <= tolerance }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MeshStats {
    pub element_type: &'static str,
    pub nodes: usize,
    pub elements: usize,
    pub dofs: usize,
    pub nonzeros: usize,
    pub element_colors: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct CaseReport {
    pub case: &'static str,
    pub description: String,
    pub reference: &'static str,
    pub mesh: MeshStats,
    pub threads: usize,
    pub solver: SolveStats,
    pub timings: Timings,
    pub checks: Vec<Check>,
    pub pass: bool,
}

/// End-loaded cantilever: clamped at x = 0, total shear force `load` (along −z
/// when negative) spread uniformly over the free end face at x = L.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Cantilever {
    /// Length along x (mm).
    pub length: f64,
    /// Width along y (mm).
    pub width: f64,
    /// Height along z (mm).
    pub height: f64,
    /// Young's modulus (MPa).
    pub youngs: f64,
    pub poisson: f64,
    /// Total end force in z (N).
    pub load: f64,
    /// Cells along x, y, z (each cell = 6 TET10 elements).
    pub cells: [usize; 3],
}

impl Default for Cantilever {
    fn default() -> Self {
        // Steel bar 100 x 10 x 10 mm, 100 N tip load.
        Self { length: 100.0, width: 10.0, height: 10.0, youngs: 210_000.0, poisson: 0.3, load: -100.0, cells: [40, 4, 4] }
    }
}

impl Cantilever {
    pub fn second_moment(&self) -> f64 {
        self.width * self.height.powi(3) / 12.0
    }

    /// Timoshenko tip deflection: bending PL³/3EI plus shear PL/κGA, with
    /// Cowper's shear coefficient κ = 10(1+ν)/(12+11ν) for a rectangle.
    pub fn reference_tip_deflection(&self) -> f64 {
        let (p, l, e, nu) = (self.load, self.length, self.youngs, self.poisson);
        let g = e / (2.0 * (1.0 + nu));
        let kappa = 10.0 * (1.0 + nu) / (12.0 + 11.0 * nu);
        p * l.powi(3) / (3.0 * e * self.second_moment()) + p * l / (kappa * g * self.width * self.height)
    }

    /// Bending stress σxx = M·c/I on the top fibre at mid-span (positive = tension).
    pub fn reference_midspan_top_stress(&self) -> f64 {
        let moment = -self.load * (self.length / 2.0);
        moment * (self.height / 2.0) / self.second_moment()
    }

    pub fn run(&self) -> (CaseReport, Mesh, StaticSolution) {
        let mesh = to_tet10(&box_tet4([self.length, self.width, self.height], self.cells));
        let ndof = 3 * mesh.nodes.len();
        let tol = 1e-9 * self.length;

        let mut dirichlet = Dirichlet::new(ndof);
        for (n, p) in mesh.nodes.iter().enumerate() {
            if p[0].abs() < tol {
                dirichlet.fix_node(n, [0.0; 3]);
            }
        }
        let end_faces: Vec<_> = mesh
            .boundary_faces()
            .into_iter()
            .filter(|f| f.nodes.iter().all(|&n| (mesh.nodes[n as usize][0] - self.length).abs() < tol))
            .collect();
        let mut load = vec![0.0; ndof];
        bc::add_total_force(&mesh, &end_faces, [0.0, 0.0, self.load], &mut load);

        let material = Isotropic::new(self.youngs, self.poisson);
        let sol = sv_fem::solve_linear_static(&mesh, &material, &dirichlet, &load, &PcgOptions::default())
            .expect("structured box mesh has no bad elements");

        // Tip deflection: mean uz over all nodes on the end face.
        let end_nodes: Vec<usize> = (0..mesh.nodes.len()).filter(|&n| (mesh.nodes[n][0] - self.length).abs() < tol).collect();
        let tip = end_nodes.iter().map(|&n| sol.displacement[3 * n + 2]).sum::<f64>() / end_nodes.len() as f64;

        let probe = mesh.nearest_node([self.length / 2.0, self.width / 2.0, self.height]);
        let sxx = sol.stress[probe][0];

        let reaction_z: f64 = (0..mesh.nodes.len()).map(|n| sol.reaction[3 * n + 2]).sum();

        let checks = vec![
            Check::new("tip deflection uz (mean over end face)", "mm", tip, self.reference_tip_deflection(), 0.01),
            Check::new("bending stress sxx, mid-span top fibre", "MPa", sxx, self.reference_midspan_top_stress(), 0.02),
            Check::new("support reaction Fz (equilibrium)", "N", reaction_z, -self.load, 1e-6),
        ];
        let report = CaseReport {
            case: "cantilever",
            description: format!(
                "Clamped steel bar {} x {} x {} mm, {} N end shear, {}x{}x{} cells x 6 TET10",
                self.length, self.width, self.height, self.load, self.cells[0], self.cells[1], self.cells[2]
            ),
            reference: "Timoshenko beam theory (Cowper shear coefficient); Euler-Bernoulli bending stress",
            mesh: MeshStats {
                element_type: "TET10",
                nodes: mesh.nodes.len(),
                elements: mesh.tets.len(),
                dofs: sol.ndof,
                nonzeros: sol.nnz,
                element_colors: sol.colors,
            },
            threads: rayon::current_num_threads(),
            solver: sol.stats,
            timings: sol.timings,
            pass: sol.stats.converged && checks.iter().all(|c| c.pass),
            checks,
        };
        (report, mesh, sol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cantilever_matches_beam_theory() {
        let (report, _, _) = Cantilever::default().run();
        for c in &report.checks {
            assert!(c.pass, "{}: computed {} vs reference {} ({:.3}%)", c.name, c.computed, c.reference, 100.0 * c.rel_error);
        }
        assert!(report.solver.converged);
    }
}
