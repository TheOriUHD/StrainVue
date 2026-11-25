//! Thermal and buckling studies, built on the static solver.

use crate::study::{Analysis, Study, ThermalBcSpec};
use crate::{Extremum, MeshSummary, ProcessSummary, RunOutput, Units, prepare, process, select_faces};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use sv_fem::thermal::{ThermalBc, solve_thermal};
use sv_mesh::Mesh;

// ---------- thermal ----------

#[derive(Clone, Debug, Serialize)]
pub struct HeatFlow {
    pub name: String,
    /// Heat entering the part through this boundary (W); negative = leaving.
    pub watts: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ThermalSummary {
    pub strainvue_version: &'static str,
    pub study: String,
    pub analysis: &'static str,
    pub material: crate::ResolvedMaterial,
    pub mesh: MeshSummary,
    pub min_temperature: Extremum,
    pub max_temperature: Extremum,
    pub heat_flows: Vec<HeatFlow>,
    /// |Σ heat flows| / Σ |heat flows|: 0 for a balanced steady state.
    pub heat_balance_error: f64,
    pub reference_temperature: f64,
    pub solve_s: f64,
    pub iterations: usize,
    /// Thermal stress results (when constraints are defined and `thermal.stress`).
    pub stress: Option<crate::StaticResults>,
    pub warnings: Vec<String>,
    pub pass: bool,
}

pub struct ThermalOutput {
    pub summary: ThermalSummary,
    pub mesh: Mesh,
    pub temperature: Vec<f64>,
    pub flux: Vec<[f64; 3]>,
    /// Static run with thermal strain (and any mechanical loads).
    pub stress: Option<RunOutput>,
}

pub fn run_thermal_with_mesh(study: &Study, mesh: Mesh) -> Result<ThermalOutput> {
    if study.thermal_bcs.is_empty() {
        bail!("a thermal study needs at least one [[thermal_bc]] (temperature, heat or convection)");
    }
    let mat = crate::resolve_material(&study.material)?;
    let k_si = mat.conductivity.context("thermal analysis needs a material conductivity")?;
    let boundary = mesh.boundary_faces();
    let mut bcs = Vec::new();
    let mut names = Vec::new();
    for (i, b) in study.thermal_bcs.iter().enumerate() {
        let (name, on) = match b {
            ThermalBcSpec::Temperature { name, on, .. }
            | ThermalBcSpec::Heat { name, on, .. }
            | ThermalBcSpec::Convection { name, on, .. } => (name, on),
        };
        let label = name.clone().unwrap_or_else(|| format!("thermal {}", i + 1));
        let faces = select_faces(&mesh, &boundary, on)?;
        if faces.is_empty() {
            bail!("{label}: selection matches no boundary faces");
        }
        bcs.push(match b {
            ThermalBcSpec::Temperature { value, .. } => ThermalBc::Temperature { faces, value: *value },
            ThermalBcSpec::Heat { power, .. } => ThermalBc::Heat { faces, power: *power },
            // W/(m²·K) → W/(mm²·K)
            ThermalBcSpec::Convection { h, ambient, .. } => {
                ThermalBc::Convection { faces, h: h * 1e-6, ambient: *ambient }
            }
        });
        names.push(label);
    }
    let has_fixed_or_convection = bcs.iter().any(|b| !matches!(b, ThermalBc::Heat { .. }));
    if !has_fixed_or_convection {
        bail!("heat inputs alone have no steady state: add a temperature or convection boundary");
    }
    // Process: FDM infill conducts in proportion to its density.
    let pm = process::build(&mesh, &mat, study.process.as_ref())?;
    let infill =
        study.process.as_ref().filter(|p| p.kind == crate::study::ProcessKind::Fdm).map_or(1.0, |p| p.infill_density);
    let k: Vec<f64> = pm
        .field
        .of_element
        .iter()
        .map(|&z| k_si * 1e-3 * if pm.zones.len() > 1 && z == 1 { infill } else { 1.0 })
        .collect();
    let opts = sv_fem::solver::PcgOptions { rel_tol: study.solver.tolerance, max_iter: study.solver.max_iterations };
    let sol = solve_thermal(&mesh, &k, &bcs, &opts, &Default::default());

    let ext = |(node, value): (usize, f64)| Extremum { value, node, location: mesh.nodes[node] };
    let argmax = |v: &mut dyn Iterator<Item = f64>| {
        v.enumerate().fold((0, f64::NEG_INFINITY), |a, (i, x)| if x > a.1 { (i, x) } else { a })
    };
    let max_t = ext(argmax(&mut sol.temperature.iter().copied()));
    let mut min_t = ext(argmax(&mut sol.temperature.iter().map(|t| -t)));
    min_t.value = -min_t.value;
    let total: f64 = sol.heat_flows.iter().sum();
    let scale: f64 = sol.heat_flows.iter().map(|q| q.abs()).sum::<f64>().max(1e-300);
    let mut warnings = Vec::new();
    if !sol.stats.converged {
        warnings.push("thermal solver did not converge".into());
    }
    let reference = study.thermal.reference_temperature;

    let stress = if study.thermal.stress && !study.constraints.is_empty() {
        let dt: Vec<f64> = sol.temperature.iter().map(|t| t - reference).collect();
        let mut s = study.clone();
        s.study.analysis = Analysis::Static;
        Some(crate::run_static_inner(&s, mesh.clone(), Some(dt))?)
    } else {
        if study.thermal.stress {
            warnings.push("no constraints: thermal stresses not computed (free expansion is stress-free)".into());
        }
        None
    };
    let summary = ThermalSummary {
        strainvue_version: env!("CARGO_PKG_VERSION"),
        study: study.study.name.clone(),
        analysis: "steady-state thermal",
        material: mat,
        mesh: MeshSummary {
            element_type: "TET10",
            nodes: mesh.nodes.len(),
            elements: mesh.tets.len(),
            dofs: mesh.nodes.len(),
            nonzeros: 0,
        },
        min_temperature: min_t,
        max_temperature: max_t,
        heat_flows: names.into_iter().zip(&sol.heat_flows).map(|(name, &watts)| HeatFlow { name, watts }).collect(),
        heat_balance_error: total.abs() / scale,
        reference_temperature: reference,
        solve_s: sol.solve_s,
        iterations: sol.stats.iterations,
        stress: stress.as_ref().map(|r| r.summary.results.clone()),
        pass: sol.stats.converged && stress.as_ref().is_none_or(|r| r.summary.pass),
        warnings,
    };
    Ok(ThermalOutput { summary, mesh, temperature: sol.temperature, flux: sol.flux, stress })
}

// ---------- buckling ----------

#[derive(Clone, Debug, Serialize)]
pub struct BucklingSummary {
    pub strainvue_version: &'static str,
    pub study: String,
    pub analysis: &'static str,
    pub units: Units,
    pub process: ProcessSummary,
    /// Load multipliers at which the structure buckles (ascending). Empty: no buckling under these loads.
    pub load_factors: Vec<f64>,
    /// Static results of the applied loads.
    pub static_results: crate::StaticResults,
    pub solve_s: f64,
    pub iterations: usize,
    pub warnings: Vec<String>,
    pub pass: bool,
}

pub struct BucklingOutput {
    pub summary: BucklingSummary,
    pub static_run: RunOutput,
    pub modes: Vec<Vec<f64>>,
}

pub fn run_buckling_with_mesh(study: &Study, mesh: Mesh) -> Result<BucklingOutput> {
    if study.loads.is_empty() {
        bail!("a buckling study needs loads (buckling is a multiple of the applied loads)");
    }
    let mut s = study.clone();
    s.study.analysis = Analysis::Static;
    let static_run = crate::run_static_inner(&s, mesh, None)?;
    let p = prepare(study, static_run.prepared.mesh.clone())?;
    let sol = sv_fem::buckling::solve_buckling(
        &p.mesh,
        &static_run.process.field,
        &p.dirichlet,
        &static_run.solution.displacement,
        study.buckling.modes.clamp(1, 20),
        &Default::default(),
    )?;
    let mut warnings = static_run.summary.warnings.clone();
    if sol.factors.is_empty() {
        warnings.push("no compressive instability found: these loads do not buckle the part".into());
    }
    if sol.factors.first().is_some_and(|&f| f < 1.0) {
        warnings.push(format!("buckles below the applied load (factor {:.2})", sol.factors[0]));
    }
    let summary = BucklingSummary {
        strainvue_version: env!("CARGO_PKG_VERSION"),
        study: study.study.name.clone(),
        analysis: "linear buckling",
        units: crate::UNITS,
        process: static_run.summary.process.clone(),
        load_factors: sol.factors.clone(),
        static_results: static_run.summary.results.clone(),
        solve_s: sol.stats.solve_s,
        iterations: sol.stats.iterations,
        pass: sol.factors.first().is_none_or(|&f| f >= 1.0),
        warnings,
    };
    Ok(BucklingOutput { summary, static_run, modes: sol.modes })
}

pub fn write_thermal_outputs(out_dir: &std::path::Path, run: &ThermalOutput) -> Result<Vec<std::path::PathBuf>> {
    use sv_io::vtu::{PointField, write_vtu};
    std::fs::create_dir_all(out_dir)?;
    let flux: Vec<f64> = run.flux.iter().flatten().copied().collect();
    let mut paths = vec![];
    let tpath = out_dir.join("temperature.vtu");
    write_vtu(
        &tpath,
        &run.mesh,
        &[
            PointField { name: "temperature", components: 1, component_names: &[], data: &run.temperature },
            PointField { name: "heat_flux", components: 3, component_names: &["qx", "qy", "qz"], data: &flux },
        ],
    )?;
    paths.push(tpath);
    if let Some(s) = &run.stress {
        paths.extend(crate::write_outputs(out_dir, s)?);
    }
    Ok(paths)
}

pub fn write_buckling_outputs(out_dir: &std::path::Path, run: &BucklingOutput) -> Result<Vec<std::path::PathBuf>> {
    use sv_io::vtu::{PointField, write_vtu};
    let mut paths = crate::write_outputs(out_dir, &run.static_run)?;
    let names: Vec<String> = (1..=run.modes.len()).map(|i| format!("buckling_mode_{i}")).collect();
    let fields: Vec<PointField> = run
        .modes
        .iter()
        .zip(&names)
        .map(|(m, n)| PointField { name: n, components: 3, component_names: &["ux", "uy", "uz"], data: m })
        .collect();
    let p = out_dir.join("buckling_modes.vtu");
    write_vtu(&p, &run.static_run.prepared.mesh, &fields)?;
    paths.push(p);
    Ok(paths)
}
