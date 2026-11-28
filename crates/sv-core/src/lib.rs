//! StrainVue study model: turns a study file into a mesh, boundary conditions
//! and loads, runs the solver, and produces a machine-readable summary.

pub mod analyses;
pub mod bolts;
pub mod contact;
pub mod loadtest;
pub mod materials;
pub mod mesh_cache;
pub mod orient;
pub mod printers;
pub mod process;
pub mod project;
pub mod study;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::path::{Path, PathBuf};
use study::{Constraint, Geometry, Load, MaterialSpec, Selector, Study};
use sv_fem::bc::{self, Dirichlet};
use sv_fem::material::Isotropic;
use sv_fem::solver::{PcgOptions, SolveStats};
use sv_fem::{SolverOptions, StaticSolution, Timings};
use sv_mesh::{BoundaryFace, Mesh, Point, box_tet4, mapped_tet10, to_tet10};

/// A material with every property resolved.
#[derive(Clone, Debug, Serialize)]
pub struct ResolvedMaterial {
    pub name: String,
    pub youngs: f64,
    pub poisson: f64,
    #[serde(rename = "yield")]
    pub yield_strength: Option<f64>,
    pub ultimate: Option<f64>,
    pub density: Option<f64>,
    pub youngs_z: Option<f64>,
    pub strength_z: Option<f64>,
    pub fiber_filled: bool,
    /// W/(m·K).
    pub conductivity: Option<f64>,
    /// 1/K.
    pub expansion: Option<f64>,
    pub source: Option<String>,
}

pub fn resolve_material(spec: &MaterialSpec) -> Result<ResolvedMaterial> {
    let base = match &spec.name {
        Some(n) => Some(materials::find(n).with_context(|| format!("unknown material '{n}' (see `sv materials`)"))?),
        None => None,
    };
    let youngs = spec.youngs.or(base.map(|m| m.youngs)).context("material needs `youngs` (MPa) or a library `name`")?;
    let poisson = spec.poisson.or(base.map(|m| m.poisson)).context("material needs `poisson` or a library `name`")?;
    if youngs <= 0.0 || !(-1.0..0.5).contains(&poisson) {
        bail!("invalid material: youngs must be > 0 and poisson in (-1, 0.5)");
    }
    Ok(ResolvedMaterial {
        name: base.map_or_else(|| "custom".to_string(), |m| m.name.to_string()),
        youngs,
        poisson,
        yield_strength: spec.yield_strength.or(base.map(|m| m.yield_strength)),
        ultimate: spec.ultimate.or(base.map(|m| m.ultimate)),
        density: spec.density.or(base.map(|m| m.density)),
        youngs_z: spec.youngs_z.or(base.and_then(|m| m.youngs_z)),
        strength_z: spec.strength_z.or(base.and_then(|m| m.strength_z)),
        fiber_filled: base.is_some_and(|m| m.fiber_filled),
        conductivity: spec.conductivity.or(base.map(|m| m.conductivity)),
        expansion: spec.expansion.or(base.map(|m| m.expansion)),
        source: base.map(|m| m.source.to_string()),
    })
}

/// The study's material at its working temperature (`[environment]`): stiffness and
/// strengths scaled by `materials::retention`.
pub fn resolve_material_for(study: &Study) -> Result<ResolvedMaterial> {
    let mut m = resolve_material(&study.material)?;
    if let Some((_, r, _)) = environment_retention(study)
        && r < 1.0
    {
        m.youngs *= r;
        m.youngs_z = m.youngs_z.map(|v| v * r);
        m.yield_strength = m.yield_strength.map(|v| v * r);
        m.ultimate = m.ultimate.map(|v| v * r);
        m.strength_z = m.strength_z.map(|v| v * r);
    }
    Ok(m)
}

/// For a study at a working temperature: (temperature, share of stiffness and strength
/// left, the material's softening temperature). `None` at room temperature or for a
/// custom material.
pub fn environment_retention(study: &Study) -> Option<(f64, f64, Option<f64>)> {
    let t = study.environment.temperature?;
    let m = materials::find(study.material.name.as_deref()?)?;
    Some((t, materials::retention(m, t), materials::softening_temperature(m)))
}

/// Feature angle used to split generated and STL meshes into selectable regions.
pub const FEATURE_ANGLE_DEG: f64 = 30.0;

/// Build the analysis mesh for a study. `base` is the study file's directory.
/// Meshes without CAD face groups get `region:<k>` groups from feature-angle segmentation.
pub fn build_mesh(study: &Study, base: &Path) -> Result<Mesh> {
    let mut mesh = build_unplaced_mesh(study, base)?;
    apply_splits(&mut mesh, &study.mesh.splits);
    Ok(place_mesh(mesh, &study.placement))
}

/// The boundary faces (corner keys) of group `face` whose centre lies within `radius` of
/// `center`.
pub fn split_part(mesh: &Mesh, face: &str, center: [f64; 3], radius: f64) -> Vec<[u32; 3]> {
    let Some(g) = mesh.groups.iter().find(|g| g.name == face) else { return Vec::new() };
    let r2 = radius * radius;
    g.faces
        .iter()
        .filter(|k| {
            let c = [0, 1, 2].map(|a| k.iter().map(|&n| mesh.nodes[n as usize][a]).sum::<f64>() / 3.0);
            (0..3).map(|a| (c[a] - center[a]).powi(2)).sum::<f64>() <= r2
        })
        .copied()
        .collect()
}

/// Split faces as the study says (on the mesh before placement; see [`study::FaceSplit`]).
/// A split whose face is gone (remeshed differently) or that would take all or nothing of
/// it is skipped.
pub fn apply_splits(mesh: &mut Mesh, splits: &[study::FaceSplit]) {
    for s in splits {
        let part = split_part(mesh, &s.face, s.center, s.radius);
        let Some(gi) = mesh.groups.iter().position(|g| g.name == s.face) else { continue };
        if part.is_empty() || part.len() == mesh.groups[gi].faces.len() {
            continue;
        }
        for k in &part {
            mesh.groups[gi].faces.remove(k);
        }
        match mesh.groups.iter().position(|g| g.name == s.name) {
            Some(t) => mesh.groups[t].faces.extend(part),
            None => mesh.groups.push(sv_mesh::FaceGroup { name: s.name.clone(), faces: part.into_iter().collect() }),
        }
    }
}

/// The mesh as the geometry describes it, with face groups, before the placement.
pub fn build_unplaced_mesh(study: &Study, base: &Path) -> Result<Mesh> {
    let mut mesh = build_raw_mesh(study, base)?;
    mesh.ensure_face_groups(FEATURE_ANGLE_DEG);
    Ok(mesh)
}

/// Move a mesh to where the placement puts it (rigid: face groups are unchanged).
pub fn place_mesh(mut mesh: Mesh, placement: &study::Placement) -> Mesh {
    if !placement.is_identity() {
        use rayon::prelude::*;
        mesh.nodes.par_iter_mut().for_each(|p| *p = placement.apply(*p));
    }
    mesh
}

fn build_raw_mesh(study: &Study, base: &Path) -> Result<Mesh> {
    match &study.geometry {
        Geometry::Box { size, cells } => {
            if size.iter().any(|&s| s <= 0.0) || cells.contains(&0) {
                bail!("box geometry needs positive size and at least one cell per axis");
            }
            Ok(to_tet10(&box_tet4(*size, *cells)))
        }
        Geometry::Tube { inner_radius, outer_radius, length, cells } => {
            let (a, b, l) = (*inner_radius, *outer_radius, *length);
            if !(a > 0.0 && b > a && l > 0.0) {
                bail!("tube needs 0 < inner_radius < outer_radius and length > 0");
            }
            Ok(weld(mapped_tet10(*cells, |q| {
                let r = a + (b - a) * q[0];
                let th = std::f64::consts::TAU * q[1];
                [r * th.cos(), r * th.sin(), l * q[2]]
            })))
        }
        Geometry::File { path } => {
            let p = if path.is_absolute() { path.clone() } else { base.join(path) };
            load_geometry_merged(&p, study.mesh.size, study.mesh.merge_gap)
                .with_context(|| format!("loading geometry {}", p.display()))
        }
    }
}

/// Load a mesh file directly, or mesh a CAD/STL file with the sv-geom worker.
pub fn load_geometry(path: &Path, size: f64) -> Result<Mesh> {
    load_geometry_merged(path, size, 0.0)
}

/// [`load_geometry`], fusing separate solids that are at most `merge_gap` apart (0 = off).
pub fn load_geometry_merged(path: &Path, size: f64, merge_gap: f64) -> Result<Mesh> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "msh" => sv_mesh::msh::read(path).map_err(|e| anyhow::anyhow!("{e}")),
        "step" | "stp" | "iges" | "igs" | "brep" | "stl" | "3mf" => {
            // Same file, same size: reuse the mesh from the last import.
            let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            if let Some(m) = mesh_cache::get(&bytes, size, merge_gap) {
                return Ok(m);
            }
            let mut m = sv_geom::mesh_file(path, &sv_geom::MeshOptions { size, merge_gap, ..Default::default() })?;
            straighten_inverted(&mut m);
            mesh_cache::put(&bytes, size, merge_gap, &m);
            Ok(m)
        }
        _ => {
            bail!("unsupported geometry file type '.{ext}' (use .step, .iges, .brep, .stl, .3mf or .msh)")
        }
    }
}

/// Carry face picks (`face:<id>` groups in supports and loads) over to a new mesh of the
/// same part whose faces are numbered differently (re-meshed with bodies merged, or a
/// re-exported file). A new face takes over a pick when it lies on the picked faces, or
/// the picked faces lie on it (a face that grew because bodies fused). Returns the picks
/// that found no new face.
pub fn remap_face_picks(study: &mut Study, old: &Mesh, new: &Mesh) -> Vec<String> {
    use std::collections::HashMap;
    // (centroid, unit normal, edge length) per face of a group.
    type Faces = Vec<([f64; 3], [f64; 3], f64)>;
    let faces = |m: &Mesh, name: &str| -> Faces {
        let Some(g) = m.groups.iter().find(|g| g.name == name) else { return Vec::new() };
        g.faces
            .iter()
            .map(|f| {
                let p = f.map(|v| m.nodes[v as usize]);
                let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
                let v = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-300);
                let c = [0, 1, 2].map(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
                let e = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
                (c, n.map(|x| x / l), e)
            })
            .collect()
    };
    // Share of `a`'s faces that sit on `b` (a face of b close by, facing the same way).
    let on = |a: &Faces, b: &Faces, tol: f64| -> f64 {
        if a.is_empty() || b.is_empty() {
            return 0.0;
        }
        let hit = a
            .iter()
            .filter(|(c, n, _)| {
                b.iter().any(|(c2, n2, _)| {
                    let d = (0..3).map(|k| (c[k] - c2[k]).powi(2)).sum::<f64>();
                    d < tol * tol && n[0] * n2[0] + n[1] * n2[1] + n[2] * n2[2] > 0.9
                })
            })
            .count();
        hit as f64 / a.len() as f64
    };
    let new_groups: Vec<(String, Faces)> = new.groups.iter().map(|g| (g.name.clone(), faces(new, &g.name))).collect();
    let mut map: HashMap<String, Option<Vec<String>>> = HashMap::new();
    let mut resolve = |name: &str| -> Option<Vec<String>> {
        map.entry(name.to_string())
            .or_insert_with(|| {
                let o = faces(old, name);
                if o.is_empty() {
                    return None;
                }
                let h = o.iter().map(|f| f.2).sum::<f64>() / o.len() as f64;
                let tol = 1.5 * h;
                let hits: Vec<String> = new_groups
                    .iter()
                    .filter(|(_, g)| on(g, &o, tol) > 0.8 || on(&o, g, tol) > 0.8)
                    .map(|(n, _)| n.clone())
                    .collect();
                (!hits.is_empty()).then_some(hits)
            })
            .clone()
    };
    let mut lost = Vec::new();
    let mut fix = |sel: &mut study::Selector, lost: &mut Vec<String>| {
        let names = match sel {
            study::Selector::Group(g) => vec![g.clone()],
            study::Selector::Groups(v) => v.clone(),
            _ => return,
        };
        let mut out: Vec<String> = Vec::new();
        for n in &names {
            match resolve(n) {
                Some(v) => out.extend(v),
                None => lost.push(n.clone()),
            }
        }
        out.sort();
        out.dedup();
        *sel = study::Selector::Groups(out);
    };
    for c in &mut study.constraints {
        fix(c.selector_mut(), &mut lost);
    }
    for l in &mut study.loads {
        if let Some(sel) = l.selector_mut() {
            fix(sel, &mut lost);
        }
    }
    lost
}

/// Gmsh's curved (second-order) elements sometimes fold over at thin features: the
/// mid-edge nodes are pulled onto the curved surface so far that the element turns
/// inside out somewhere, and the solve stops with "element is inverted". Straighten the
/// edges of just those elements (mid-edge nodes back to the edge midpoints), which is
/// always valid while the straight tetrahedron is, at the cost of a hair of curvature
/// there. Returns how many elements were straightened.
pub fn straighten_inverted(mesh: &mut Mesh) -> usize {
    let pts: Vec<[f64; 3]> = sv_fem::tet10::GAUSS4.iter().map(|g| g.0).chain(sv_fem::tet10::NODE_NATURAL).collect();
    let mut fixed = 0;
    for _ in 0..4 {
        let mut changed = 0;
        for e in 0..mesh.tets.len() {
            let x = mesh.element_coords(e);
            // Straight-sided Jacobian (6 × volume) as the reference scale.
            let d = |a: usize| [x[a][0] - x[0][0], x[a][1] - x[0][1], x[a][2] - x[0][2]];
            let (a, b, c) = (d(1), d(2), d(3));
            let lin = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]);
            if lin <= 0.0 {
                continue; // a flat or inverted straight tet cannot be fixed here
            }
            let bad = pts.iter().any(|&p| sv_fem::tet10::gradients(&x, p).1 < 0.05 * lin);
            if !bad {
                continue;
            }
            let t = mesh.tets[e];
            for (k, (i, j)) in sv_mesh::TET10_EDGES.iter().enumerate() {
                let (pi, pj) = (mesh.nodes[t[*i] as usize], mesh.nodes[t[*j] as usize]);
                mesh.nodes[t[4 + k] as usize] = [0.5 * (pi[0] + pj[0]), 0.5 * (pi[1] + pj[1]), 0.5 * (pi[2] + pj[2])];
            }
            changed += 1;
        }
        fixed += changed;
        if std::env::var_os("STRAINVUE_DEBUG").is_some() {
            eprintln!("straighten: pass straightened {changed} elements");
        }
        if changed == 0 {
            break;
        }
    }
    fixed
}

/// Merge coincident nodes (e.g. the seam of a closed mapped mesh).
pub fn weld(mut mesh: Mesh) -> Mesh {
    let (lo, hi) = mesh.bbox();
    let diag = ((0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>()).sqrt();
    let tol = 1e-9 * diag.max(1e-300);
    let key = |p: &Point| p.map(|v| (v / tol).round() as i64);
    let mut map = std::collections::HashMap::with_capacity(mesh.nodes.len());
    let mut new_nodes = Vec::with_capacity(mesh.nodes.len());
    let remap: Vec<u32> = mesh
        .nodes
        .iter()
        .map(|p| {
            *map.entry(key(p)).or_insert_with(|| {
                new_nodes.push(*p);
                (new_nodes.len() - 1) as u32
            })
        })
        .collect();
    for t in &mut mesh.tets {
        for n in t.iter_mut() {
            *n = remap[*n as usize];
        }
    }
    mesh.nodes = new_nodes;
    mesh
}

fn tolerance(mesh: &Mesh) -> f64 {
    let (lo, hi) = mesh.bbox();
    1e-6 * ((0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>()).sqrt()
}

/// Boundary faces matching a selector.
pub fn select_faces(mesh: &Mesh, boundary: &[BoundaryFace], sel: &Selector) -> Result<Vec<BoundaryFace>> {
    let tol = tolerance(mesh);
    let inside = |f: &BoundaryFace, pred: &dyn Fn(Point) -> bool| f.nodes.iter().all(|&n| pred(mesh.nodes[n as usize]));
    let faces: Vec<BoundaryFace> = match sel {
        Selector::All => boundary.to_vec(),
        Selector::Plane { axis, value } => {
            let a = axis.index();
            boundary.iter().filter(|f| inside(f, &|p| (p[a] - value).abs() <= tol)).copied().collect()
        }
        Selector::Box { min, max } => boundary
            .iter()
            .filter(|f| inside(f, &|p| (0..3).all(|a| p[a] >= min[a] - tol && p[a] <= max[a] + tol)))
            .copied()
            .collect(),
        Selector::Cylinder { point, direction, radius } => {
            let dn = (direction.iter().map(|v| v * v).sum::<f64>()).sqrt();
            if dn == 0.0 {
                bail!("cylinder selector needs a nonzero direction");
            }
            let d = direction.map(|v| v / dn);
            let dist = |p: Point| {
                let v = [p[0] - point[0], p[1] - point[1], p[2] - point[2]];
                let t = v[0] * d[0] + v[1] * d[1] + v[2] * d[2];
                ((0..3).map(|i| (v[i] - t * d[i]).powi(2)).sum::<f64>()).sqrt()
            };
            let rtol = tol.max(1e-4 * radius);
            boundary.iter().filter(|f| inside(f, &|p| (dist(p) - radius).abs() <= rtol)).copied().collect()
        }
        Selector::Group(name) => select_groups(mesh, boundary, std::slice::from_ref(name))?,
        Selector::Groups(names) => select_groups(mesh, boundary, names)?,
    };
    Ok(faces)
}

fn select_groups(mesh: &Mesh, boundary: &[BoundaryFace], names: &[String]) -> Result<Vec<BoundaryFace>> {
    let groups = names
        .iter()
        .map(|name| {
            mesh.groups
                .iter()
                .find(|g| &g.name == name)
                .with_context(|| format!("no surface group '{name}' (available: {})", group_list(mesh)))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(boundary.iter().filter(|f| groups.iter().any(|g| g.faces.contains(&f.key()))).copied().collect())
}

fn group_list(mesh: &Mesh) -> String {
    if mesh.groups.is_empty() {
        return "none".into();
    }
    mesh.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", ")
}

fn face_nodes(faces: &[BoundaryFace]) -> Vec<usize> {
    let mut v: Vec<usize> = faces.iter().flat_map(|f| f.nodes.iter().map(|&n| n as usize)).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Mesh, boundary conditions and load vector ready to solve.
pub struct Prepared {
    pub mesh: Mesh,
    pub material: ResolvedMaterial,
    pub dirichlet: Dirichlet,
    pub load: Vec<f64>,
    /// (name, constrained DOFs) per constraint, for reaction reporting.
    pub constraint_dofs: Vec<(String, Vec<usize>)>,
    /// (name, resultant force) per load.
    pub applied: Vec<(String, [f64; 3])>,
    /// Bolts found in constraints and loads (for display and reporting).
    pub bolts: Vec<BoltInfo>,
    /// Setup problems worth telling the user (e.g. a load on a held face).
    pub warnings: Vec<String>,
}

/// A bolt placed in a hole, for display: head side, washer size, and whether it is a support.
#[derive(Clone, Debug, Serialize)]
pub struct BoltInfo {
    pub name: String,
    pub hole: bolts::Hole,
    pub washer_diameter: f64,
    /// Head (and washer) at the hole end (+axis) instead of the start.
    pub head_at_end: bool,
    pub support: bool,
}

pub fn prepare(study: &Study, mesh: Mesh) -> Result<Prepared> {
    let material = resolve_material_for(study)?;
    let ndof = 3 * mesh.nodes.len();
    let boundary = mesh.boundary_faces();
    let mut dirichlet = Dirichlet::new(ndof);
    let mut constraint_dofs = Vec::new();

    let mut bolt_list = Vec::new();
    let support = support_nodes(study, &mesh, &boundary);
    for (i, c) in study.constraints.iter().enumerate() {
        let (name, on) = match c {
            Constraint::Fixed { name, on }
            | Constraint::Displacement { name, on, .. }
            | Constraint::Frictionless { name, on }
            | Constraint::Contact { name, on }
            | Constraint::Bolt { name, on, .. } => (name, on),
        };
        let label = name.clone().unwrap_or_else(|| format!("constraint {}", i + 1));
        let mut faces = select_faces(&mesh, &boundary, on)?;
        if faces.is_empty() {
            bail!("{label}: selection matches no boundary faces");
        }
        if matches!(c, Constraint::Contact { .. }) {
            // Compression-only: handled by the contact solver; reactions reported per node.
            let dofs = face_nodes(&faces).iter().flat_map(|n| [3 * n, 3 * n + 1, 3 * n + 2]).collect();
            constraint_dofs.push((label, dofs));
            continue;
        }
        if let Constraint::Bolt { washer_diameter, preload, .. } = c {
            let hole = bolts::fit_hole(&mesh, &faces).with_context(|| label.clone())?;
            let wd = washer_diameter.unwrap_or_else(|| bolts::default_washer(&hole));
            if preload.is_some() {
                // Elastic clamp: springs and contact, built by the contact module.
                let dofs = face_nodes(&faces).iter().flat_map(|n| [3 * n, 3 * n + 1, 3 * n + 2]).collect();
                constraint_dofs.push((label.clone(), dofs));
                let head_at_end = bolt_head_at_end(&hole, &mesh, &boundary, wd, &support);
                bolt_list.push(BoltInfo { name: label, hole, washer_diameter: wd, head_at_end, support: true });
                continue;
            }
            faces.extend(hole.washer_faces(&mesh, &boundary, wd));
            let head_at_end = bolt_head_at_end(&hole, &mesh, &boundary, wd, &support);
            bolt_list.push(BoltInfo { name: label.clone(), hole, washer_diameter: wd, head_at_end, support: true });
        }
        let nodes = face_nodes(&faces);
        let mut dofs = Vec::new();
        let comps: Vec<(usize, f64)> = match c {
            Constraint::Fixed { .. } | Constraint::Bolt { .. } => {
                vec![(0, 0.0), (1, 0.0), (2, 0.0)]
            }
            Constraint::Displacement { ux, uy, uz, .. } => {
                [ux, uy, uz].iter().enumerate().filter_map(|(k, v)| v.map(|v| (k, v))).collect()
            }
            Constraint::Frictionless { .. } => {
                vec![(frictionless_axis(&mesh, &faces).with_context(|| label.clone())?, 0.0)]
            }
            Constraint::Contact { .. } => unreachable!(),
        };
        if comps.is_empty() {
            bail!("{label}: displacement constraint sets no components (ux, uy, uz)");
        }
        for &n in &nodes {
            for &(k, v) in &comps {
                dirichlet.value[3 * n + k] = Some(v);
                dofs.push(3 * n + k);
            }
        }
        constraint_dofs.push((label, dofs));
    }
    if dirichlet.count() == 0
        && !study.constraints.iter().any(|c| matches!(c, Constraint::Bolt { preload: Some(_), .. }))
    {
        bail!("the study has no constraints; add at least one so the part cannot float away");
    }
    check_every_body_held(&mesh, &constraint_dofs)?;

    let mut load = vec![0.0; ndof];
    let mut applied = Vec::new();
    let mut warnings = Vec::new();
    for (i, l) in study.loads.iter().enumerate() {
        let mut f = vec![0.0; ndof];
        let kind = match l {
            Load::Weight { mass, .. } => format!("weight {mass} kg"),
            Load::Force { .. } => "force".into(),
            Load::Traction { .. } => "traction".into(),
            Load::Pressure { .. } => "pressure".into(),
            Load::Gravity { .. } => "own weight".into(),
            Load::Bolt { .. } => "bolt force".into(),
        };
        let l = &l.resolved();
        let label = l.name().clone().unwrap_or_else(|| format!("{kind} (load {})", i + 1));
        let faces_for = |on: &Selector| -> Result<Vec<BoundaryFace>> {
            let faces = select_faces(&mesh, &boundary, on)?;
            if faces.is_empty() {
                bail!("{label}: selection matches no boundary faces");
            }
            Ok(faces)
        };
        match l {
            Load::Force { on, vector, .. } => bc::add_total_force(&mesh, &faces_for(on)?, *vector, &mut f),
            Load::Traction { on, vector, .. } => bc::add_traction(&mesh, &faces_for(on)?, *vector, &mut f),
            Load::Pressure { on, value, .. } => bc::add_pressure(&mesh, &faces_for(on)?, *value, &mut f),
            Load::Gravity { vector, .. } => {
                let rho = material.density.with_context(|| format!("{label}: gravity needs a material density"))?;
                bc::add_body_force(&mesh, vector.map(|g| rho * g), &mut f);
            }
            Load::Weight { .. } => unreachable!("resolved above"),
            Load::Bolt { on, vector, washer_diameter, .. } => {
                let faces = faces_for(on)?;
                let hole = bolts::fit_hole(&mesh, &faces).with_context(|| label.clone())?;
                let wd = washer_diameter.unwrap_or_else(|| bolts::default_washer(&hole));
                let parts = bolts::apply_bolt_load(&mesh, &boundary, &faces, &hole, wd, *vector, &mut f)
                    .with_context(|| label.clone())?;
                bolt_list.push(BoltInfo {
                    name: label.clone(),
                    hole,
                    washer_diameter: wd,
                    head_at_end: parts.head_at_end,
                    support: false,
                });
            }
        }
        let mut r = [0.0; 3];
        for (d, v) in f.iter().enumerate() {
            r[d % 3] += v;
        }
        // A load put on held faces goes straight into the support: the part feels nothing.
        let total: f64 = f.iter().map(|v| v.abs()).sum();
        let absorbed: f64 =
            f.iter().enumerate().filter(|(d, _)| dirichlet.value[*d].is_some()).map(|(_, v)| v.abs()).sum();
        if total > 0.0 && absorbed > 0.5 * total {
            warnings.push(format!(
                "{label}: {:.0} % of it sits on a held face, so it goes straight into the support and the part barely feels it",
                100.0 * absorbed / total
            ));
        }
        load.iter_mut().zip(&f).for_each(|(a, b)| *a += b);
        applied.push((label, r));
    }
    Ok(Prepared { mesh, material, dirichlet, load, constraint_dofs, applied, bolts: bolt_list, warnings })
}

/// Separate solids in one mesh (an assembly exported as several bodies) share no nodes,
/// so each must be held by a support of its own; a free body makes the system singular
/// and the solver would grind to its iteration limit on garbage. Contact between
/// separate bodies is not modelled, so say so up front instead.
fn check_every_body_held(mesh: &Mesh, constraint_dofs: &[(String, Vec<usize>)]) -> Result<()> {
    let n = mesh.nodes.len();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn find(p: &mut [u32], mut a: u32) -> u32 {
        while p[a as usize] != a {
            p[a as usize] = p[p[a as usize] as usize];
            a = p[a as usize];
        }
        a
    }
    for t in &mesh.tets {
        let r0 = find(&mut parent, t[0]);
        for &v in &t[1..] {
            let r = find(&mut parent, v);
            if r != r0 {
                parent[r as usize] = r0;
            }
        }
    }
    let used: Vec<bool> = {
        let mut u = vec![false; n];
        mesh.tets.iter().flatten().for_each(|&v| u[v as usize] = true);
        u
    };
    let mut held = std::collections::HashSet::new();
    for (_, dofs) in constraint_dofs {
        for d in dofs {
            held.insert(find(&mut parent, (d / 3) as u32));
        }
    }
    // Free bodies: (root, node count, centre).
    let mut free: std::collections::HashMap<u32, (usize, [f64; 3])> = Default::default();
    let mut bodies = std::collections::HashSet::new();
    for v in 0..n {
        if !used[v] {
            continue;
        }
        let r = find(&mut parent, v as u32);
        bodies.insert(r);
        if !held.contains(&r) {
            let e = free.entry(r).or_insert((0, [0.0; 3]));
            e.0 += 1;
            for k in 0..3 {
                e.1[k] += mesh.nodes[v][k];
            }
        }
    }
    if free.is_empty() {
        return Ok(());
    }
    let mut list: Vec<_> = free.values().map(|(c, s)| (*c, s.map(|x| x / *c as f64))).collect();
    list.sort_by_key(|b| std::cmp::Reverse(b.0));
    let at: Vec<String> = list.iter().map(|(_, c)| format!("({:.0}, {:.0}, {:.0}) mm", c[0], c[1], c[2])).collect();
    bail!(
        "the part is {} separate bodies and {} of them {} not held by any support (around {}). \
         Separate bodies do not touch in the simulation, even where they sit against each other: \
         merge the bodies where they meet (Merge touching bodies), or add a support on each body",
        bodies.len(),
        list.len(),
        if list.len() == 1 { "is" } else { "are" },
        at.join(", ")
    )
}

fn frictionless_axis(mesh: &Mesh, faces: &[BoundaryFace]) -> Result<usize> {
    let mut axis = None;
    for f in faces {
        let p = [0, 1, 2].map(|i| mesh.nodes[f.nodes[i] as usize]);
        let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let v = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        let a = (0..3).max_by(|&i, &j| n[i].abs().total_cmp(&n[j].abs())).unwrap();
        if n[a].abs() < 0.9999 * len {
            bail!("frictionless supports currently need planar faces normal to x, y or z");
        }
        if *axis.get_or_insert(a) != a {
            bail!("frictionless selection spans faces with different normals; split it into one constraint per plane");
        }
    }
    Ok(axis.unwrap())
}

#[derive(Clone, Debug, Serialize)]
pub struct Extremum {
    pub value: f64,
    pub node: usize,
    pub location: Point,
}

#[derive(Clone, Debug, Serialize)]
pub struct NamedVector {
    pub name: String,
    pub force: [f64; 3],
}

#[derive(Clone, Debug, Serialize)]
pub struct MeshSummary {
    pub element_type: &'static str,
    pub nodes: usize,
    pub elements: usize,
    pub dofs: usize,
    pub nonzeros: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct StaticResults {
    pub max_von_mises: Extremum,
    pub max_displacement: Extremum,
    /// Minimum strength safety factor (yield / von Mises for isotropic metals; a
    /// quadratic criterion in material axes for printed parts); `None` without strength data.
    pub min_safety_factor: Option<Extremum>,
    /// FDM only: minimum safety against layer separation.
    pub min_interlayer_safety: Option<Extremum>,
    /// Factor by which all loads can be multiplied before the first failure criterion
    /// reaches 1 (exact for this linear model: the minimum of the safety factors).
    pub load_capacity_factor: Option<f64>,
    /// Zienkiewicz–Zhu relative energy-norm error estimate.
    pub error_estimate: f64,
    pub reactions: Vec<NamedVector>,
    pub applied_loads: Vec<NamedVector>,
    /// |Σ reactions + Σ loads| / |Σ loads|.
    pub equilibrium_error: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Summary {
    pub strainvue_version: &'static str,
    pub study: String,
    pub analysis: &'static str,
    pub units: Units,
    pub material: ResolvedMaterial,
    pub process: ProcessSummary,
    pub mesh: MeshSummary,
    pub results: StaticResults,
    pub solver: SolveStats,
    /// AMG hierarchy: unknowns and nonzeros per level.
    pub amg_levels: Vec<sv_fem::amg::LevelInfo>,
    pub timings: Timings,
    pub threads: usize,
    pub warnings: Vec<String>,
    pub pass: bool,
    /// Compression-only supports: how much of each is still in contact.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contacts: Vec<contact::ContactResult>,
    /// Preloaded bolts: tension under load against proof load.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bolts: Vec<contact::BoltResult>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProcessSummary {
    pub kind: study::ProcessKind,
    pub zones: Vec<process::Zone>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Units {
    pub length: &'static str,
    pub force: &'static str,
    pub stress: &'static str,
    pub density: &'static str,
}

const UNITS: Units = Units { length: "mm", force: "N", stress: "MPa", density: "tonne/mm^3" };

pub struct RunOutput {
    pub summary: Summary,
    pub prepared: Prepared,
    pub solution: StaticSolution,
    pub process: process::ProcessModel,
    /// Strength safety factor per node (∞ where unstressed or no strength given).
    pub safety: Vec<f64>,
    /// FDM interlayer (delamination) safety factor per node.
    pub interlayer: Option<Vec<f64>>,
}

fn argmax(v: impl Iterator<Item = f64>) -> (usize, f64) {
    v.enumerate().fold((0, f64::NEG_INFINITY), |acc, (i, x)| if x > acc.1 { (i, x) } else { acc })
}

/// Run a linear static study end to end.
pub fn run_static(study: &Study, base: &Path) -> Result<RunOutput> {
    run_static_with_mesh(study, build_mesh(study, base)?)
}

/// Run a linear static study on an already-built mesh (used by the desktop app).
pub fn run_static_with_mesh(study: &Study, mesh: Mesh) -> Result<RunOutput> {
    if study.study.analysis != study::Analysis::Static {
        bail!("analysis '{:?}' is not available in `run_static`", study.study.analysis);
    }
    // Working away from the mounting temperature, optionally with the stress of expanding
    // against the supports.
    let env = &study.environment;
    let delta = match env.temperature {
        Some(t) if env.expansion_stress && (t - env.mounted_at).abs() > 0.05 => Some(vec![t - env.mounted_at; mesh.nodes.len()]),
        _ => None,
    };
    let mut out = run_static_inner(study, mesh, delta)?;
    if let Some((t, r, ts)) = environment_retention(study) {
        if r < 0.999 {
            out.summary.warnings.push(format!(
                "at {t:.0} °C the material keeps about {:.0} % of its stiffness and strength (estimate)",
                100.0 * r
            ));
        }
        if let Some(ts) = ts
            && t > ts
        {
            out.summary.warnings.push(format!(
                "{t:.0} °C is above the material's softening temperature (about {ts:.0} °C): the part will creep and deform"
            ));
        }
    }
    Ok(out)
}

/// Linear static solve, optionally with a free thermal strain (temperature change per node).
pub fn run_static_inner(study: &Study, mesh: Mesh, delta_t: Option<Vec<f64>>) -> Result<RunOutput> {
    if study.mesh.order != 2 {
        bail!("only quadratic (order = 2) elements are supported for solving");
    }
    sv_fem::monitor::stage("Preparing supports", None);
    let prepared = prepare(study, mesh)?;
    let mat = Isotropic::new(prepared.material.youngs, prepared.material.poisson);
    let opts = SolverOptions {
        method: study.solver.method,
        pcg: PcgOptions { rel_tol: study.solver.tolerance, max_iter: study.solver.max_iterations },
        ..Default::default()
    };
    let device = resolve_device(&study.solver.device, 3 * prepared.mesh.nodes.len(), study.solver.method)?;
    let coords = prepared.mesh.nodes.clone();
    sv_fem::monitor::device(&match &device {
        Device::Cpu => format!("CPU · {} threads", rayon::current_num_threads()),
        Device::Gpu(i, _) => sv_gpu::device_label(*i),
        Device::Plugin(name, i) => format!("{name} · device {i}"),
    });
    let mut device_error: Option<anyhow::Error> = None;
    let _ = mat;
    let mut process = process::build(&prepared.mesh, &prepared.material, study.process.as_ref())?;
    let support_band = process.exclude_rigid_supports(&prepared.mesh, &prepared.dirichlet);
    if let Some(dt) = delta_t {
        let alpha = prepared.material.expansion.context("thermal stress needs a material expansion coefficient")?;
        let zones = process.zones.len();
        process.field = process
            .field
            .clone()
            .with_thermal(sv_fem::material::ThermalStrain { delta_t: dt, alpha: vec![alpha; zones] });
    }
    let field = process.field.clone();
    if contact::is_nonlinear(study) {
        let mut prepared = prepared;
        let (sol, contacts, bolts_res, warnings) = contact::solve(study, &mut prepared, &field, &opts.pcg)?;
        let (safety, interlayer) = process::nodal_safety(&prepared.mesh, &process, &sol.displacement, &sol.stress);
        let mut summary = summarize(study, &prepared, &sol, &process, &safety, interlayer.as_deref());
        note_support_band(&mut summary, support_band);
        summary.warnings.extend(warnings);
        if bolts_res.iter().any(|b| b.utilisation > 1.0) {
            summary.pass = false;
        }
        summary.contacts = contacts;
        summary.bolts = bolts_res;
        return Ok(RunOutput { summary, prepared, solution: sol, process, safety, interlayer });
    }
    let sol = sv_fem::solve_linear_static_with(
        &prepared.mesh,
        &field,
        &prepared.dirichlet,
        &prepared.load,
        &mut |k, rhs, u| {
            let start: Vec<f64> = u.to_vec();
            let attempt = match &device {
                Device::Cpu => None,
                Device::Gpu(index, mode) => Some(sv_gpu::gpu_linear_solve(*index, *mode, k, rhs, u, &coords, &opts)),
                Device::Plugin(name, index) => Some(plugin_linear_solve(name, *index, k, rhs, u, &coords, &opts)),
            };
            match attempt {
                Some(Ok(r)) if r.stats.converged => return r,
                Some(Ok(r)) => {
                    device_error = Some(anyhow::anyhow!(
                        "accelerated solve stalled at relative residual {:.2e}",
                        r.stats.rel_residual
                    ))
                }
                Some(Err(e)) => device_error = Some(e),
                None => {}
            }
            // Fall back to the FP64 CPU solver (PLAN.md §4.3 escalation).
            u.copy_from_slice(&start);
            sv_fem::cpu_linear_solve(k, rhs, u, &coords, &opts)
        },
    )?;
    let (safety, interlayer) = process::nodal_safety(&prepared.mesh, &process, &sol.displacement, &sol.stress);
    let mut summary = summarize(study, &prepared, &sol, &process, &safety, interlayer.as_deref());
    note_support_band(&mut summary, support_band);
    if let Some(e) = device_error {
        summary.warnings.push(format!("accelerator {} failed, used the CPU instead: {e:#}", study.solver.device));
    }
    Ok(RunOutput { summary, prepared, solution: sol, process, safety, interlayer })
}

/// Below this many unknowns a dedicated graphics card is not worth its setup: the CPU
/// solves in a moment anyway. Above it the card, which runs the whole solve, wins clearly.
pub const GPU_AUTO_MIN_DOFS: usize = 20_000;
/// Apple GPUs run only the preconditioner (the iterations stay on the CPU, which is fast
/// on those machines): they gain on large models only.
pub const APPLE_GPU_AUTO_MIN_DOFS: usize = 300_000;

/// Where the linear solve runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Device {
    Cpu,
    /// wgpu GPU index (see `sv devices`) and how it is used.
    Gpu(usize, sv_gpu::GpuMode),
    /// Native backend plugin name and device index.
    Plugin(String, u32),
}

static PREFERRED_DEVICE: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// The device a study set to `auto` runs on (the app's Acceleration setting); `None` or
/// `auto` keeps the automatic choice. A preferred device that is not available falls back
/// to the automatic choice.
pub fn set_preferred_device(spec: Option<String>) {
    *PREFERRED_DEVICE.write().unwrap_or_else(|e| e.into_inner()) = spec.filter(|s| s.trim() != "auto");
}

/// Parse a device string: `cpu`, `auto`, `gpu`, `gpu:<i>`, `gpu-resident`, `gpu:<i>-resident`,
/// or `plugin:<name>[:<i>]`.
pub fn resolve_device(spec: &str, dofs: usize, method: sv_fem::Method) -> Result<Device> {
    if spec.trim().eq_ignore_ascii_case("auto")
        && let Some(p) = PREFERRED_DEVICE.read().unwrap_or_else(|e| e.into_inner()).clone()
        && let Ok(d) = resolve_device(&p, dofs, method)
    {
        return Ok(d);
    }
    let spec = spec.trim().to_ascii_lowercase();
    let (spec, mode) = match spec.strip_suffix("-resident") {
        Some(s) => (s.to_string(), sv_gpu::GpuMode::Resident),
        None => (spec.clone(), sv_gpu::GpuMode::Preconditioner),
    };
    if method != sv_fem::Method::Amg && spec != "cpu" && spec != "auto" {
        bail!("accelerators need solver.method = \"amg\"");
    }
    let gpu_count = || sv_gpu::devices().len();
    match spec.as_str() {
        "cpu" => Ok(Device::Cpu),
        "auto" => {
            // The first dedicated GPU (or Apple's), for models big enough to gain from it.
            let pick = (method == sv_fem::Method::Amg && dofs >= GPU_AUTO_MIN_DOFS)
                .then(|| sv_gpu::devices().into_iter().find(sv_gpu::worth_auto))
                .flatten()
                .filter(|d| d.backend != "Metal" || dofs >= APPLE_GPU_AUTO_MIN_DOFS);
            Ok(pick.map_or(Device::Cpu, |d| Device::Gpu(d.index, mode)))
        }
        "gpu" => {
            if gpu_count() == 0 {
                bail!("no GPU available (see `sv devices`)");
            }
            Ok(Device::Gpu(0, mode))
        }
        s if s.starts_with("gpu:") => {
            let i: usize = s[4..].parse().with_context(|| format!("bad device '{s}'"))?;
            if i >= gpu_count() {
                bail!("no GPU with index {i} (see `sv devices`)");
            }
            Ok(Device::Gpu(i, mode))
        }
        s if s.starts_with("plugin:") => {
            let rest = &s[7..];
            let (name, index) = match rest.split_once(':') {
                Some((n, i)) => (n.to_string(), i.parse().with_context(|| format!("bad device '{s}'"))?),
                None => (rest.to_string(), 0),
            };
            Ok(Device::Plugin(name, index))
        }
        _ => {
            bail!("device must be cpu, auto, gpu, gpu:<index>, gpu-resident or plugin:<name>[:<index>] (got '{spec}')")
        }
    }
}

fn plugin_linear_solve(
    name: &str,
    index: u32,
    k: &sv_fem::assembly::Csr,
    rhs: &[f64],
    u: &mut [f64],
    coords: &[[f64; 3]],
    opts: &SolverOptions,
) -> Result<sv_fem::LinearSolveReport> {
    let (plugins, errors) = sv_plugin::discover();
    let plugin = plugins.iter().find(|p| p.name == name).with_context(|| {
        format!(
            "no backend plugin '{name}' found in {:?}{}",
            sv_plugin::search_dirs(),
            if errors.is_empty() { String::new() } else { format!(" ({})", errors.join("; ")) }
        )
    })?;
    let t = std::time::Instant::now();
    let amg = sv_fem::amg::build_elasticity_amg(k, coords, &opts.amg);
    let mut m = sv_plugin::PluginVcycle::new(plugin, index, &amg)?;
    let preconditioner_s = t.elapsed().as_secs_f64();
    let t = std::time::Instant::now();
    let mut stats = sv_fem::solver::pcg_flexible(k, rhs, u, &mut m, &opts.pcg);
    if let Some(e) = m.error.take() {
        bail!(e);
    }
    let dev = plugin.devices().into_iter().find(|d| d.index == index).map(|d| d.name).unwrap_or_default();
    stats.method = format!("PCG (FP64, CPU) + {name} plugin FP32 SA-AMG ({dev})");
    Ok(sv_fem::LinearSolveReport {
        stats,
        amg_levels: amg.info.clone(),
        preconditioner_s,
        solve_s: t.elapsed().as_secs_f64(),
    })
}

/// Say how far from rigid supports strength is judged.
fn note_support_band(summary: &mut Summary, band: Option<f64>) {
    if let Some(b) = band {
        summary.warnings.push(format!(
            "stresses within {b:.1} mm of rigid supports (Fixed, snug screws) are not judged: a perfectly \
             rigid support's edge spike is a modelling artifact"
        ));
    }
}

pub fn summarize(
    study: &Study,
    p: &Prepared,
    sol: &StaticSolution,
    process: &process::ProcessModel,
    safety: &[f64],
    interlayer: Option<&[f64]>,
) -> Summary {
    let mesh = &p.mesh;
    let ext = |(node, value): (usize, f64)| Extremum { value, node, location: mesh.nodes[node] };
    let max_vm = ext(argmax(sol.von_mises.iter().copied()));
    let max_u = ext(argmax(sol.displacement.chunks(3).map(|u| (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt())));
    // Strength is judged away from rigid supports (see `exclude_rigid_supports`).
    let argmin = |v: &[f64]| {
        let (i, x) =
            argmax(v.iter().enumerate().map(|(n, x)| if process.is_judged(n) { -x } else { f64::NEG_INFINITY }));
        Extremum { value: -x, node: i, location: mesh.nodes[i] }
    };
    let has_strength = process.zones.iter().any(|z| z.strength_plane.is_finite());
    let min_sf = has_strength.then(|| argmin(safety));
    let min_interlayer = interlayer.map(argmin);
    let reactions: Vec<NamedVector> = p
        .constraint_dofs
        .iter()
        .map(|(name, dofs)| {
            let mut f = [0.0; 3];
            for &d in dofs {
                f[d % 3] += sol.reaction[d];
            }
            NamedVector { name: name.clone(), force: f }
        })
        .collect();
    let applied: Vec<NamedVector> = p.applied.iter().map(|(n, f)| NamedVector { name: n.clone(), force: *f }).collect();
    // Equilibrium from the full reaction vector (constraints may share nodes).
    let mut total_r = [0.0; 3];
    for (d, r) in sol.reaction.iter().enumerate() {
        total_r[d % 3] += r;
    }
    let total_f = [0, 1, 2].map(|k| p.load.iter().skip(k).step_by(3).sum::<f64>());
    let norm = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let imbalance = norm([0, 1, 2].map(|k| total_r[k] + total_f[k]));
    let equilibrium_error = if norm(total_f) > 0.0 { imbalance / norm(total_f) } else { imbalance };

    let mut warnings = Vec::new();
    if !sol.stats.converged {
        warnings.push(format!(
            "solver did not converge (relative residual {:.2e}); results are unreliable",
            sol.stats.rel_residual
        ));
    }
    if sol.error.relative > 0.10 {
        warnings.push(format!(
            "estimated discretisation error {:.1}% is high; refine the mesh (smaller mesh.size) for accurate stresses",
            100.0 * sol.error.relative
        ));
    }
    if p.dirichlet.value[3 * max_vm.node..3 * max_vm.node + 3].iter().any(|v| v.is_some()) && process.judged.is_empty()
    {
        warnings.push(
            "peak von Mises stress is on a constrained node: likely a support singularity, not a real stress. \
             Judge strength away from supports or model the support more realistically."
                .into(),
        );
    }
    if p.applied.is_empty() {
        warnings.push("study has no loads; all results are zero".into());
    }
    warnings.extend(p.warnings.iter().cloned());

    Summary {
        strainvue_version: env!("CARGO_PKG_VERSION"),
        study: study.study.name.clone(),
        analysis: "linear static",
        units: UNITS,
        material: p.material.clone(),
        process: ProcessSummary { kind: process.process, zones: process.zones.clone(), notes: process.notes.clone() },
        mesh: MeshSummary {
            element_type: "TET10",
            nodes: mesh.nodes.len(),
            elements: mesh.tets.len(),
            dofs: sol.ndof,
            nonzeros: sol.nnz,
        },
        results: StaticResults {
            max_von_mises: max_vm,
            max_displacement: max_u,
            load_capacity_factor: match (&min_sf, &min_interlayer) {
                (Some(a), Some(b)) => Some(a.value.min(b.value)),
                (Some(a), None) => Some(a.value),
                _ => None,
            },
            min_safety_factor: min_sf,
            min_interlayer_safety: min_interlayer,
            error_estimate: sol.error.relative,
            reactions,
            applied_loads: applied,
            equilibrium_error,
        },
        solver: sol.stats.clone(),
        amg_levels: sol.amg_levels.clone(),
        timings: sol.timings,
        threads: rayon::current_num_threads(),
        pass: sol.stats.converged,
        warnings,
        contacts: Vec::new(),
        bolts: Vec::new(),
    }
}

/// Write VTU results next to the summary. Returns the written paths.
pub fn write_outputs(out_dir: &Path, run: &RunOutput) -> Result<Vec<PathBuf>> {
    use sv_io::vtu::{PointField, write_vtu};
    std::fs::create_dir_all(out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let sol = &run.solution;
    let stress: Vec<f64> = sol.stress.iter().flatten().copied().collect();
    let sf: Option<Vec<f64>> =
        run.summary.results.min_safety_factor.as_ref().map(|_| run.safety.iter().map(|v| v.min(1e3)).collect());
    let il: Option<Vec<f64>> = run.interlayer.as_ref().map(|v| v.iter().map(|x| x.min(1e3)).collect());
    let mut fields = vec![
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
    ];
    if let Some(sf) = &sf {
        fields.push(PointField { name: "safety_factor", components: 1, component_names: &[], data: sf });
    }
    if let Some(il) = &il {
        fields.push(PointField { name: "interlayer_safety", components: 1, component_names: &[], data: il });
    }
    let vtu = out_dir.join("result.vtu");
    write_vtu(&vtu, &run.prepared.mesh, &fields).with_context(|| format!("writing {}", vtu.display()))?;
    Ok(vec![vtu])
}

// ---------- modal analysis ----------

#[derive(Clone, Debug, Serialize)]
pub struct ModalSummary {
    pub strainvue_version: &'static str,
    pub study: String,
    pub analysis: &'static str,
    pub units: Units,
    pub material: ResolvedMaterial,
    pub process: ProcessSummary,
    pub mesh: MeshSummary,
    /// Natural frequencies in Hz, ascending.
    pub frequencies_hz: Vec<f64>,
    pub total_mass_kg: f64,
    pub solver: sv_fem::modal::ModalStats,
    pub threads: usize,
    pub warnings: Vec<String>,
    pub pass: bool,
}

pub struct ModalOutput {
    pub summary: ModalSummary,
    pub mesh: Mesh,
    pub solution: sv_fem::modal::ModalSolution,
}

/// Natural frequencies and mode shapes. Loads are ignored; constraints apply.
pub fn run_modal_with_mesh(study: &Study, mesh: Mesh) -> Result<ModalOutput> {
    if study.mesh.order != 2 {
        bail!("only quadratic (order = 2) elements are supported for solving");
    }
    let prepared = prepare(study, mesh)?;
    let rho = prepared.material.density.context("modal analysis needs a material density")?;
    let process = process::build(&prepared.mesh, &prepared.material, study.process.as_ref())?;
    // Infill zones carry proportionally less mass.
    let infill = study.process.as_ref().filter(|p| p.kind == study::ProcessKind::Fdm).map_or(1.0, |p| p.infill_density);
    let density: Vec<f64> = process
        .field
        .of_element
        .iter()
        .map(|&z| if process.zones.len() > 1 && z == 1 { rho * infill } else { rho })
        .collect();
    let total_mass: f64 = prepared
        .mesh
        .tets
        .iter()
        .enumerate()
        .map(|(e, _)| {
            let x = prepared.mesh.element_coords(e);
            density[e] * sv_fem::tet10::GAUSS4.iter().map(|&(p, w)| w * sv_fem::tet10::gradients(&x, p).1).sum::<f64>()
        })
        .sum();
    let n = study.modal.modes.clamp(1, 50);
    let sol = sv_fem::modal::solve_modal(
        &prepared.mesh,
        &process.field,
        &density,
        &prepared.dirichlet,
        n,
        &Default::default(),
    )?;
    let mut warnings = Vec::new();
    if sol.stats.converged < sol.frequencies.len() {
        warnings.push(format!("only {} of {} modes converged to 1e-6", sol.stats.converged, sol.frequencies.len()));
    }
    if !study.loads.is_empty() {
        warnings.push("loads are ignored in a modal analysis (free vibration)".into());
    }
    let summary = ModalSummary {
        strainvue_version: env!("CARGO_PKG_VERSION"),
        study: study.study.name.clone(),
        analysis: "modal",
        units: UNITS,
        material: prepared.material.clone(),
        process: ProcessSummary { kind: process.process, zones: process.zones.clone(), notes: process.notes.clone() },
        mesh: MeshSummary {
            element_type: "TET10",
            nodes: prepared.mesh.nodes.len(),
            elements: prepared.mesh.tets.len(),
            dofs: sol.ndof,
            nonzeros: 0,
        },
        frequencies_hz: sol.frequencies.clone(),
        total_mass_kg: total_mass * 1000.0,
        threads: rayon::current_num_threads(),
        pass: sol.stats.converged == sol.frequencies.len(),
        solver: sol.stats.clone(),
        warnings,
    };
    Ok(ModalOutput { summary, mesh: prepared.mesh, solution: sol })
}

pub fn write_modal_outputs(out_dir: &Path, run: &ModalOutput) -> Result<Vec<PathBuf>> {
    use sv_io::vtu::{PointField, write_vtu};
    std::fs::create_dir_all(out_dir)?;
    let names: Vec<String> = (1..=run.solution.modes.len()).map(|i| format!("mode_{i}")).collect();
    let fields: Vec<PointField> = run
        .solution
        .modes
        .iter()
        .zip(&names)
        .map(|(m, n)| PointField { name: n, components: 3, component_names: &["ux", "uy", "uz"], data: m })
        .collect();
    let vtu = out_dir.join("modes.vtu");
    write_vtu(&vtu, &run.mesh, &fields)?;
    Ok(vec![vtu])
}

/// Helper used by `bolts`: spread a total force uniformly over faces.
pub(crate) fn sv_fem_add_total(mesh: &Mesh, faces: &[BoundaryFace], force: Point, rhs: &mut [f64]) {
    bc::add_total_force(mesh, faces, force, rhs);
}

/// Nodes of every non-bolt support face (fixed, sliding, resting): where the part sits
/// against something.
pub fn support_nodes(study: &Study, mesh: &Mesh, boundary: &[BoundaryFace]) -> std::collections::HashSet<usize> {
    let mut out = std::collections::HashSet::new();
    for c in &study.constraints {
        if matches!(c, Constraint::Bolt { .. }) {
            continue;
        }
        if let Ok(faces) = select_faces(mesh, boundary, c.selector()) {
            out.extend(faces.iter().flat_map(|f| f.nodes.iter().map(|&n| n as usize)));
        }
    }
    out
}

/// A support bolt's head sits on the hole mouth away from the support: true when that
/// is the hole end (+axis). Without a support touching either mouth, the end.
pub fn bolt_head_at_end(
    hole: &bolts::Hole,
    mesh: &Mesh,
    boundary: &[BoundaryFace],
    washer: f64,
    support: &std::collections::HashSet<usize>,
) -> bool {
    let touches = |at_end: bool| {
        hole.washer_faces_at(mesh, boundary, washer, at_end)
            .iter()
            .any(|f| f.nodes.iter().any(|&n| support.contains(&(n as usize))))
    };
    !touches(true) || touches(false)
}

/// Bolts of a study on a mesh without solving (for display while setting up).
pub fn bolt_geometry(study: &Study, mesh: &Mesh) -> Vec<BoltInfo> {
    let boundary = mesh.boundary_faces();
    let mut out = Vec::new();
    let fit = |on: &Selector| {
        select_faces(mesh, &boundary, on).ok().filter(|f| f.len() >= 4).and_then(|f| bolts::fit_hole(mesh, &f).ok())
    };
    let support = support_nodes(study, mesh, &boundary);
    for (i, c) in study.constraints.iter().enumerate() {
        if let Constraint::Bolt { name, on, washer_diameter, .. } = c
            && let Some(hole) = fit(on)
        {
            let wd = washer_diameter.unwrap_or_else(|| bolts::default_washer(&hole));
            let head_at_end = bolt_head_at_end(&hole, mesh, &boundary, wd, &support);
            out.push(BoltInfo {
                name: name.clone().unwrap_or_else(|| format!("constraint {}", i + 1)),
                hole,
                washer_diameter: wd,
                head_at_end,
                support: true,
            });
        }
    }
    for (i, l) in study.loads.iter().enumerate() {
        if let Load::Bolt { name, on, vector, washer_diameter } = &l.resolved()
            && let Some(hole) = fit(on)
        {
            let wd = washer_diameter.unwrap_or_else(|| bolts::default_washer(&hole));
            let fa = vector[0] * hole.axis[0] + vector[1] * hole.axis[1] + vector[2] * hole.axis[2];
            out.push(BoltInfo {
                name: name.clone().unwrap_or_else(|| format!("load {}", i + 1)),
                hole,
                washer_diameter: wd,
                head_at_end: fa <= 0.0,
                support: false,
            });
        }
    }
    out
}
