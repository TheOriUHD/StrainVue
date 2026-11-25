//! "Load test": how much weight can the part carry before it fails?
//!
//! The user's load is applied as a mass (kg) pulled by gravity (or any direction),
//! optionally on top of the part's own weight. One linear static solve per load
//! case and one buckling solve give the exact linear-elastic failure loads:
//! - first failure (yield for metals, tensile strength for polymers, layer separation for prints),
//! - break (strengths scaled to the ultimate strength; metals keep carrying load past yield),
//! - buckling (elastic instability).
//!
//! The study is re-run on progressively finer meshes so the answer can be seen converging.

use crate::process::{FailureMode, critical_multiplier};
use crate::study::{Analysis, Load, Selector, Study};
use anyhow::{Result, bail};
use serde::Serialize;
use sv_mesh::Mesh;

pub const G: f64 = 9.80665;

/// How the test load reaches the part.
#[derive(Clone, Debug, Serialize)]
pub enum TestLoad {
    /// Spread over faces (pick several in line: the total is shared by area).
    Faces { faces: Selector },
    /// Through a bolt in a hole: bearing on the hole wall, head pressure on the washer ring.
    Bolt { hole: Selector, washer_diameter: Option<f64> },
}

#[derive(Clone, Debug, Serialize)]
pub struct TestSpec {
    pub load: TestLoad,
    /// Unit direction of the force on the part (gravity: [0, 0, −1]).
    pub direction: [f64; 3],
    /// Include the part's own weight (needs a density).
    pub self_weight: bool,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Governing {
    Strength,
    Delamination,
    Buckling,
}

#[derive(Clone, Debug, Serialize)]
pub struct TestResult {
    pub mesh_dofs: usize,
    pub element_size: f64,
    /// Load (kg) at the first failure (yield / tensile strength / delamination).
    pub first_failure_kg: Option<f64>,
    pub first_failure_mode: Option<FailureMode>,
    pub first_failure_at: Option<[f64; 3]>,
    /// Load (kg) where the strength criterion reaches the ultimate strength.
    pub break_kg: Option<f64>,
    /// Load (kg) at elastic buckling, if the load compresses something enough.
    pub buckling_kg: Option<f64>,
    /// The lowest of the above and what governs.
    pub capacity_kg: Option<f64>,
    pub governing: Option<Governing>,
    pub part_mass_kg: f64,
    pub error_estimate: f64,
    pub seconds: f64,
}

/// Per-test outputs needed for the live display (stresses scale linearly with the load).
pub struct TestFields {
    pub mesh: Mesh,
    /// Displacement and nodal von Mises-relevant stress for 1 kg of test load.
    pub u_unit: Vec<f64>,
    pub stress_unit: Vec<[f64; 6]>,
    /// Same for the part's own weight (zeros without self weight).
    pub u_self: Vec<f64>,
    pub stress_self: Vec<[f64; 6]>,
    /// Weakest strength at each node (MPa) for utilisation display.
    pub node_strength: Vec<f64>,
}

fn study_with_load(base: &Study, load: Load) -> Study {
    let mut s = base.clone();
    s.study.analysis = Analysis::Static;
    s.loads = vec![load];
    s
}

/// Run the load test on one mesh (strength and buckling).
pub fn run(study: &Study, mesh: Mesh, spec: &TestSpec, element_size: f64) -> Result<(TestResult, TestFields)> {
    run_stage(study, mesh, spec, element_size, true)
}

/// Buckling load (kg) for a finished strength run: (K + λK_G)φ = 0 on the 1 kg state.
pub fn buckling_kg(study: &Study, fields: &TestFields, spec: &TestSpec) -> Result<Option<f64>> {
    let n = (spec.direction[0].powi(2) + spec.direction[1].powi(2) + spec.direction[2].powi(2)).sqrt();
    let f1 = spec.direction.map(|d| d / n * G);
    let unit_load = match &spec.load {
        TestLoad::Faces { faces } => Load::Force { name: None, on: faces.clone(), vector: f1 },
        TestLoad::Bolt { hole, washer_diameter } => {
            Load::Bolt { name: None, on: hole.clone(), vector: f1, washer_diameter: *washer_diameter }
        }
    };
    let s = study_with_load(study, unit_load);
    let p = crate::prepare(&s, fields.mesh.clone())?;
    let mat = crate::resolve_material(&s.material)?;
    let model = crate::process::build(&p.mesh, &mat, s.process.as_ref())?;
    let b = sv_fem::buckling::solve_buckling_tol(
        &p.mesh,
        &model.field,
        &p.dirichlet,
        &fields.u_unit,
        1,
        &Default::default(),
        1e-3,
    )?;
    Ok(b.factors.first().copied().filter(|f| f.is_finite() && *f > 0.0))
}

/// Combine a strength result with a buckling load.
pub fn with_buckling(mut r: TestResult, buckle: Option<f64>) -> TestResult {
    r.buckling_kg = buckle;
    let strength = r.first_failure_kg.map(|m| {
        (
            m,
            if r.first_failure_mode == Some(FailureMode::Delamination) {
                Governing::Delamination
            } else {
                Governing::Strength
            },
        )
    });
    let cands = [strength, buckle.map(|b| (b, Governing::Buckling))];
    let gov = cands.iter().flatten().copied().min_by(|a, b| a.0.total_cmp(&b.0));
    r.capacity_kg = gov.map(|g| g.0);
    r.governing = gov.map(|g| g.1);
    r
}

/// Strength part of the load test, optionally followed by buckling.
pub fn run_stage(
    study: &Study,
    mesh: Mesh,
    spec: &TestSpec,
    element_size: f64,
    buckling: bool,
) -> Result<(TestResult, TestFields)> {
    let t0 = std::time::Instant::now();
    if study.constraints.is_empty() {
        bail!("add at least one support first");
    }
    let n = (spec.direction[0].powi(2) + spec.direction[1].powi(2) + spec.direction[2].powi(2)).sqrt();
    if n == 0.0 {
        bail!("choose a load direction");
    }
    let f1 = spec.direction.map(|d| d / n * G); // 1 kg → N
    let unit_load = match &spec.load {
        TestLoad::Faces { faces } => Load::Force { name: Some("test load".into()), on: faces.clone(), vector: f1 },
        TestLoad::Bolt { hole, washer_diameter } => Load::Bolt {
            name: Some("test load".into()),
            on: hole.clone(),
            vector: f1,
            washer_diameter: *washer_diameter,
        },
    };
    let dbg = std::env::var_os("STRAINVUE_DEBUG").is_some();
    let lap = |what: &str, t: &std::time::Instant| {
        if dbg {
            eprintln!("  {what}: {:.2}s", t.elapsed().as_secs_f64())
        }
    };
    let t = std::time::Instant::now();
    let unit = crate::run_static_inner(&study_with_load(study, unit_load), mesh.clone(), None)?;
    lap("unit static", &t);
    let mat = &unit.summary.material;
    let rho = mat.density;
    let self_run = match (spec.self_weight, rho) {
        (true, Some(_)) => Some(crate::run_static_inner(
            &study_with_load(
                study,
                Load::Gravity { name: Some("self weight".into()), vector: [0.0, 0.0, -G * 1000.0] },
            ),
            mesh.clone(),
            None,
        )?),
        _ => None,
    };
    lap("self weight", &t);
    let model = &unit.process;
    let max_m = 1e9;
    let first = critical_multiplier(
        &unit.prepared.mesh,
        model,
        &unit.solution.displacement,
        self_run.as_ref().map(|r| r.solution.displacement.as_slice()),
        1.0,
        max_m,
    );
    let ult_scale = match (mat.yield_strength, mat.ultimate) {
        (Some(y), Some(u)) if y > 0.0 && u > y => u / y,
        _ => 1.0,
    };
    let brk = critical_multiplier(
        &unit.prepared.mesh,
        model,
        &unit.solution.displacement,
        self_run.as_ref().map(|r| r.solution.displacement.as_slice()),
        ult_scale,
        max_m,
    );
    lap("multipliers", &t);
    let buckle = if buckling {
        sv_fem::buckling::solve_buckling_tol(
            &unit.prepared.mesh,
            &model.field,
            &unit.prepared.dirichlet,
            &unit.solution.displacement,
            1,
            &Default::default(),
            1e-3,
        )
        .ok()
        .and_then(|b| b.factors.first().copied())
        .filter(|f| f.is_finite() && *f > 0.0)
    } else {
        None
    };
    lap("buckling", &t);
    let part_volume: f64 = (0..unit.prepared.mesh.tets.len())
        .map(|e| {
            let x = unit.prepared.mesh.element_coords(e);
            sv_fem::tet10::GAUSS4.iter().map(|&(p, w)| w * sv_fem::tet10::gradients(&x, p).1).sum::<f64>()
        })
        .sum();
    let part_mass_kg = rho.map_or(0.0, |r| r * part_volume * 1000.0);

    let mut candidates: Vec<(f64, Governing)> = Vec::new();
    if let Some((m, _, mode)) = first {
        candidates
            .push((m, if mode == FailureMode::Delamination { Governing::Delamination } else { Governing::Strength }));
    }
    if let Some(b) = buckle {
        candidates.push((b, Governing::Buckling));
    }
    let gov = candidates.iter().copied().min_by(|a, b| a.0.total_cmp(&b.0));
    let mesh_ref = &unit.prepared.mesh;
    let result = TestResult {
        mesh_dofs: unit.summary.mesh.dofs,
        element_size,
        first_failure_kg: first.map(|f| f.0),
        first_failure_mode: first.map(|f| f.2),
        first_failure_at: first.map(|f| mesh_ref.nodes[f.1]),
        break_kg: brk.map(|b| b.0),
        buckling_kg: buckle,
        capacity_kg: gov.map(|g| g.0),
        governing: gov.map(|g| g.1),
        part_mass_kg,
        error_estimate: unit.summary.results.error_estimate,
        seconds: t0.elapsed().as_secs_f64(),
    };
    // Weakest strength per node, for the utilisation display.
    let mut node_strength = vec![f64::INFINITY; mesh_ref.nodes.len()];
    for (e, t) in mesh_ref.tets.iter().enumerate() {
        let z = &model.zones[model.field.of_element[e] as usize];
        let s = z.strength_plane.min(z.strength_axis);
        for &nd in t {
            node_strength[nd as usize] = node_strength[nd as usize].min(s);
        }
    }
    let zeros_u = vec![0.0; unit.solution.displacement.len()];
    let zeros_s = vec![[0.0; 6]; unit.solution.stress.len()];
    let fields = TestFields {
        u_unit: unit.solution.displacement.clone(),
        stress_unit: unit.solution.stress.clone(),
        u_self: self_run.as_ref().map_or(zeros_u, |r| r.solution.displacement.clone()),
        stress_self: self_run.as_ref().map_or(zeros_s, |r| r.solution.stress.clone()),
        node_strength,
        mesh: unit.prepared.mesh.clone(),
    };
    Ok((result, fields))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn cantilever_capacity_matches_hand_calculation() {
        // Steel 1018 bar 100×10×10 clamped at x = 0, mass hung at the free end.
        // Max bending stress at the root M c / I = (m g L)(5)/833.3 = yield 370 MPa
        // → m ≈ 370·833.3/(5·100·9.81) ≈ 62.9 kg (beam theory; 3D root stresses are a bit higher).
        let text = r#"
[geometry]
type = "box"
size = [100.0, 10.0, 10.0]
cells = [40, 4, 4]
[material]
name = "steel-1018"
[[constraint]]
type = "fixed"
where = { plane = { axis = "x", value = 0.0 } }
"#;
        let study = Study::from_toml(text).unwrap();
        let mesh = crate::build_mesh(&study, Path::new(".")).unwrap();
        let spec = TestSpec {
            load: TestLoad::Faces { faces: Selector::Plane { axis: crate::study::Axis::X, value: 100.0 } },
            direction: [0.0, 0.0, -1.0],
            self_weight: false,
        };
        let (r, _) = run(&study, mesh, &spec, 0.0).unwrap();
        let m = r.first_failure_kg.unwrap();
        assert!(m > 45.0 && m < 63.0, "first failure {m} kg");
        // Ductile steel breaks later (UTS/yield = 440/370).
        assert!((r.break_kg.unwrap() / m - 440.0 / 370.0).abs() < 1e-3);
        // A short stocky bar does not buckle in bending: buckling (if any) is far above.
        assert!(r.buckling_kg.is_none_or(|b| b > 10.0 * m));
        assert_eq!(r.governing, Some(Governing::Strength));
    }
}
