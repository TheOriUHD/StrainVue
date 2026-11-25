//! "Load test": how much weight can the part carry before it fails?
//!
//! The user's load is applied as a mass (kg) pulled by gravity (or any direction),
//! optionally on top of the part's own weight. The load is raised step by step, each
//! step a real static solve on one assembled system (warm started, with contact and
//! bolt preload where the study has them), until the part fails; the crossing is then
//! pinned down by regula falsi. The failure loads are:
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

/// Per-node utilisation, peak, peak node and failure mode.
type Utilisation = (Vec<f32>, f64, usize, FailureMode);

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
    /// Solved load steps (0 when the linear answer was computed directly).
    pub steps: usize,
    /// Contact or bolt preload made the response nonlinear.
    pub nonlinear: bool,
    /// The part already fails with no test load (own weight, screw tightening): the share
    /// of strength used before any weight is added (> 1).
    pub unloaded_utilisation: Option<f64>,
    /// Setup problems (e.g. a load on a held face).
    pub warnings: Vec<String>,
}

/// What a load step marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum StepEvent {
    Holding,
    FirstFailure,
    Break,
}

/// One solved step of the live load test.
#[derive(Clone, Debug)]
pub struct Step {
    pub kg: f64,
    /// Nodal displacement (x, y, z per node).
    pub u: Vec<f32>,
    /// Per node: share of strength used (1 = first failure).
    pub utilisation: Vec<f32>,
    pub peak: f64,
    pub peak_node: usize,
    pub mode: FailureMode,
    /// Share of contact points still in contact.
    pub contact: Option<f64>,
    /// (bolt, tension N, proof load N).
    pub bolts: Vec<(String, f64, f64)>,
    pub iterations: usize,
    pub seconds: f64,
    pub event: StepEvent,
}

/// Per-test outputs kept after the run.
pub struct TestFields {
    pub mesh: Mesh,
    /// Displacement change for the first kilogram of test load (the buckling reference state).
    pub u_unit: Vec<f64>,
    /// Displacement with no test load (own weight, bolt preload).
    pub u_self: Vec<f64>,
}

/// Run the load test on one mesh (strength and buckling).
pub fn run(study: &Study, mesh: Mesh, spec: &TestSpec, element_size: f64) -> Result<(TestResult, TestFields)> {
    let (r, f) = ramp(study, mesh, spec, element_size, 0.0, &mut |_| true, false)?;
    let b = buckling_kg(study, &f, spec)?;
    Ok((with_buckling(r, b), f))
}

/// Buckling load (kg) for a finished strength run: (K + λK_G)φ = 0 on the 1 kg state.
pub fn buckling_kg(study: &Study, fields: &TestFields, _spec: &TestSpec) -> Result<Option<f64>> {
    buckling_factor(study, fields)
}

/// Buckling load factor about the ramp's unit-load state (`fields.u_unit`).
pub fn buckling_factor(study: &Study, fields: &TestFields) -> Result<Option<f64>> {
    let mut s = study.clone();
    s.study.analysis = Analysis::Static;
    s.loads.clear();
    // Buckling is an eigenproblem about the loaded state: treat contacts as sliding
    // supports and preloaded bolts as rigid ones (the joint is closed near failure).
    for c in &mut s.constraints {
        match c {
            crate::study::Constraint::Contact { name, on } => {
                *c = crate::study::Constraint::Frictionless { name: name.clone(), on: on.clone() }
            }
            crate::study::Constraint::Bolt { preload, .. } => *preload = None,
            _ => {}
        }
    }
    let p = match crate::prepare(&s, fields.mesh.clone()) {
        Ok(p) => p,
        Err(_) => return Ok(None),
    };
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
    // A factor far below any sensible load means a mechanism, not buckling.
    Ok(b.factors.first().copied().filter(|f| f.is_finite() && *f > 1e-6))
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

/// Strength part of the load test (buckling separately with [`buckling_kg`]).
///
/// With `live`, every load step is solved and passed to `emit` (which returns `false` to
/// stop). Without it, a linear study is answered directly from one solve (exact for linear
/// elasticity), and a nonlinear one is stepped silently. `display_kg` sets how far to ramp
/// when nothing ever fails.
pub fn ramp(
    study: &Study,
    mesh: Mesh,
    spec: &TestSpec,
    element_size: f64,
    display_kg: f64,
    emit: &mut dyn FnMut(Step) -> bool,
    live: bool,
) -> Result<(TestResult, TestFields)> {
    let n = (spec.direction[0].powi(2) + spec.direction[1].powi(2) + spec.direction[2].powi(2)).sqrt();
    if n == 0.0 {
        bail!("choose a load direction");
    }
    // A 1 kg weight scaled up: the load factor is then the mass in kg.
    let (on, via_bolt) = match &spec.load {
        TestLoad::Faces { faces } => (faces.clone(), false),
        TestLoad::Bolt { hole, .. } => (hole.clone(), true),
    };
    let mut loads =
        vec![Load::Weight { name: Some("test load".into()), on, mass: 1.0, direction: spec.direction, via_bolt }];
    if spec.self_weight {
        loads.push(Load::Gravity { name: Some("own weight".into()), vector: [0.0, 0.0, -G * 1000.0] });
    }
    let mut s = study.clone();
    s.study.analysis = Analysis::Static;
    s.loads = loads;
    ramp_loads(&s, mesh, element_size, display_kg, emit, live)
}

/// Breaking-point test of a study: every load except gravity is multiplied by a factor
/// that rises until the part fails; gravity (own weight) stays as it is. Results are in
/// load factors (×), with `*_kg` fields holding the factor.
pub fn ramp_loads(
    study: &Study,
    mesh: Mesh,
    element_size: f64,
    display_factor: f64,
    emit: &mut dyn FnMut(Step) -> bool,
    live: bool,
) -> Result<(TestResult, TestFields)> {
    let t0 = std::time::Instant::now();
    if study.constraints.is_empty() {
        bail!("add at least one support first");
    }
    if study.mesh.order != 2 {
        bail!("only quadratic (order = 2) elements are supported for solving");
    }
    let mut scaled = study.clone();
    scaled.study.analysis = Analysis::Static;
    scaled.loads.retain(|l| !matches!(l, Load::Gravity { .. }));
    if scaled.loads.is_empty() {
        bail!("add a load first");
    }
    let mut constant = scaled.clone();
    constant.loads = study.loads.iter().filter(|l| matches!(l, Load::Gravity { .. })).cloned().collect();
    let self_load = if constant.loads.is_empty() { None } else { Some(crate::prepare(&constant, mesh.clone())?.load) };
    let s = scaled;
    let p = crate::prepare(&s, mesh)?;
    let warnings = p.warnings.clone();
    let mat = p.material.clone();
    let model = crate::process::build(&p.mesh, &mat, study.process.as_ref())?;
    let self_load = self_load.unwrap_or_else(|| vec![0.0; p.load.len()]);
    let display_kg = display_factor;
    let pcg = sv_fem::solver::PcgOptions { rel_tol: study.solver.tolerance, max_iter: study.solver.max_iterations };
    let mut sess = crate::contact::Session::new(&s, &p, &model.field, &pcg)?;
    let nonlinear = !sess.setup.is_empty();
    let ext = |m: f64| -> Vec<f64> { self_load.iter().zip(&p.load).map(|(a, b)| a + m * b).collect() };
    let ult_scale = match (mat.yield_strength, mat.ultimate) {
        (Some(y), Some(u)) if y > 0.0 && u > y => u / y,
        _ => 1.0,
    };
    let mesh = &p.mesh;
    let dbg = std::env::var_os("STRAINVUE_DEBUG").is_some();

    // Base state (own weight, preload) and the first kilogram: a linear estimate of the
    // failure loads, which is exact when nothing in the model is nonlinear.
    let (_, st0, _) = sess.solve(&ext(0.0));
    if !st0.converged {
        bail!("the solver did not converge: is the part held in every direction?");
    }
    let u_base = sess.u.clone();
    let (used, st1, _) = sess.solve(&ext(1.0));
    let u_unit: Vec<f64> = sess.u.iter().zip(&u_base).map(|(a, b)| a - b).collect();
    let post = sess.sys.postprocess(sess.u.clone(), &ext(1.0), &used, st1, 0.0);
    let error_estimate = post.error.relative;
    // A factor beyond a million means the loads barely stress the part (for example
    // they sit on held faces): report "does not fail" rather than a silly number.
    let est_first = critical_multiplier(mesh, &model, &u_unit, Some(&u_base), 1.0, 1e6);
    let est_break = critical_multiplier(mesh, &model, &u_unit, Some(&u_base), ult_scale, 1e6);

    let mut steps = 0usize;
    let mut first: Option<(f64, usize, FailureMode)> = None;
    let mut brk: Option<f64> = None;
    let base = crate::process::utilisation(mesh, &model, &u_base, 1.0);
    let unloaded = (base.1 >= 1.0).then_some(base.1);
    if let Some(peak) = unloaded {
        // Nothing to ramp: it is already over its strength before any weight is added.
        first = Some((0.0, base.2, base.3));
        brk = (peak * 1.0 >= ult_scale).then_some(0.0);
        if live {
            let _ = emit(Step {
                kg: 0.0,
                u: u_base.iter().map(|v| *v as f32).collect(),
                utilisation: base.0.clone(),
                peak,
                peak_node: base.2,
                mode: base.3,
                contact: sess.contact_fraction(),
                bolts: sess.bolt_tensions(),
                iterations: 0,
                seconds: 0.0,
                event: StepEvent::FirstFailure,
            });
        }
    } else if !live && !nonlinear {
        first = est_first;
        brk = est_break.map(|b| b.0);
    } else {
        // Snapshot of the current state as a step.
        // Utilisation of the session's current state, computed once per solve.
        let cache: std::cell::RefCell<Option<Utilisation>> = Default::default();
        let snapshot = |sess: &crate::contact::Session, kg: f64, it: usize, t: f64, event: StepEvent| {
            let (util, peak, node, mode) =
                cache.borrow_mut().take().unwrap_or_else(|| crate::process::utilisation(mesh, &model, &sess.u, 1.0));
            Step {
                kg,
                u: sess.u.iter().map(|v| *v as f32).collect(),
                utilisation: util,
                peak,
                peak_node: node,
                mode,
                contact: sess.contact_fraction(),
                bolts: sess.bolt_tensions(),
                iterations: it,
                seconds: t,
                event,
            }
        };
        // Utilisation peak at load m (solving there); strengths scaled by `scale`. The
        // criteria are homogeneous in stress / strength, so scaling the strength divides
        // the utilisation.
        let peak_at = |sess: &mut crate::contact::Session, m: f64, scale: f64| -> (f64, usize, FailureMode, usize) {
            let (_, st, _) = sess.solve(&ext(m));
            let r = crate::process::utilisation(mesh, &model, &sess.u, 1.0);
            let out = (r.1 / scale, r.2, r.3, st.iterations);
            *cache.borrow_mut() = Some(r);
            out
        };
        // Regula falsi (Illinois) for peak(m) = 1 on [lo, hi]; returns the crossing.
        let crossing =
            |sess: &mut crate::contact::Session, lo: (f64, f64), hi: (f64, f64), scale: f64, steps: &mut usize| {
                let (mut a, mut fa) = (lo.0, lo.1 - 1.0);
                let (mut b, mut fb) = (hi.0, hi.1 - 1.0);
                let mut best = (b, 0usize, FailureMode::Strength);
                let mut side = 0;
                let mut at = b;
                for _ in 0..12 {
                    let m = if (fb - fa).abs() > 1e-300 { b - fb * (b - a) / (fb - fa) } else { 0.5 * (a + b) };
                    let m = m.clamp(a + 1e-6 * (b - a), b);
                    let (pk, node, mode, _) = peak_at(sess, m, scale);
                    if dbg {
                        eprintln!("    crossing: m {m:.4} peak {pk:.5} [{a:.4} {fa:.4}] [{b:.4} {fb:.4}]");
                    }
                    at = m;
                    *steps += 1;
                    let f = pk - 1.0;
                    if f.abs() < 2e-4 {
                        best = (m, node, mode);
                        break;
                    }
                    if f >= 0.0 {
                        best = (m, node, mode);
                        b = m;
                        fb = f;
                        if side == 1 {
                            fa *= 0.5;
                        }
                        side = 1;
                    } else {
                        a = m;
                        fa = f;
                        if side == -1 {
                            fb *= 0.5;
                        }
                        side = -1;
                    }
                    if (b - a) < 1e-5 * b {
                        break;
                    }
                }
                // Leave the session at the crossing for the snapshot.
                if best.0 != at {
                    peak_at(sess, best.0, scale);
                }
                best
            };
        let t = std::time::Instant::now();
        let mut go = emit(snapshot(&sess, 0.0, 0, 0.0, StepEvent::Holding));
        // Step plan: ~18 steps to the estimated first failure, ~8 more to the break.
        let est1 = est_first.map(|e| e.0);
        let est2 = est_break.map(|e| e.0);
        let mut dm = est1.map_or(display_kg.max(1.0) * 1.2 / 18.0, |e| e * 1.000_001 / 18.0);
        let end_nothing = est1.is_none().then(|| display_kg.max(1.0) * 1.2);
        let mut m = 0.0;
        let mut peak_prev = (0.0, crate::process::utilisation(mesh, &model, &sess.u, 1.0).1);
        let mut peak_prev_b = (0.0, peak_prev.1 / ult_scale);
        while go && steps < 400 {
            let mn = m + dm;
            let (pk, _, _, it) = peak_at(&mut sess, mn, 1.0);
            let pk_b = pk / ult_scale;
            steps += 1;
            if first.is_none() && pk >= 1.0 {
                let c = crossing(&mut sess, peak_prev, (mn, pk), 1.0, &mut steps);
                first = Some(c);
                let ev = if ult_scale > 1.0 { StepEvent::FirstFailure } else { StepEvent::Break };
                go = emit(snapshot(&sess, c.0, it, t.elapsed().as_secs_f64(), ev));
                if ult_scale <= 1.0 {
                    brk = Some(c.0);
                    break;
                }
                m = c.0;
                peak_prev = (m, 1.0);
                peak_prev_b = (m, 1.0 / ult_scale);
                if let Some(e2) = est2.filter(|e| *e > m) {
                    dm = (e2 * 1.000_001 - m) / 8.0;
                }
                continue;
            }
            if first.is_some() && pk_b >= 1.0 {
                let c = crossing(&mut sess, peak_prev_b, (mn, pk_b), ult_scale, &mut steps);
                brk = Some(c.0);
                let _ = emit(snapshot(&sess, c.0, it, t.elapsed().as_secs_f64(), StepEvent::Break));
                break;
            }
            go = emit(snapshot(&sess, mn, it, t.elapsed().as_secs_f64(), StepEvent::Holding));
            if dbg {
                eprintln!("  step {steps}: {mn:.3} kg, peak {pk:.4}, {it} PCG it");
            }
            peak_prev = (mn, pk);
            peak_prev_b = (mn, pk_b);
            m = mn;
            if end_nothing.is_some_and(|e| m >= e) {
                break;
            }
        }
    }

    let part_volume: f64 = (0..mesh.tets.len())
        .map(|e| {
            let x = mesh.element_coords(e);
            sv_fem::tet10::GAUSS4.iter().map(|&(p, w)| w * sv_fem::tet10::gradients(&x, p).1).sum::<f64>()
        })
        .sum();
    let part_mass_kg = mat.density.map_or(0.0, |r| r * part_volume * 1000.0);
    let gov = first.map(|(m, _, mode)| {
        (m, if mode == FailureMode::Delamination { Governing::Delamination } else { Governing::Strength })
    });
    let result = TestResult {
        mesh_dofs: 3 * mesh.nodes.len(),
        element_size,
        first_failure_kg: first.map(|f| f.0),
        first_failure_mode: first.map(|f| f.2),
        first_failure_at: first.map(|f| mesh.nodes[f.1]),
        break_kg: brk,
        buckling_kg: None,
        capacity_kg: gov.map(|g| g.0),
        governing: gov.map(|g| g.1),
        part_mass_kg,
        error_estimate,
        seconds: t0.elapsed().as_secs_f64(),
        steps,
        nonlinear,
        unloaded_utilisation: unloaded,
        warnings,
    };
    drop(sess);
    let fields = TestFields { u_unit, u_self: u_base, mesh: p.mesh };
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

    #[test]
    fn live_ramp_reaches_the_exact_linear_failure() {
        let text = r#"
[geometry]
type = "box"
size = [100.0, 10.0, 10.0]
cells = [20, 2, 2]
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
            self_weight: true,
        };
        let (direct, _) = ramp(&study, mesh.clone(), &spec, 0.0, 10.0, &mut |_| true, false).unwrap();
        let mut steps = Vec::new();
        let (live, _) = ramp(
            &study,
            mesh,
            &spec,
            0.0,
            10.0,
            &mut |s| {
                steps.push((s.kg, s.peak, s.event));
                true
            },
            true,
        )
        .unwrap();
        let (a, b) = (direct.first_failure_kg.unwrap(), live.first_failure_kg.unwrap());
        assert!((a - b).abs() < 1e-3 * a, "direct {a} vs live {b}");
        assert!((direct.break_kg.unwrap() - live.break_kg.unwrap()).abs() < 1e-3 * a);
        // Load rises step by step, utilisation with it, and the run ends at the break.
        assert!(steps.len() > 20, "{} steps", steps.len());
        assert!(steps.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 >= w[0].1 - 1e-9));
        assert_eq!(steps.iter().filter(|s| s.2 == StepEvent::FirstFailure).count(), 1);
        assert_eq!(steps.last().unwrap().2, StepEvent::Break);
    }
}
