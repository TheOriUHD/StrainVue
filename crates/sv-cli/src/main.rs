//! `sv`: the StrainVue command-line interface.

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use sv_core::study::Study;
use sv_io::vtu::{PointField, write_vtu};
use sv_verify::{Cantilever, CaseOutput, CaseReport};

#[derive(Parser)]
#[command(name = "sv", version, about = "StrainVue: local structural simulation", long_about = None)]
struct Cli {
    /// Worker threads (default: all logical cores).
    #[arg(long, global = true)]
    threads: Option<usize>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Solve a study file (.svs.toml) and write results.
    Solve {
        study: PathBuf,
        /// Print the JSON summary to stdout instead of the table.
        #[arg(long)]
        json: bool,
        /// Override the output directory.
        #[arg(long, short)]
        out: Option<PathBuf>,
        /// Exit with status 1 if the minimum safety factor is below this.
        #[arg(long)]
        min_safety_factor: Option<f64>,
        /// Render a von Mises contour image of the deformed part (GPU).
        #[arg(long)]
        png: Option<PathBuf>,
        /// Image size for --png, WIDTHxHEIGHT.
        #[arg(long, default_value = "1600x1000")]
        png_size: String,
        /// Override the solver device: cpu, gpu, gpu:<index> or auto.
        #[arg(long)]
        device: Option<String>,
    },
    /// Run the study's [load_test]: how many kg it holds before it fails, refining the mesh.
    Test {
        study: PathBuf,
        /// Number of meshes (each ~1.45× finer).
        #[arg(long, default_value_t = 3)]
        levels: usize,
        #[arg(long)]
        json: bool,
        /// Print every solved load step of the ramp on the first mesh.
        #[arg(long)]
        steps: bool,
    },
    /// Find the strongest FDM print orientation for a study.
    Orient {
        study: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Benchmark CPU and GPU solvers on a generated cantilever.
    Bench {
        /// Cells along the length (cross-section uses length/10); 160 ≈ 1M DOF.
        #[arg(long, default_value_t = 80)]
        cells: usize,
        /// Devices to compare, e.g. "cpu,gpu".
        #[arg(long, default_value = "cpu,gpu")]
        devices: String,
    },
    /// Mesh a CAD/STL/MSH file and report mesh statistics (optionally export VTU).
    Mesh {
        input: PathBuf,
        /// Maximum element size (mm); 0 = automatic.
        #[arg(long, default_value_t = 0.0)]
        size: f64,
        /// Write the mesh as VTU for inspection.
        #[arg(long)]
        vtu: Option<PathBuf>,
    },
    /// Write a commented example study file.
    Init {
        #[arg(default_value = "example.svs.toml")]
        path: PathBuf,
    },
    /// List the built-in material library.
    Materials {
        #[arg(long)]
        json: bool,
    },
    /// List compute devices and external tools available to StrainVue.
    Devices,
    /// Run verification cases against analytical and NAFEMS reference solutions.
    Verify {
        /// Output directory for VTU results and JSON reports.
        #[arg(long, default_value = "out")]
        out: PathBuf,
        /// Run only this case (cantilever, lame_cylinder, kirsch_plate_hole, nafems_le1).
        #[arg(long)]
        case: Option<String>,
        /// Also run a cantilever mesh refinement study.
        #[arg(long)]
        convergence: bool,
        /// Multiply case mesh resolution by this factor.
        #[arg(long, default_value_t = 1)]
        refine: usize,
        /// Print JSON reports to stdout instead of tables.
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<bool> {
    let cli = Cli::parse();
    if let Some(n) = cli.threads {
        rayon::ThreadPoolBuilder::new().num_threads(n).build_global().context("configuring thread pool")?;
    }
    match cli.command {
        Command::Solve { study, json, out, min_safety_factor, png, png_size, device } => {
            solve(&study, json, out, min_safety_factor, png.as_deref(), &png_size, device)
        }
        Command::Bench { cells, devices } => bench(cells, &devices),
        Command::Orient { study, json } => orient(&study, json),
        Command::Test { study, levels, json, steps } => load_test(&study, levels, json, steps),
        Command::Mesh { input, size, vtu } => mesh(&input, size, vtu.as_deref()),
        Command::Init { path } => init(&path),
        Command::Materials { json } => materials(json),
        Command::Devices => devices(),
        Command::Verify { out, case, convergence, refine, json } => {
            verify(&out, case.as_deref(), convergence, refine, json)
        }
    }
}

fn solve(
    path: &Path,
    json: bool,
    out: Option<PathBuf>,
    min_sf: Option<f64>,
    png: Option<&Path>,
    png_size: &str,
    device: Option<String>,
) -> Result<bool> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut study = Study::from_toml(&text).with_context(|| format!("parsing {}", path.display()))?;
    if let Some(d) = device {
        study.solver.device = d;
    }
    let base = path.parent().unwrap_or(Path::new("."));
    match study.study.analysis {
        sv_core::study::Analysis::Modal => {
            return solve_modal(&study, base, json, out, png, png_size);
        }
        sv_core::study::Analysis::Thermal => return solve_thermal(&study, base, json, out),
        sv_core::study::Analysis::Buckling => return solve_buckling(&study, base, json, out),
        sv_core::study::Analysis::Static => {}
    }
    let run = sv_core::run_static(&study, base)?;
    let out_dir = out.unwrap_or_else(|| base.join(&study.output.directory));
    let mut written = Vec::new();
    if study.output.vtu {
        written = sv_core::write_outputs(&out_dir, &run)?;
    }
    std::fs::create_dir_all(&out_dir)?;
    let summary_path = out_dir.join("summary.json");
    std::fs::write(&summary_path, serde_json::to_string_pretty(&run.summary)?)?;
    written.push(summary_path);
    if let Some(png) = png {
        let (w, h) = parse_size(png_size)?;
        let (device, queue, adapter) = sv_render::headless_device()?;
        let mut r = sv_render::Renderer::new(device, queue);
        let (w, h, rgba) = r.snapshot(&sv_render::Snapshot {
            mesh: &run.prepared.mesh,
            displacement: Some(&run.solution.displacement),
            scalar: Some(&run.solution.von_mises),
            deform_fraction: 0.05,
            bands: 12,
            size: (w, h),
            clip: None,
        })?;
        sv_render::write_png(png, w, h, &rgba)?;
        if !json {
            println!("  rendered on {adapter}");
        }
        written.push(png.to_path_buf());
    }

    let s = &run.summary;
    let mut pass = s.pass;
    if let (Some(limit), Some(sf)) = (min_sf, &s.results.min_safety_factor) {
        pass &= sf.value >= limit;
    } else if min_sf.is_some() {
        bail!("--min-safety-factor needs a material yield strength");
    }
    if json {
        println!("{}", serde_json::to_string_pretty(s)?);
        return Ok(pass);
    }
    let r = &s.results;
    println!("StrainVue {}: {} ({})", s.strainvue_version, s.study, s.analysis);
    println!("  material: {} (E = {} MPa, nu = {})", s.material.name, s.material.youngs, s.material.poisson);
    println!("  process: {}", s.process.kind.label());
    for z in &s.process.zones {
        let strength = if z.strength_plane.is_finite() {
            if z.axis.is_some() {
                format!("strength XY {:.1} / Z {:.1} MPa", z.strength_plane, z.strength_axis)
            } else {
                format!("strength {:.1} MPa", z.strength_plane)
            }
        } else {
            "no strength data".into()
        };
        println!("    zone {:<32} {:>8} elements, {strength}", z.name, z.elements);
    }
    for n in &s.process.notes {
        println!("    note: {n}");
    }
    println!(
        "  mesh: {} nodes, {} {} elements, {} DOF",
        s.mesh.nodes, s.mesh.elements, s.mesh.element_type, s.mesh.dofs
    );
    println!(
        "  solver: {}, {} iterations, residual {:.1e}, {:.2} s on {} threads",
        s.solver.method,
        s.solver.iterations,
        s.solver.rel_residual,
        s.timings.total_s(),
        s.threads
    );
    println!();
    let loc = |p: [f64; 3]| format!("({:.3}, {:.3}, {:.3})", p[0], p[1], p[2]);
    println!("  max von Mises      {:>12.4} MPa  at {}", r.max_von_mises.value, loc(r.max_von_mises.location));
    println!("  max displacement   {:>12.6} mm   at {}", r.max_displacement.value, loc(r.max_displacement.location));
    if let Some(sf) = &r.min_safety_factor {
        println!("  min safety factor  {:>12.3}      at {}", sf.value, loc(sf.location));
    }
    if let Some(il) = &r.min_interlayer_safety {
        println!("  interlayer safety  {:>12.3}      at {}  (layer separation)", il.value, loc(il.location));
    }
    if let Some(f) = r.load_capacity_factor {
        println!("  load capacity      {:>12.3} ×    current loads before first failure (linear estimate)", f);
    }
    println!("  error estimate     {:>11.2} %     (Zienkiewicz-Zhu, energy norm)", 100.0 * r.error_estimate);
    println!("  equilibrium error  {:>12.2e}", r.equilibrium_error);
    for f in &r.applied_loads {
        println!("  load      {:<20} [{:>10.3}, {:>10.3}, {:>10.3}] N", f.name, f.force[0], f.force[1], f.force[2]);
    }
    for f in &r.reactions {
        println!("  reaction  {:<20} [{:>10.3}, {:>10.3}, {:>10.3}] N", f.name, f.force[0], f.force[1], f.force[2]);
    }
    for c in &s.contacts {
        println!(
            "  contact   {:<20} {:>5.1} % in contact, pushes [{:>10.3}, {:>10.3}, {:>10.3}] N",
            c.name,
            100.0 * c.in_contact,
            c.force[0],
            c.force[1],
            c.force[2]
        );
    }
    for b in &s.bolts {
        println!(
            "  bolt      {:<20} {}  preload {:.0} N, tension {:.0} N = {:.0} % of proof{}",
            b.name,
            b.size,
            b.preload,
            b.tension,
            100.0 * b.utilisation,
            if b.joint_open { ", JOINT OPEN" } else { "" }
        );
    }
    for w in &s.warnings {
        println!("  warning: {w}");
    }
    println!();
    for p in &written {
        println!("  wrote {}", p.display());
    }
    if !pass {
        println!("  result: FAIL");
    }
    Ok(pass)
}

fn bench(cells: usize, devices: &str) -> Result<bool> {
    let s = (cells / 10).max(1);
    let base = format!(
        "[geometry]\ntype = \"box\"\nsize = [100.0, 10.0, 10.0]\ncells = [{cells}, {s}, {s}]\n[material]\nname = \"steel-1018\"\n\
         [[constraint]]\ntype = \"fixed\"\nwhere = {{ plane = {{ axis = \"x\", value = 0.0 }} }}\n\
         [[load]]\ntype = \"force\"\nwhere = {{ plane = {{ axis = \"x\", value = 100.0 }} }}\nvector = [0.0, 0.0, -100.0]\n"
    );
    println!("cantilever {cells}x{s}x{s} cells (TET10), {} threads", rayon::current_num_threads());
    println!(
        "{:<10} {:>10} {:>10} {:>10} {:>10} {:>12} {:>14}  method",
        "device", "dofs", "assembly", "precond", "solve", "total (s)", "max |u| (mm)"
    );
    let mut reference: Option<f64> = None;
    let mut ok = true;
    for d in devices.split(',').map(str::trim).filter(|d| !d.is_empty()) {
        let mut study = Study::from_toml(&base)?;
        study.solver.device = d.to_string();
        let run = sv_core::run_static(&study, Path::new("."))?;
        let t = &run.summary.timings;
        let u = run.summary.results.max_displacement.value;
        println!(
            "{:<10} {:>10} {:>10.3} {:>10.3} {:>10.3} {:>12.3} {:>14.9}  {}",
            d,
            run.summary.mesh.dofs,
            t.assembly_s,
            t.preconditioner_s,
            t.solve_s,
            t.total_s(),
            u,
            run.summary.solver.method
        );
        for w in &run.summary.warnings {
            println!("           warning: {w}");
        }
        if let Some(r) = reference {
            let rel = (u - r).abs() / r;
            println!("           difference vs first device: {rel:.2e}");
            ok &= rel < 1e-6;
        }
        reference.get_or_insert(u);
        ok &= run.summary.pass;
    }
    Ok(ok)
}

fn solve_modal(
    study: &Study,
    base: &Path,
    json: bool,
    out: Option<PathBuf>,
    png: Option<&Path>,
    png_size: &str,
) -> Result<bool> {
    let mesh = sv_core::build_mesh(study, base)?;
    let run = sv_core::run_modal_with_mesh(study, mesh)?;
    let out_dir = out.unwrap_or_else(|| base.join(&study.output.directory));
    let mut written = if study.output.vtu { sv_core::write_modal_outputs(&out_dir, &run)? } else { Vec::new() };
    std::fs::create_dir_all(&out_dir)?;
    let summary_path = out_dir.join("summary.json");
    std::fs::write(&summary_path, serde_json::to_string_pretty(&run.summary)?)?;
    written.push(summary_path);
    if let Some(png) = png {
        let (w, h) = parse_size(png_size)?;
        let (device, queue, _) = sv_render::headless_device()?;
        let mut r = sv_render::Renderer::new(device, queue);
        let mode = &run.solution.modes[0];
        let mag: Vec<f64> = mode.chunks(3).map(|u| (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()).collect();
        let (w, h, rgba) = r.snapshot(&sv_render::Snapshot {
            mesh: &run.mesh,
            displacement: Some(mode),
            scalar: Some(&mag),
            deform_fraction: 0.12,
            bands: 12,
            size: (w, h),
            clip: None,
        })?;
        sv_render::write_png(png, w, h, &rgba)?;
        written.push(png.to_path_buf());
    }
    let s = &run.summary;
    if json {
        println!("{}", serde_json::to_string_pretty(s)?);
        return Ok(s.pass);
    }
    println!("StrainVue {}: {} (modal)", s.strainvue_version, s.study);
    println!("  material: {} | process: {} | mass {:.4} kg", s.material.name, s.process.kind.label(), s.total_mass_kg);
    println!("  mesh: {} nodes, {} TET10 elements, {} DOF", s.mesh.nodes, s.mesh.elements, s.mesh.dofs);
    println!(
        "  solver: LOBPCG + SA-AMG, {} iterations, {}/{} converged, {:.2} s",
        s.solver.iterations,
        s.solver.converged,
        s.frequencies_hz.len(),
        s.solver.assembly_s + s.solver.preconditioner_s + s.solver.solve_s
    );
    println!();
    println!("  {:>4} {:>14} {:>12}", "mode", "frequency (Hz)", "residual");
    for (i, (f, r)) in s.frequencies_hz.iter().zip(&s.solver.residuals).enumerate() {
        println!("  {:>4} {:>14.3} {:>12.1e}", i + 1, f, r);
    }
    for w in &s.warnings {
        println!("  warning: {w}");
    }
    println!();
    for p in &written {
        println!("  wrote {}", p.display());
    }
    Ok(s.pass)
}

fn load_test(path: &Path, levels: usize, json: bool, show_steps: bool) -> Result<bool> {
    use sv_core::loadtest::{TestLoad, TestSpec};
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let study = Study::from_toml(&text)?;
    let base = path.parent().unwrap_or(Path::new("."));
    let lt = study.load_test.clone().context("the study has no [load_test] section")?;
    let spec = TestSpec {
        load: if lt.through_bolt {
            TestLoad::Bolt { hole: lt.on.clone(), washer_diameter: None }
        } else {
            TestLoad::Faces { faces: lt.on.clone() }
        },
        direction: lt.direction,
        self_weight: lt.self_weight,
    };
    let mut results = Vec::new();
    let mesh0 = sv_core::build_mesh(&study, base)?;
    let (lo, hi) = mesh0.bbox();
    let diag = ((0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>()).sqrt();
    let s0 = if study.mesh.size > 0.0 { study.mesh.size } else { diag / 20.0 };
    if !json {
        println!("load test: {} (must hold {} kg, direction {:?})", study.study.name, lt.target_kg, lt.direction);
        println!(
            "{:>5} {:>10} {:>12} {:>12} {:>12} {:>12}  {:<14} {:>7}",
            "mesh", "dofs", "first (kg)", "break (kg)", "buckle (kg)", "capacity", "governing", "time"
        );
    }
    for k in 0..levels.max(1) {
        let f = 1.45f64.powi(k as i32);
        let mesh = if k == 0 {
            mesh0.clone()
        } else {
            let mut s = study.clone();
            match &mut s.geometry {
                sv_core::study::Geometry::File { .. } => s.mesh.size = s0 / f,
                sv_core::study::Geometry::Box { cells, .. } | sv_core::study::Geometry::Tube { cells, .. } => {
                    for c in cells.iter_mut() {
                        *c = ((*c as f64) * f).round() as usize;
                    }
                }
            }
            sv_core::build_mesh(&s, base)?
        };
        let (r, _) = if k == 0 && show_steps && !json {
            println!("  {:>10} {:>9} {:>9} {:>8} {:>8}  event", "load (kg)", "peak %", "contact", "PCG it", "time");
            let (r, fields) = sv_core::loadtest::ramp(
                &study,
                mesh,
                &spec,
                s0 / f,
                lt.target_kg,
                &mut |st| {
                    let bolts: String =
                        st.bolts.iter().map(|(n, t, p)| format!("  {n} {:.0} N ({:.0} %)", t, 100.0 * t / p)).collect();
                    println!(
                        "  {:>10.3} {:>9.1} {:>9} {:>8} {:>7.2}s  {:?}{bolts}",
                        st.kg,
                        100.0 * st.peak,
                        st.contact.map_or("-".into(), |c| format!("{:.0} %", 100.0 * c)),
                        st.iterations,
                        st.seconds,
                        st.event
                    );
                    true
                },
                true,
            )?;
            let b = sv_core::loadtest::buckling_kg(&study, &fields, &spec)?;
            (sv_core::loadtest::with_buckling(r, b), fields)
        } else {
            sv_core::loadtest::run(&study, mesh, &spec, s0 / f)?
        };
        if !json {
            let kg = |v: Option<f64>| v.map_or("-".to_string(), |x| format!("{x:.2}"));
            println!(
                "{:>5} {:>10} {:>12} {:>12} {:>12} {:>12}  {:<14} {:>6.1}s",
                k + 1,
                r.mesh_dofs,
                kg(r.first_failure_kg),
                kg(r.break_kg),
                kg(r.buckling_kg),
                kg(r.capacity_kg),
                r.governing.map_or("-".to_string(), |g| format!("{g:?}").to_lowercase()),
                r.seconds
            );
        }
        results.push(r);
    }
    let last = results.last().unwrap();
    let pass = last.capacity_kg.is_none_or(|c| c >= lt.target_kg);
    if json {
        println!("{}", serde_json::to_string_pretty(&results)?);
    } else if let Some(c) = last.capacity_kg {
        println!(
            "\nholds {:.2} kg ({:.1}x the required {} kg): {}",
            c,
            c / lt.target_kg,
            lt.target_kg,
            if c >= 2.0 * lt.target_kg {
                "PASS"
            } else if pass {
                "MARGINAL"
            } else {
                "FAIL"
            }
        );
    }
    Ok(pass)
}

fn orient(path: &Path, json: bool) -> Result<bool> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let study = Study::from_toml(&text)?;
    let base = path.parent().unwrap_or(Path::new("."));
    let mesh = sv_core::build_mesh(&study, base)?;
    let t = std::time::Instant::now();
    let ranked = sv_core::orient::search(&study, &mesh)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&ranked)?);
        return Ok(true);
    }
    println!(
        "print orientation search: {} ({} candidates, {:.1} s)",
        study.study.name,
        ranked.len(),
        t.elapsed().as_secs_f64()
    );
    println!(
        "{:>4} {:<8} {:>10} {:>10} {:>11} {:>14} {:>12}",
        "rank", "build", "governing", "strength", "interlayer", "overhang mm²", "max |u| mm"
    );
    for (i, c) in ranked.iter().enumerate() {
        println!(
            "{:>4} {:<8} {:>10.3} {:>10.3} {:>11.3} {:>14.1} {:>12.4}",
            i + 1,
            c.label,
            c.governing_safety,
            c.strength_safety,
            c.interlayer_safety,
            c.overhang_area,
            c.max_displacement
        );
    }
    let best = &ranked[0];
    println!(
        "\nnote: compare orientations at the same mesh; confirm the chosen one with a fine mesh (mesh.size ≈ wall thickness)."
    );
    println!(
        "\nbest: build direction {:?} ({}) — set [process] build_direction = [{:.3}, {:.3}, {:.3}]",
        best.build_direction, best.label, best.build_direction[0], best.build_direction[1], best.build_direction[2]
    );
    Ok(true)
}

fn solve_thermal(study: &Study, base: &Path, json: bool, out: Option<PathBuf>) -> Result<bool> {
    let mesh = sv_core::build_mesh(study, base)?;
    let run = sv_core::analyses::run_thermal_with_mesh(study, mesh)?;
    let out_dir = out.unwrap_or_else(|| base.join(&study.output.directory));
    let mut written = sv_core::analyses::write_thermal_outputs(&out_dir, &run)?;
    let sp = out_dir.join("summary.json");
    std::fs::write(&sp, serde_json::to_string_pretty(&run.summary)?)?;
    written.push(sp);
    let s = &run.summary;
    if json {
        println!("{}", serde_json::to_string_pretty(s)?);
        return Ok(s.pass);
    }
    let loc = |p: [f64; 3]| format!("({:.2}, {:.2}, {:.2})", p[0], p[1], p[2]);
    println!("StrainVue {}: {} ({})", s.strainvue_version, s.study, s.analysis);
    println!("  material: {} (k = {} W/m·K)", s.material.name, s.material.conductivity.unwrap_or(0.0));
    println!("  mesh: {} nodes | {} iterations, {:.2} s", s.mesh.nodes, s.iterations, s.solve_s);
    println!();
    println!("  max temperature   {:>10.3} °C at {}", s.max_temperature.value, loc(s.max_temperature.location));
    println!("  min temperature   {:>10.3} °C at {}", s.min_temperature.value, loc(s.min_temperature.location));
    for h in &s.heat_flows {
        println!("  heat flow  {:<20} {:>10.4} W", h.name, h.watts);
    }
    println!("  heat balance error {:.1e}", s.heat_balance_error);
    if let Some(r) = &s.stress {
        println!(
            "  thermal stress: max von Mises {:.3} MPa, max displacement {:.5} mm",
            r.max_von_mises.value, r.max_displacement.value
        );
        if let Some(sf) = &r.min_safety_factor {
            println!("  min safety factor {:.3}", sf.value);
        }
    }
    for w in &s.warnings {
        println!("  warning: {w}");
    }
    for p in &written {
        println!("  wrote {}", p.display());
    }
    Ok(s.pass)
}

fn solve_buckling(study: &Study, base: &Path, json: bool, out: Option<PathBuf>) -> Result<bool> {
    let mesh = sv_core::build_mesh(study, base)?;
    let run = sv_core::analyses::run_buckling_with_mesh(study, mesh)?;
    let out_dir = out.unwrap_or_else(|| base.join(&study.output.directory));
    let mut written = sv_core::analyses::write_buckling_outputs(&out_dir, &run)?;
    let sp = out_dir.join("summary.json");
    std::fs::write(&sp, serde_json::to_string_pretty(&run.summary)?)?;
    written.push(sp);
    let s = &run.summary;
    if json {
        println!("{}", serde_json::to_string_pretty(s)?);
        return Ok(s.pass);
    }
    println!("StrainVue {}: {} ({})", s.strainvue_version, s.study, s.analysis);
    println!(
        "  static: max von Mises {:.3} MPa, max displacement {:.5} mm",
        s.static_results.max_von_mises.value, s.static_results.max_displacement.value
    );
    if let Some(c) = s.static_results.load_capacity_factor {
        println!("  strength: first failure at {c:.3} × loads");
    }
    println!("  LOBPCG: {} iterations, {:.2} s", s.iterations, s.solve_s);
    println!();
    if s.load_factors.is_empty() {
        println!("  no buckling under these loads (nothing is in compression enough)");
    }
    for (i, f) in s.load_factors.iter().enumerate() {
        println!("  buckling mode {:>2}: load factor {:>10.4}", i + 1, f);
    }
    for w in &s.warnings {
        println!("  warning: {w}");
    }
    for p in &written {
        println!("  wrote {}", p.display());
    }
    Ok(s.pass)
}

fn parse_size(s: &str) -> Result<(u32, u32)> {
    let (w, h) = s.split_once('x').context("size must look like 1600x1000")?;
    Ok((w.trim().parse()?, h.trim().parse()?))
}

fn mesh(input: &Path, size: f64, vtu: Option<&Path>) -> Result<bool> {
    let t = std::time::Instant::now();
    let m = sv_core::load_geometry(input, size)?;
    let dt = t.elapsed().as_secs_f64();
    let (lo, hi) = m.bbox();
    let faces = m.boundary_faces();
    println!(
        "mesh: {} nodes, {} TET10 elements, {} boundary faces ({:.2} s)",
        m.nodes.len(),
        m.tets.len(),
        faces.len(),
        dt
    );
    println!("bounding box: ({:.3}, {:.3}, {:.3}) to ({:.3}, {:.3}, {:.3})", lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]);
    let mut bad = 0;
    let mut vol = 0.0;
    for t in &m.tets {
        let p = [0, 1, 2, 3].map(|i| m.nodes[t[i] as usize]);
        let v = sv_mesh::tet_volume6(p[0], p[1], p[2], p[3]) / 6.0;
        if v <= 0.0 {
            bad += 1;
        }
        vol += v;
    }
    println!("volume: {vol:.4} mm^3, inverted elements: {bad}");
    println!("surface groups ({}):", m.groups.len());
    for g in &m.groups {
        println!("  {:<24} {} faces", g.name, g.faces.len());
    }
    if let Some(p) = vtu {
        write_vtu(p, &m, &[])?;
        println!("wrote {}", p.display());
    }
    Ok(bad == 0)
}

const EXAMPLE: &str = r#"# StrainVue study file. Units: mm, N, MPa, tonne/mm^3.
# Run with:  sv solve example.svs.toml

[study]
name = "bracket"
analysis = "static"

[geometry]
# A generated block. For real parts use:  type = "file", path = "part.step"
type = "box"
size = [120.0, 20.0, 10.0]
cells = [48, 8, 4]

[mesh]
size = 0.0     # max element size for CAD meshing (0 = automatic)
order = 2      # quadratic tetrahedra

[material]
name = "al-6061-t6"   # see `sv materials`; or set youngs/poisson/yield/density

[[constraint]]
name = "wall"
type = "fixed"
where = { plane = { axis = "x", value = 0.0 } }

[[load]]
name = "tip load"
type = "force"
where = { plane = { axis = "x", value = 120.0 } }
vector = [0.0, 0.0, -250.0]

[[load]]
name = "self weight"
type = "gravity"
vector = [0.0, 0.0, -9810.0]

[solver]
method = "amg"
tolerance = 1e-10

[output]
directory = "results"
vtu = true
"#;

fn init(path: &Path) -> Result<bool> {
    if path.exists() {
        bail!("{} already exists", path.display());
    }
    std::fs::write(path, EXAMPLE)?;
    println!("wrote {}; run it with: sv solve {}", path.display(), path.display());
    Ok(true)
}

fn materials(json: bool) -> Result<bool> {
    if json {
        println!("{}", serde_json::to_string_pretty(sv_core::materials::LIBRARY)?);
        return Ok(true);
    }
    println!(
        "{:<12} {:<40} {:<8} {:>9} {:>7} {:>6} {:>7} {:>7} {:>9}",
        "id", "name", "process", "E (MPa)", "E_z", "nu", "yield*", "Z str.", "density"
    );
    for m in sv_core::materials::LIBRARY {
        let opt = |v: Option<f64>| v.map_or("-".to_string(), |x| format!("{x:.0}"));
        println!(
            "{:<12} {:<40} {:<8} {:>9.0} {:>7} {:>6.3} {:>7.1} {:>7} {:>9.2e}",
            m.id,
            m.name,
            m.process,
            m.youngs,
            opt(m.youngs_z),
            m.poisson,
            m.yield_strength,
            opt(m.strength_z),
            m.density
        );
    }
    println!("\n* printed polymers: XY tensile strength. Sources: `sv materials --json`.");
    Ok(true)
}

fn devices() -> Result<bool> {
    println!("backend   device                          threads  fp64");
    println!(
        "cpu       {:<32}{:>7}  native",
        format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        rayon::current_num_threads()
    );
    for g in sv_gpu::devices() {
        println!(
            "{:<9} {:<32}{:>7}  {}",
            format!("gpu:{}", g.index),
            format!("{} ({})", g.name, g.backend),
            "-",
            if g.shader_f64 {
                "native (solver uses FP32 + FP64 refinement)"
            } else {
                "none -> FP32 + FP64 refinement on CPU"
            }
        );
    }
    let (plugins, errors) = sv_plugin::discover();
    for p in &plugins {
        for d in p.devices() {
            println!(
                "{:<9} {:<32}{:>7}  {}",
                format!("plugin:{}:{}", p.name, d.index),
                format!("{} ({})", d.name, d.api),
                "-",
                ["none", "slow", "full rate"][d.fp64.min(2) as usize]
            );
        }
    }
    for e in errors {
        println!("plugin error: {e}");
    }
    println!();
    println!(
        "backend search path: {}",
        sv_plugin::search_dirs().iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", ")
    );
    match sv_geom::find_gmsh() {
        Some(p) => println!("geometry worker: gmsh {} ({})", sv_geom::gmsh_version().unwrap_or_default(), p.display()),
        None => println!("geometry worker: gmsh NOT FOUND (CAD/STL import disabled)"),
    }
    Ok(true)
}

fn write_case_vtu(dir: &Path, out: &CaseOutput) -> Result<PathBuf> {
    let sol = &out.solution;
    let stress: Vec<f64> = sol.stress.iter().flatten().copied().collect();
    let path = dir.join(format!("{}.vtu", out.report.case));
    write_vtu(
        &path,
        &out.mesh,
        &[
            PointField {
                name: "displacement",
                components: 3,
                component_names: &["ux", "uy", "uz"],
                data: &sol.displacement,
            },
            PointField { name: "von_mises", components: 1, component_names: &[], data: &sol.von_mises },
            PointField {
                name: "stress",
                components: 6,
                component_names: &["sxx", "syy", "szz", "sxy", "syz", "szx"],
                data: &stress,
            },
        ],
    )
    .with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

fn verify(out: &Path, only: Option<&str>, convergence: bool, refine: usize, json: bool) -> Result<bool> {
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let cases = sv_verify::all_cases(refine);
    let selected: Vec<_> = cases.iter().filter(|(name, _)| only.is_none_or(|o| o == *name)).collect();
    if selected.is_empty() {
        bail!(
            "unknown case '{}'; available: {}",
            only.unwrap_or(""),
            cases.iter().map(|c| c.0).collect::<Vec<_>>().join(", ")
        );
    }
    let mut pass = true;
    let mut reports = Vec::new();
    for (_, run) in selected {
        let o = run();
        write_case_vtu(out, &o)?;
        std::fs::write(out.join(format!("{}.json", o.report.case)), serde_json::to_string_pretty(&o.report)?)?;
        if !json {
            print_report(&o.report);
        }
        pass &= o.report.pass;
        reports.push(o.report);
    }

    if convergence {
        let case = Cantilever::default();
        if !json {
            println!(
                "mesh refinement study: cantilever tip deflection (reference {:.6} mm)",
                case.reference_tip_deflection()
            );
            println!(
                "{:>10} {:>10} {:>12} {:>10} {:>9} {:>9}",
                "cells", "dofs", "uz (mm)", "error", "ZZ est.", "time (s)"
            );
        }
        let mut rows = Vec::new();
        for n in [10, 20, 40, 80] {
            let s = (n / 10).max(1);
            let r = Cantilever { cells: [n, s, s], ..case }.run().report;
            let c = &r.checks[0];
            if !json {
                println!(
                    "{:>10} {:>10} {:>12.6} {:>9.3}% {:>8.2}% {:>9.3}",
                    format!("{n}x{s}x{s}"),
                    r.mesh.dofs,
                    c.computed,
                    100.0 * c.rel_error,
                    100.0 * r.error_estimate,
                    r.timings.total_s()
                );
            }
            pass &= r.solver.converged;
            rows.push(r);
        }
        std::fs::write(out.join("cantilever_convergence.json"), serde_json::to_string_pretty(&rows)?)?;
        if !json {
            println!();
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    } else {
        let n_pass = reports.iter().filter(|r| r.pass).count();
        println!("verification: {n_pass}/{} cases pass; results in {}", reports.len(), out.display());
    }
    Ok(pass)
}

fn print_report(r: &CaseReport) {
    println!("== {} ==", r.case);
    println!("  {}", r.description);
    println!("  reference: {}", r.reference);
    println!(
        "  mesh: {} nodes, {} {} elements, {} DOF | {} | {} it, res {:.1e} | ZZ error {:.2}% | {:.3} s",
        r.mesh.nodes,
        r.mesh.elements,
        r.mesh.element_type,
        r.mesh.dofs,
        r.solver.method,
        r.solver.iterations,
        r.solver.rel_residual,
        100.0 * r.error_estimate,
        r.timings.total_s()
    );
    for c in &r.checks {
        println!(
            "  {:<4} {:<52} {:>12.5} {:<3} ref {:>12.5}  err {:>7.3}%  (tol {})",
            if c.pass { "PASS" } else { "FAIL" },
            c.name,
            c.computed,
            c.unit,
            c.reference,
            100.0 * c.rel_error,
            pct(c.tolerance)
        );
    }
    println!();
}

fn pct(x: f64) -> String {
    if x >= 1e-3 { format!("{}%", (1e5 * x).round() / 1e3) } else { format!("{:.0e}", x) }
}
