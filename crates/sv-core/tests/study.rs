use std::path::Path;
use sv_core::study::Study;

const BEAM: &str = r#"
[study]
name = "beam"
[geometry]
type = "box"
size = [100.0, 10.0, 10.0]
cells = [20, 2, 2]
[material]
youngs = 200000.0
poisson = 0.3
yield = 250.0
[[constraint]]
type = "fixed"
where = { plane = { axis = "x", value = 0.0 } }
[[load]]
type = "force"
where = { plane = { axis = "x", value = 100.0 } }
vector = [0.0, -50.0, 0.0]
"#;

#[test]
fn box_study_runs_and_balances() {
    let study = Study::from_toml(BEAM).unwrap();
    let run = sv_core::run_static(&study, Path::new(".")).unwrap();
    let r = &run.summary.results;
    assert!(run.summary.pass);
    assert!(r.equilibrium_error < 1e-8, "equilibrium {}", r.equilibrium_error);
    assert!((r.reactions[0].force[1] - 50.0).abs() < 1e-6);
    // Euler-Bernoulli tip deflection PL^3/3EI = 50 * 1e6 / (3 * 2e5 * 833.33) = 0.1 mm (plus shear).
    assert!((r.max_displacement.value - 0.1).abs() < 0.01 * 0.1 + 0.002);
    assert!(r.min_safety_factor.as_ref().unwrap().value > 1.0);
    assert_eq!(r.load_capacity_factor, Some(r.min_safety_factor.as_ref().unwrap().value));
}

#[test]
fn symmetry_half_model_matches_full_model() {
    // Load in -y, symmetric about z = 5: model z in [0, 5] with a frictionless plane at z = 5.
    let full = sv_core::run_static(&Study::from_toml(BEAM).unwrap(), Path::new(".")).unwrap();
    let half_text = BEAM
        .replace("size = [100.0, 10.0, 10.0]", "size = [100.0, 10.0, 5.0]")
        .replace("cells = [20, 2, 2]", "cells = [20, 2, 1]")
        .replace("vector = [0.0, -50.0, 0.0]", "vector = [0.0, -25.0, 0.0]")
        + "\n[[constraint]]\ntype = \"frictionless\"\nwhere = { plane = { axis = \"z\", value = 5.0 } }\n";
    let half = sv_core::run_static(&Study::from_toml(&half_text).unwrap(), Path::new(".")).unwrap();
    let (a, b) = (full.summary.results.max_displacement.value, half.summary.results.max_displacement.value);
    // The Kuhn split is not mirror-symmetric, so the two meshes differ slightly.
    assert!((a - b).abs() < 5e-3 * a, "full {a} vs half {b}");
}

#[test]
fn empty_selection_is_a_clear_error() {
    let text = BEAM.replace("value = 100.0", "value = 101.0");
    let err = sv_core::run_static(&Study::from_toml(&text).unwrap(), Path::new(".")).err().unwrap();
    assert!(format!("{err:#}").contains("selection matches no boundary faces"));
}

#[test]
fn unknown_fields_are_rejected() {
    let text = BEAM.replace("poisson = 0.3", "poisson = 0.3\npoison = 1");
    assert!(Study::from_toml(&text).is_err());
}

#[test]
fn library_material_resolves() {
    let text = BEAM.replace("youngs = 200000.0\npoisson = 0.3\nyield = 250.0", "name = \"steel-1018\"");
    let run = sv_core::run_static(&Study::from_toml(&text).unwrap(), Path::new(".")).unwrap();
    assert_eq!(run.summary.material.youngs, 205_000.0);
}

#[test]
fn step_file_meshes_when_gmsh_is_available() {
    if sv_geom::find_gmsh().is_none() {
        eprintln!("gmsh not found; skipping");
        return;
    }
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bracket.step");
    let m = sv_core::load_geometry(&p, 6.0).unwrap();
    assert!(m.tets.len() > 500);
    assert!(m.groups.iter().any(|g| g.name == "face:1"));
}

#[test]
fn gpu_matches_cpu_when_available() {
    if sv_gpu::devices().is_empty() {
        eprintln!("no GPU; skipping");
        return;
    }
    let solve = |device: &str| {
        let mut s = Study::from_toml(BEAM).unwrap();
        s.solver.device = device.into();
        sv_core::run_static(&s, Path::new(".")).unwrap()
    };
    let cpu = solve("cpu");
    for mode in ["gpu", "gpu-resident"] {
        let gpu = solve(mode);
        assert!(gpu.summary.solver.method.contains("GPU"), "{mode} did not use the GPU: {}", gpu.summary.solver.method);
        let max_diff = cpu
            .solution
            .displacement
            .iter()
            .zip(&gpu.solution.displacement)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        let scale = cpu.summary.results.max_displacement.value;
        assert!(max_diff < 1e-7 * scale, "{mode}: max difference {max_diff} vs scale {scale}");
    }
}

/// A 50 mm FDM tensile bar (10 x 10 section) pulled with 1 kN; roller supports keep it
/// in uniaxial stress. Stretch must follow E_z when pulled along the build direction and
/// E_xy across it; the safety factor must follow the Z or XY strength.
fn tensile_bar(build: [f64; 3]) -> sv_core::RunOutput {
    let text = format!(
        r#"
[geometry]
type = "box"
size = [50.0, 10.0, 10.0]
cells = [10, 2, 2]
[material]
name = "petg-hf"
[process]
type = "fdm"
build_direction = [{}, {}, {}]
[[constraint]]
type = "frictionless"
where = {{ plane = {{ axis = "x", value = 0.0 }} }}
[[constraint]]
type = "frictionless"
where = {{ plane = {{ axis = "y", value = 0.0 }} }}
[[constraint]]
type = "frictionless"
where = {{ plane = {{ axis = "z", value = 0.0 }} }}
[[load]]
type = "force"
where = {{ plane = {{ axis = "x", value = 50.0 }} }}
vector = [1000.0, 0.0, 0.0]
"#,
        build[0], build[1], build[2]
    );
    sv_core::run_static(&Study::from_toml(&text).unwrap(), Path::new(".")).unwrap()
}

#[test]
fn fdm_bar_follows_build_direction_properties() {
    // PETG HF: E 1810 / 1540 MPa, strength 34 / 23 MPa. Stress = 1000 N / 100 mm² = 10 MPa.
    let along = tensile_bar([1.0, 0.0, 0.0]);
    let across = tensile_bar([0.0, 0.0, 1.0]);
    // Axial stretch (max |u| would also include the Poisson contraction).
    let stretch = |r: &sv_core::RunOutput| r.solution.displacement.chunks(3).map(|u| u[0]).fold(f64::MIN, f64::max);
    let expect_along = 10.0 * 50.0 / 1540.0;
    let expect_across = 10.0 * 50.0 / 1810.0;
    assert!(
        (stretch(&along) - expect_along).abs() < 1e-3 * expect_along,
        "along {} vs {}",
        stretch(&along),
        expect_along
    );
    assert!(
        (stretch(&across) - expect_across).abs() < 1e-3 * expect_across,
        "across {} vs {}",
        stretch(&across),
        expect_across
    );
    let sf = |r: &sv_core::RunOutput| r.summary.results.min_safety_factor.as_ref().unwrap().value;
    assert!((sf(&along) - 2.3).abs() < 1e-3, "sf along {}", sf(&along));
    assert!((sf(&across) - 3.4).abs() < 1e-3, "sf across {}", sf(&across));
    // Pulling layers apart: interlayer safety = 23 / 10.
    let il = along.summary.results.min_interlayer_safety.as_ref().unwrap().value;
    assert!((il - 2.3).abs() < 1e-3, "interlayer {il}");
}

#[test]
fn fdm_infill_softens_the_core() {
    let solid = tensile_bar([0.0, 0.0, 1.0]);
    let text = r#"
[geometry]
type = "box"
size = [50.0, 10.0, 10.0]
cells = [10, 4, 4]
[material]
name = "petg-hf"
[process]
type = "fdm"
infill_density = 0.2
wall_thickness = 1.0
[[constraint]]
type = "frictionless"
where = { plane = { axis = "x", value = 0.0 } }
[[constraint]]
type = "frictionless"
where = { plane = { axis = "y", value = 0.0 } }
[[constraint]]
type = "frictionless"
where = { plane = { axis = "z", value = 0.0 } }
[[load]]
type = "force"
where = { plane = { axis = "x", value = 50.0 } }
vector = [1000.0, 0.0, 0.0]
"#;
    let infill = sv_core::run_static(&Study::from_toml(text).unwrap(), Path::new(".")).unwrap();
    assert_eq!(infill.process.zones.len(), 2);
    assert!(infill.process.zones[1].elements > 0, "no infill elements");
    assert!(infill.summary.results.max_displacement.value > 1.2 * solid.summary.results.max_displacement.value);
}

/// Steel bar held between two walls (frictionless ends, so it can expand sideways)
/// and heated uniformly by 80 K: σxx = −E α ΔT, other stresses zero.
#[test]
fn restrained_bar_thermal_stress() {
    let text = r#"
[study]
analysis = "thermal"
[geometry]
type = "box"
size = [100.0, 10.0, 10.0]
cells = [10, 2, 2]
[material]
name = "steel-1018"
[[constraint]]
type = "frictionless"
where = { plane = { axis = "x", value = 0.0 } }
[[constraint]]
type = "frictionless"
where = { plane = { axis = "x", value = 100.0 } }
[[constraint]]
type = "frictionless"
where = { plane = { axis = "y", value = 0.0 } }
[[constraint]]
type = "frictionless"
where = { plane = { axis = "z", value = 0.0 } }
[[thermal_bc]]
type = "temperature"
where = "all"
value = 100.0
[thermal]
reference_temperature = 20.0
"#;
    let study = Study::from_toml(text).unwrap();
    let mesh = sv_core::build_mesh(&study, Path::new(".")).unwrap();
    let out = sv_core::analyses::run_thermal_with_mesh(&study, mesh).unwrap();
    assert!((out.summary.max_temperature.value - 100.0).abs() < 1e-9);
    let run = out.stress.unwrap();
    let expect = -205_000.0 * 11.7e-6 * 80.0;
    for s in &run.solution.stress {
        assert!((s[0] - expect).abs() < 1e-6 * expect.abs(), "sxx {} vs {}", s[0], expect);
        assert!(s[1].abs() < 1e-6 * expect.abs() && s[2].abs() < 1e-6 * expect.abs());
    }
}

#[test]
fn buckling_study_finds_euler_load() {
    let text = r#"
[study]
analysis = "buckling"
[geometry]
type = "box"
size = [200.0, 10.0, 10.0]
cells = [40, 2, 2]
[material]
youngs = 210000.0
poisson = 0.3
[[constraint]]
type = "fixed"
where = { plane = { axis = "x", value = 0.0 } }
[[load]]
type = "force"
where = { plane = { axis = "x", value = 200.0 } }
vector = [-1000.0, 0.0, 0.0]
"#;
    let study = Study::from_toml(text).unwrap();
    let mesh = sv_core::build_mesh(&study, Path::new(".")).unwrap();
    let out = sv_core::analyses::run_buckling_with_mesh(&study, mesh).unwrap();
    let pcr = std::f64::consts::PI.powi(2) * 210_000.0 * (10f64.powi(4) / 12.0) / (4.0 * 200.0 * 200.0);
    let f = out.summary.load_factors[0] * 1000.0;
    assert!((f - pcr).abs() < 0.03 * pcr, "{f} vs {pcr}");
}
