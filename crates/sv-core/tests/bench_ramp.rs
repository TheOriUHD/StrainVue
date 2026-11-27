//! Timing of a live breaking test on a real part: `STRAINVUE_BENCH=study.svs.toml cargo test -p sv-core --test bench_ramp -- --nocapture`
#[test]
fn live_ramp_timing() {
    let Some(path) = std::env::var_os("STRAINVUE_BENCH") else { return };
    let path = std::path::PathBuf::from(path);
    let study = sv_core::study::Study::from_toml(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mesh = sv_core::build_mesh(&study, path.parent().unwrap()).unwrap();
    let n = mesh.nodes.len();
    let t = std::time::Instant::now();
    let mut steps = 0;
    let (r, _) = sv_core::loadtest::ramp_loads(
        &study,
        mesh,
        2.5,
        3.0,
        &mut |_| {
            steps += 1;
            true
        },
        true,
    )
    .unwrap();
    eprintln!(
        "{n} nodes: {steps} steps in {:.2} s, first failure {:?}×",
        t.elapsed().as_secs_f64(),
        r.first_failure_kg
    );
}
