//! Verification cases: StrainVue results checked against closed-form solutions
//! and published NAFEMS benchmark targets.
//!
//! Each case returns a [`CaseReport`] with every check's computed value,
//! reference value, relative error and tolerance, so the CLI and CI can
//! show exactly how close the solver is.

use serde::Serialize;
use std::f64::consts::FRAC_PI_2;
use sv_fem::amg::LevelInfo;
use sv_fem::bc::{self, Dirichlet};
use sv_fem::material::Isotropic;
use sv_fem::solver::SolveStats;
use sv_fem::{SolverOptions, StaticSolution, Timings};
use sv_mesh::{BoundaryFace, Mesh, Point, box_tet4, mapped_tet10, to_tet10};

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
    pub fn new(name: &str, unit: &'static str, computed: f64, reference: f64, tolerance: f64) -> Self {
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
    pub amg_levels: Vec<LevelInfo>,
    /// Zienkiewicz–Zhu relative energy-norm error estimate.
    pub error_estimate: f64,
    pub timings: Timings,
    pub checks: Vec<Check>,
    pub pass: bool,
}

pub struct CaseOutput {
    pub report: CaseReport,
    pub mesh: Mesh,
    pub solution: StaticSolution,
}

// ---------- helpers ----------

fn faces_where(mesh: &Mesh, pred: impl Fn(Point) -> bool) -> Vec<BoundaryFace> {
    mesh.boundary_faces().into_iter().filter(|f| f.nodes.iter().all(|&n| pred(mesh.nodes[n as usize]))).collect()
}

fn fix_where(mesh: &Mesh, bc: &mut Dirichlet, component: usize, pred: impl Fn(Point) -> bool) {
    for (n, p) in mesh.nodes.iter().enumerate() {
        if pred(*p) {
            bc.value[3 * n + component] = Some(0.0);
        }
    }
}

fn solve(mesh: &Mesh, mat: &Isotropic, bc: &Dirichlet, load: &[f64]) -> StaticSolution {
    sv_fem::solve_linear_static(mesh, mat, bc, load, &SolverOptions::default())
        .expect("generated meshes have no bad elements")
}

fn finish(
    case: &'static str,
    description: String,
    reference: &'static str,
    mesh: Mesh,
    sol: StaticSolution,
    checks: Vec<Check>,
) -> CaseOutput {
    let report = CaseReport {
        case,
        description,
        reference,
        mesh: MeshStats {
            element_type: "TET10",
            nodes: mesh.nodes.len(),
            elements: mesh.tets.len(),
            dofs: sol.ndof,
            nonzeros: sol.nnz,
            element_colors: sol.colors,
        },
        threads: rayon::current_num_threads(),
        solver: sol.stats.clone(),
        amg_levels: sol.amg_levels.clone(),
        error_estimate: sol.error.relative,
        timings: sol.timings,
        pass: sol.stats.converged && checks.iter().all(|c| c.pass),
        checks,
    };
    CaseOutput { report, mesh, solution: sol }
}

/// Hoop stress at angle θ from Cartesian stresses.
fn hoop(s: &[f64; 6], theta: f64) -> f64 {
    let (c, sn) = (theta.cos(), theta.sin());
    s[0] * sn * sn + s[1] * c * c - 2.0 * s[3] * sn * c
}

// ---------- 1. cantilever ----------

/// End-loaded cantilever: clamped at x = 0, total shear force `load` (along −z
/// when negative) spread uniformly over the free end face at x = L.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Cantilever {
    pub length: f64,
    pub width: f64,
    pub height: f64,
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
        Self {
            length: 100.0,
            width: 10.0,
            height: 10.0,
            youngs: 210_000.0,
            poisson: 0.3,
            load: -100.0,
            cells: [40, 4, 4],
        }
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
        -self.load * (self.length / 2.0) * (self.height / 2.0) / self.second_moment()
    }

    pub fn run(&self) -> CaseOutput {
        let mesh = to_tet10(&box_tet4([self.length, self.width, self.height], self.cells));
        let ndof = 3 * mesh.nodes.len();
        let tol = 1e-9 * self.length;
        let at_end = |p: Point| (p[0] - self.length).abs() < tol;

        let mut dirichlet = Dirichlet::new(ndof);
        for c in 0..3 {
            fix_where(&mesh, &mut dirichlet, c, |p| p[0].abs() < tol);
        }
        let mut load = vec![0.0; ndof];
        bc::add_total_force(&mesh, &faces_where(&mesh, at_end), [0.0, 0.0, self.load], &mut load);
        let sol = solve(&mesh, &Isotropic::new(self.youngs, self.poisson), &dirichlet, &load);

        let end_nodes: Vec<usize> = (0..mesh.nodes.len()).filter(|&n| at_end(mesh.nodes[n])).collect();
        let tip = end_nodes.iter().map(|&n| sol.displacement[3 * n + 2]).sum::<f64>() / end_nodes.len() as f64;
        let sxx = sol.stress[mesh.nearest_node([self.length / 2.0, self.width / 2.0, self.height])][0];
        let reaction_z: f64 = (0..mesh.nodes.len()).map(|n| sol.reaction[3 * n + 2]).sum();

        let checks = vec![
            Check::new("tip deflection uz (mean over end face)", "mm", tip, self.reference_tip_deflection(), 0.01),
            Check::new("bending stress sxx, mid-span top fibre", "MPa", sxx, self.reference_midspan_top_stress(), 0.02),
            Check::new("support reaction Fz (equilibrium)", "N", reaction_z, -self.load, 1e-6),
        ];
        let [cx, cy, cz] = self.cells;
        finish(
            "cantilever",
            format!(
                "Clamped steel bar {} x {} x {} mm, {} N end shear, {cx}x{cy}x{cz} cells x 6 TET10",
                self.length, self.width, self.height, self.load
            ),
            "Timoshenko beam theory (Cowper shear coefficient); Euler-Bernoulli bending stress",
            mesh,
            sol,
            checks,
        )
    }
}

// ---------- 2. Lamé thick cylinder ----------

/// Thick-walled cylinder under internal pressure, plane strain (quarter model).
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Lame {
    pub inner: f64,
    pub outer: f64,
    pub pressure: f64,
    pub youngs: f64,
    pub poisson: f64,
    /// Cells radial, circumferential (quarter), axial.
    pub cells: [usize; 3],
}

impl Default for Lame {
    fn default() -> Self {
        Self { inner: 10.0, outer: 20.0, pressure: 100.0, youngs: 210_000.0, poisson: 0.3, cells: [8, 16, 1] }
    }
}

impl Lame {
    fn coeffs(&self) -> (f64, f64) {
        let (a2, b2) = (self.inner.powi(2), self.outer.powi(2));
        (self.pressure * a2 / (b2 - a2), self.pressure * a2 * b2 / (b2 - a2))
    }
    /// σθ(r) = A + B/r².
    pub fn hoop(&self, r: f64) -> f64 {
        let (a, b) = self.coeffs();
        a + b / (r * r)
    }
    /// Plane-strain radial displacement u(r) = (1+ν)/E · ((1−2ν)·A·r + B/r).
    pub fn radial_displacement(&self, r: f64) -> f64 {
        let (a, b) = self.coeffs();
        let nu = self.poisson;
        (1.0 + nu) / self.youngs * ((1.0 - 2.0 * nu) * a * r + b / r)
    }

    pub fn run(&self) -> CaseOutput {
        let (ri, ro, h) = (self.inner, self.outer, 2.0);
        let mesh = mapped_tet10(self.cells, |q| {
            let r = ri + (ro - ri) * q[0];
            let th = FRAC_PI_2 * q[1];
            [r * th.cos(), r * th.sin(), h * q[2]]
        });
        let tol = 1e-9 * ro;
        let mut dirichlet = Dirichlet::new(3 * mesh.nodes.len());
        fix_where(&mesh, &mut dirichlet, 1, |p| p[1].abs() < tol); // θ = 0 plane
        fix_where(&mesh, &mut dirichlet, 0, |p| p[0].abs() < tol); // θ = 90° plane
        fix_where(&mesh, &mut dirichlet, 2, |p| p[2].abs() < tol || (p[2] - h).abs() < tol); // plane strain
        let mut load = vec![0.0; 3 * mesh.nodes.len()];
        let inner = faces_where(&mesh, |p| ((p[0] * p[0] + p[1] * p[1]).sqrt() - ri).abs() < 1e-6 * ri);
        bc::add_pressure(&mesh, &inner, self.pressure, &mut load);
        let sol = solve(&mesh, &Isotropic::new(self.youngs, self.poisson), &dirichlet, &load);

        let th = std::f64::consts::FRAC_PI_4;
        let n_in = mesh.nearest_node([ri * th.cos(), ri * th.sin(), 0.0]);
        let n_out = mesh.nearest_node([ro * th.cos(), ro * th.sin(), 0.0]);
        let ur = |n: usize| sol.displacement[3 * n] * th.cos() + sol.displacement[3 * n + 1] * th.sin();
        let checks = vec![
            Check::new("radial displacement at inner radius", "mm", ur(n_in), self.radial_displacement(ri), 0.005),
            Check::new("radial displacement at outer radius", "mm", ur(n_out), self.radial_displacement(ro), 0.005),
            Check::new("hoop stress at inner radius", "MPa", hoop(&sol.stress[n_in], th), self.hoop(ri), 0.02),
            Check::new("hoop stress at outer radius", "MPa", hoop(&sol.stress[n_out], th), self.hoop(ro), 0.02),
        ];
        let [cr, ct, cz] = self.cells;
        finish(
            "lame_cylinder",
            format!(
                "Thick cylinder a={ri} b={ro} mm, p={} MPa internal, plane strain quarter model, {cr}x{ct}x{cz} cells",
                self.pressure
            ),
            "Lamé closed-form solution (plane strain)",
            mesh,
            sol,
            checks,
        )
    }
}

// ---------- 3. Kirsch plate with a hole ----------

/// Wide plate with a central circular hole under uniaxial tension (quarter
/// model, half thickness). Peak hoop stress at the hole edge is Kt·σ0 with Kt → 3.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Kirsch {
    pub radius: f64,
    /// Half width and half length of the plate.
    pub half_width: f64,
    pub half_thickness: f64,
    pub stress: f64,
    pub youngs: f64,
    pub poisson: f64,
    pub cells: [usize; 3],
}

impl Default for Kirsch {
    fn default() -> Self {
        Self {
            radius: 5.0,
            half_width: 100.0,
            half_thickness: 0.5,
            stress: 10.0,
            youngs: 70_000.0,
            poisson: 0.33,
            cells: [24, 32, 1],
        }
    }
}

impl Kirsch {
    pub fn run(&self) -> CaseOutput {
        let (a, w, h) = (self.radius, self.half_width, self.half_thickness);
        let beta = 3.0;
        let mesh = mapped_tet10(self.cells, |q| {
            let t = q[1];
            let th = FRAC_PI_2 * t;
            let inner = [a * th.cos(), a * th.sin()];
            // Outer boundary: x = W edge for t ≤ 1/2, y = W edge for t ≥ 1/2.
            let outer = if t <= 0.5 { [w, w * 2.0 * t] } else { [w * (2.0 - 2.0 * t), w] };
            let g = ((beta * q[0]).exp() - 1.0) / (beta.exp() - 1.0);
            [inner[0] + g * (outer[0] - inner[0]), inner[1] + g * (outer[1] - inner[1]), h * q[2]]
        });
        let tol = 1e-9 * w;
        let mut dirichlet = Dirichlet::new(3 * mesh.nodes.len());
        fix_where(&mesh, &mut dirichlet, 0, |p| p[0].abs() < tol);
        fix_where(&mesh, &mut dirichlet, 1, |p| p[1].abs() < tol);
        fix_where(&mesh, &mut dirichlet, 2, |p| p[2].abs() < tol);
        let mut load = vec![0.0; 3 * mesh.nodes.len()];
        bc::add_traction(&mesh, &faces_where(&mesh, |p| (p[0] - w).abs() < tol), [self.stress, 0.0, 0.0], &mut load);
        let sol = solve(&mesh, &Isotropic::new(self.youngs, self.poisson), &dirichlet, &load);

        let top = sol.stress[mesh.nearest_node([0.0, a, 0.0])][0];
        let side = sol.stress[mesh.nearest_node([a, 0.0, 0.0])][1];
        let checks = vec![
            Check::new("stress concentration Kt = sxx/s0 at hole edge (0, a)", "-", top / self.stress, 3.0, 0.03),
            Check::new("hoop stress at (a, 0): syy = -s0", "MPa", side, -self.stress, 0.08),
        ];
        let [cr, ct, cz] = self.cells;
        finish(
            "kirsch_plate_hole",
            format!(
                "Plate {}x{} mm with r={a} mm hole, {} MPa tension, quarter model, {cr}x{ct}x{cz} cells",
                2.0 * w,
                2.0 * w,
                self.stress
            ),
            "Kirsch infinite-plate solution (Kt = 3; finite width a/W = 0.05 adds < 1%)",
            mesh,
            sol,
            checks,
        )
    }
}

// ---------- 4. NAFEMS LE1 ----------

/// NAFEMS LE1 elliptic membrane (plane stress), modelled as a 3D solid of the
/// benchmark thickness 0.1 m, half-thickness with symmetry.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct NafemsLe1 {
    pub cells: [usize; 3],
}

impl Default for NafemsLe1 {
    fn default() -> Self {
        Self { cells: [24, 64, 1] }
    }
}

impl NafemsLe1 {
    /// Target σyy at point D (2000, 0) mm, from NAFEMS TNSB Rev. 3.
    pub const TARGET_SYY_D: f64 = 92.7;

    pub fn run(&self) -> CaseOutput {
        let half_t = 50.0; // mm
        let mesh = mapped_tet10(self.cells, |q| {
            let phi = FRAC_PI_2 * q[1];
            let inner = [2000.0 * phi.cos(), 1000.0 * phi.sin()];
            let outer = [3250.0 * phi.cos(), 2750.0 * phi.sin()];
            [inner[0] + q[0] * (outer[0] - inner[0]), inner[1] + q[0] * (outer[1] - inner[1]), half_t * q[2]]
        });
        let tol = 1e-6;
        let mut dirichlet = Dirichlet::new(3 * mesh.nodes.len());
        fix_where(&mesh, &mut dirichlet, 0, |p| p[0].abs() < tol);
        fix_where(&mesh, &mut dirichlet, 1, |p| p[1].abs() < tol);
        fix_where(&mesh, &mut dirichlet, 2, |p| p[2].abs() < tol);
        let on_outer = |p: Point| ((p[0] / 3250.0).powi(2) + (p[1] / 2750.0).powi(2) - 1.0).abs() < 1e-9;
        let mut load = vec![0.0; 3 * mesh.nodes.len()];
        // 10 MPa normal tension (outward) on the outer edge.
        bc::add_pressure(&mesh, &faces_where(&mesh, on_outer), -10.0, &mut load);
        let sol = solve(&mesh, &Isotropic::new(210_000.0, 0.3), &dirichlet, &load);

        let syy = sol.stress[mesh.nearest_node([2000.0, 0.0, 0.0])][1];
        let checks = vec![Check::new("syy at point D (2000, 0)", "MPa", syy, Self::TARGET_SYY_D, 0.01)];
        let [cr, ct, cz] = self.cells;
        finish(
            "nafems_le1",
            format!("NAFEMS LE1 elliptic membrane, 10 MPa outward pressure, E=210 GPa, nu=0.3, {cr}x{ct}x{cz} cells"),
            "NAFEMS Standard Benchmarks TNSB Rev. 3 (1990), LE1 target 92.7 MPa",
            mesh,
            sol,
            checks,
        )
    }
}

fn refined(c: [usize; 3], k: usize, all_axes: bool) -> [usize; 3] {
    [c[0] * k, c[1] * k, if all_axes { c[2] * k } else { c[2] }]
}

/// A deferred verification run.
pub type CaseFn = Box<dyn Fn() -> CaseOutput + Sync>;

/// Every verification case, with in-plane cell counts multiplied by `refine` (1 = default).
pub fn all_cases(refine: usize) -> Vec<(&'static str, CaseFn)> {
    let k = refine.max(1);
    vec![
        (
            "cantilever",
            Box::new(move || {
                let d = Cantilever::default();
                Cantilever { cells: refined(d.cells, k, true), ..d }.run()
            }),
        ),
        (
            "lame_cylinder",
            Box::new(move || {
                let d = Lame::default();
                Lame { cells: refined(d.cells, k, false), ..d }.run()
            }),
        ),
        (
            "kirsch_plate_hole",
            Box::new(move || {
                let d = Kirsch::default();
                Kirsch { cells: refined(d.cells, k, false), ..d }.run()
            }),
        ),
        ("nafems_le1", Box::new(move || NafemsLe1 { cells: refined(NafemsLe1::default().cells, k, false) }.run())),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_pass(out: CaseOutput) {
        for c in &out.report.checks {
            assert!(
                c.pass,
                "{}: {}: computed {} vs reference {} ({:.3}%)",
                out.report.case,
                c.name,
                c.computed,
                c.reference,
                100.0 * c.rel_error
            );
        }
        assert!(out.report.solver.converged);
    }

    #[test]
    fn cantilever() {
        assert_pass(Cantilever::default().run());
    }
    #[test]
    fn lame_cylinder() {
        assert_pass(Lame::default().run());
    }
    #[test]
    fn kirsch_plate_hole() {
        assert_pass(Kirsch::default().run());
    }
    #[test]
    fn nafems_le1() {
        assert_pass(NafemsLe1::default().run());
    }
}
