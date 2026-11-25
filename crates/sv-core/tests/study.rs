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
        let max_diff = cpu.solution.displacement.iter().zip(&gpu.solution.displacement).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        let scale = cpu.summary.results.max_displacement.value;
        assert!(max_diff < 1e-7 * scale, "{mode}: max difference {max_diff} vs scale {scale}");
    }
}
