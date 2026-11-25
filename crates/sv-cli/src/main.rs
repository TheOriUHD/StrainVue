//! `sv`: the StrainVue command-line interface.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use sv_io::vtu::{PointField, write_vtu};
use sv_verify::{Cantilever, CaseReport};

#[derive(Parser)]
#[command(name = "sv", version, about = "StrainVue: local structural simulation")]
struct Cli {
    /// Worker threads (default: all logical cores).
    #[arg(long, global = true)]
    threads: Option<usize>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List compute devices available to StrainVue.
    Devices,
    /// Run verification cases against analytical solutions.
    Verify {
        /// Output directory for VTU results and JSON reports.
        #[arg(long, default_value = "out")]
        out: PathBuf,
        /// Cells along the cantilever length (cross-section uses length/10).
        #[arg(long, default_value_t = 40)]
        cells: usize,
        /// Also run a mesh refinement study.
        #[arg(long)]
        convergence: bool,
        /// Print the JSON report to stdout instead of the table.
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
        Command::Devices => {
            println!("backend   device                          threads  fp64");
            println!(
                "cpu       {:<32}{:>7}  native",
                format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
                rayon::current_num_threads()
            );
            println!("\nGPU backends (Metal, CUDA, HIP, SYCL, Vulkan) arrive in Phase 4.");
            Ok(true)
        }
        Command::Verify { out, cells, convergence, json } => verify(&out, cells, convergence, json),
    }
}

fn verify(out: &Path, cells: usize, convergence: bool, json: bool) -> Result<bool> {
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let section = (cells / 10).max(1);
    let case = Cantilever { cells: [cells, section, section], ..Default::default() };
    let (report, mesh, sol) = case.run();

    let vtu = out.join("cantilever.vtu");
    write_vtu(
        &vtu,
        &mesh,
        &[
            PointField { name: "displacement", components: 3, component_names: &["ux", "uy", "uz"], data: &sol.displacement },
            PointField { name: "von_mises", components: 1, component_names: &[], data: &sol.von_mises },
            PointField {
                name: "stress",
                components: 6,
                component_names: &["sxx", "syy", "szz", "sxy", "syz", "szx"],
                data: &sol.stress.iter().flatten().copied().collect::<Vec<_>>(),
            },
        ],
    )
    .with_context(|| format!("writing {}", vtu.display()))?;
    let report_path = out.join("cantilever.json");
    std::fs::write(&report_path, serde_json::to_string_pretty(&report)?)?;

    let mut pass = report.pass;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_report(&report);
        println!("results: {}  report: {}", vtu.display(), report_path.display());
    }

    if convergence {
        if !json {
            println!("\nmesh refinement study (tip deflection, reference {:.6} mm)", case.reference_tip_deflection());
            println!("{:>8} {:>10} {:>12} {:>10} {:>9}", "cells", "dofs", "uz (mm)", "error", "time (s)");
        }
        let mut rows = Vec::new();
        for n in [10, 20, 40, 80] {
            let s = (n / 10).max(1);
            let (r, _, _) = Cantilever { cells: [n, s, s], ..case }.run();
            let c = &r.checks[0];
            if !json {
                println!("{:>8} {:>10} {:>12.6} {:>9.3}% {:>9.3}", format!("{n}x{s}x{s}"), r.mesh.dofs, c.computed, 100.0 * c.rel_error, r.timings.total_s());
            }
            pass &= r.solver.converged;
            rows.push(r);
        }
        std::fs::write(out.join("cantilever_convergence.json"), serde_json::to_string_pretty(&rows)?)?;
    }
    Ok(pass)
}

fn print_report(r: &CaseReport) {
    println!("StrainVue verification: {}", r.case);
    println!("  {}", r.description);
    println!("  reference: {}", r.reference);
    println!(
        "  mesh: {} nodes, {} {} elements, {} DOF, {} nonzeros, {} colours",
        r.mesh.nodes, r.mesh.elements, r.mesh.element_type, r.mesh.dofs, r.mesh.nonzeros, r.mesh.element_colors
    );
    println!(
        "  solver: {}, {} iterations, relative residual {:.2e}, {}",
        r.solver.method,
        r.solver.iterations,
        r.solver.rel_residual,
        if r.solver.converged { "converged" } else { "NOT CONVERGED" }
    );
    let t = &r.timings;
    println!(
        "  time ({} threads): setup {:.3}s, assembly {:.3}s, BCs {:.3}s, solve {:.3}s, post {:.3}s, total {:.3}s",
        r.threads, t.setup_s, t.assembly_s, t.boundary_conditions_s, t.solve_s, t.post_s, t.total_s()
    );
    println!();
    println!("  {:<42} {:>14} {:>14} {:>9} {:>7}  result", "check", "computed", "reference", "error", "tol");
    for c in &r.checks {
        println!(
            "  {:<42} {:>10.6} {:<3} {:>10.6} {:<3} {:>8.4}% {:>6.2}%  {}",
            c.name,
            c.computed,
            c.unit,
            c.reference,
            c.unit,
            100.0 * c.rel_error,
            100.0 * c.tolerance,
            if c.pass { "PASS" } else { "FAIL" }
        );
    }
    println!("\n  overall: {}\n", if r.pass { "PASS" } else { "FAIL" });
}
