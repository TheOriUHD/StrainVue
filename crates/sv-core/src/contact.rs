//! Compression-only supports and preloaded bolts, solved with active-set
//! contact iterations on a reusable static system.

use crate::bolts::{self, Hole};
use crate::study::{Constraint, Study};
use crate::{Prepared, select_faces};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use sv_fem::system::{CONTACT_PENALTY, ContactPoint, Spring, StaticSystem};
use sv_mesh::{BoundaryFace, Mesh};

/// ISO 898-1 tensile stress areas (mm²) of coarse metric threads.
pub const METRIC: [(f64, f64, f64); 11] = [
    // (nominal d, stress area As, pitch)
    (3.0, 5.03, 0.5),
    (4.0, 8.78, 0.7),
    (5.0, 14.2, 0.8),
    (6.0, 20.1, 1.0),
    (8.0, 36.6, 1.25),
    (10.0, 58.0, 1.5),
    (12.0, 84.3, 1.75),
    (14.0, 115.0, 2.0),
    (16.0, 157.0, 2.0),
    (20.0, 245.0, 2.5),
    (24.0, 353.0, 3.0),
];

/// Largest standard bolt that fits a clearance hole of this diameter.
pub fn bolt_for_hole(hole_diameter: f64) -> (f64, f64, f64) {
    METRIC.iter().copied().rfind(|m| m.0 <= hole_diameter * 0.98).unwrap_or(METRIC[0])
}

/// Proof stress (MPa) of a property class (ISO 898-1, d ≤ 16 values).
pub fn proof_stress(grade: &str) -> Result<f64> {
    Ok(match grade.trim() {
        "8.8" => 600.0,
        "10.9" => 830.0,
        "12.9" => 970.0,
        g => bail!("unknown bolt grade '{g}' (use 8.8, 10.9 or 12.9)"),
    })
}

/// A tightening preload the part survives: 70 % of the bolt's proof load, but no more
/// than a fifth of the material strength over the washer ring (soft and printed parts
/// crush long before a steel bolt is tight).
pub fn suggested_preload(hole_diameter: f64, washer_diameter: f64, strength: f64, grade: &str) -> f64 {
    let ring = std::f64::consts::PI / 4.0 * (washer_diameter.powi(2) - hole_diameter.powi(2)).max(0.0);
    default_preload(hole_diameter, grade).min(0.2 * strength * ring)
}

/// Typical assembly preload: 70 % of the proof load.
pub fn default_preload(hole_diameter: f64, grade: &str) -> f64 {
    let (_, area, _) = bolt_for_hole(hole_diameter);
    0.7 * proof_stress(grade).unwrap_or(600.0) * area
}

/// Per-node area weights of a set of faces (lumped: one sixth of each TRI6 face per node).
fn node_weights(mesh: &Mesh, faces: &[BoundaryFace]) -> Vec<(usize, f64, [f64; 3])> {
    let mut map: std::collections::BTreeMap<usize, (f64, [f64; 3])> = Default::default();
    for f in faces {
        let p = [0, 1, 2].map(|i| mesh.nodes[f.nodes[i] as usize]);
        let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let v = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let a = 0.5 * (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        for &k in &f.nodes {
            let e = map.entry(k as usize).or_insert((0.0, [0.0; 3]));
            e.0 += a / 6.0;
            for c in 0..3 {
                e.1[c] += n[c];
            }
        }
    }
    map.into_iter()
        .map(|(k, (w, n))| {
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-300);
            (k, w, n.map(|x| x / l))
        })
        .collect()
}

/// A preloaded bolt modelled as an elastic clamp.
#[derive(Clone, Debug)]
pub struct BoltModel {
    pub name: String,
    pub hole: Hole,
    pub nominal: f64,
    pub stress_area: f64,
    pub proof_load: f64,
    pub preload: f64,
    /// Unit axis from the support side towards the head.
    pub out: [f64; 3],
    pub springs: Vec<Spring>,
    /// Indices into the global contact list of this bolt's own contacts (bearing, clamp).
    pub clamp_contacts: std::ops::Range<usize>,
    /// Nodes of the clamped face (under the bolt, on the support side).
    pub clamp_nodes: Vec<usize>,
    pub head_at_end: bool,
    pub washer_diameter: f64,
}

impl BoltModel {
    /// Bolt tension: preload plus the bolt's stretch since tightening (`u0`).
    pub fn tension(&self, u: &[f64], u0: &[f64]) -> f64 {
        self.preload
            + self
                .springs
                .iter()
                .filter(|s| s.dir == self.out)
                .map(|s| s.k * (s.stretch(u) - s.stretch(u0)))
                .sum::<f64>()
    }
}

/// Everything nonlinear in a study.
pub struct NonlinearSetup {
    /// (constraint name, range into `contacts`).
    pub contact_groups: Vec<(String, std::ops::Range<usize>)>,
    pub contacts: Vec<ContactPoint>,
    pub bolts: Vec<BoltModel>,
    /// Preload forces to add to the load vector.
    pub preload_load: Vec<f64>,
}

impl NonlinearSetup {
    pub fn springs(&self) -> Vec<Spring> {
        self.bolts.iter().flat_map(|b| b.springs.iter().copied()).collect()
    }
    pub fn is_empty(&self) -> bool {
        self.contacts.is_empty() && self.bolts.is_empty()
    }
}

/// Does the study need the contact solver?
pub fn is_nonlinear(study: &Study) -> bool {
    study
        .constraints
        .iter()
        .any(|c| matches!(c, Constraint::Contact { .. } | Constraint::Bolt { preload: Some(_), .. }))
}

pub fn build(study: &Study, p: &Prepared, sys: &StaticSystem) -> Result<NonlinearSetup> {
    let mesh = &p.mesh;
    let boundary = mesh.boundary_faces();
    let mut contacts = Vec::new();
    let mut groups = Vec::new();
    let mut bolts_out = Vec::new();
    let mut preload_load = vec![0.0; 3 * mesh.nodes.len()];
    let pen = |n: usize| CONTACT_PENALTY * sys.node_stiffness[n];
    // Contact supports first (bolts check whether the clamped face is one of them).
    for (i, c) in study.constraints.iter().enumerate() {
        if let Constraint::Contact { name, on } = c {
            let label = name.clone().unwrap_or_else(|| format!("constraint {}", i + 1));
            let faces = select_faces(mesh, &boundary, on)?;
            if faces.is_empty() {
                bail!("{label}: selection matches no boundary faces");
            }
            let start = contacts.len();
            for (n, _, normal) in node_weights(mesh, &faces) {
                contacts.push(ContactPoint { node: n, normal, k: pen(n) });
            }
            groups.push((label, start..contacts.len()));
        }
    }
    let support = crate::support_nodes(study, mesh, &boundary);
    for (i, c) in study.constraints.iter().enumerate() {
        let Constraint::Bolt { name, on, washer_diameter, preload: Some(preload), grade } = c else { continue };
        let label = name.clone().unwrap_or_else(|| format!("bolt {}", i + 1));
        let hole_faces = select_faces(mesh, &boundary, on)?;
        let hole = bolts::fit_hole(mesh, &hole_faces).with_context(|| label.clone())?;
        let wd = washer_diameter.unwrap_or_else(|| bolts::default_washer(&hole));
        let start_ring = hole.washer_faces_at(mesh, &boundary, wd, false);
        let end_ring = hole.washer_faces_at(mesh, &boundary, wd, true);
        // The head sits on the mouth away from the support.
        let touches =
            |faces: &[BoundaryFace]| faces.iter().any(|f| f.nodes.iter().any(|&n| support.contains(&(n as usize))));
        let head_at_end = crate::bolt_head_at_end(&hole, mesh, &boundary, wd, &support);
        let (head_ring, clamp_ring) = if head_at_end { (end_ring, start_ring) } else { (start_ring, end_ring) };
        if head_ring.is_empty() {
            bail!("{label}: no flat face around the hole for the bolt head");
        }
        let out = if head_at_end { hole.axis } else { hole.axis.map(|a| -a) };
        let grade = grade.clone().unwrap_or_else(|| "8.8".into());
        let (nominal, area, _) = bolt_for_hole(2.0 * hole.radius);
        let proof = proof_stress(&grade)? * area;
        let grip = hole.length + 0.5 * nominal;
        let k_bolt = 205_000.0 * area / grip;
        let head = node_weights(mesh, &head_ring);
        let total_w: f64 = head.iter().map(|h| h.1).sum();
        let mut springs = Vec::new();
        // Axial bolt spring and preload on the head ring; light tangential restraint stands in
        // for clamping friction so the part cannot spin about the bolt.
        let (t1, t2) = {
            let h = if out[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            let c = |a: [f64; 3], b: [f64; 3]| {
                [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
            };
            let e1 = c(out, h);
            let l = (e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2]).sqrt();
            let e1 = e1.map(|v| v / l);
            (e1, c(out, e1))
        };
        for (n, w, _) in &head {
            let share = w / total_w;
            springs.push(Spring { node: *n, dir: out, k: k_bolt * share });
            springs.push(Spring { node: *n, dir: t1, k: 0.05 * k_bolt * share });
            springs.push(Spring { node: *n, dir: t2, k: 0.05 * k_bolt * share });
            for c in 0..3 {
                preload_load[3 * n + c] -= preload * share * out[c];
            }
        }
        // Bearing in the hole (shank against the wall) and the clamped face: compression only.
        let start = contacts.len();
        for (n, _, normal) in node_weights(mesh, &hole_faces) {
            contacts.push(ContactPoint { node: n, normal, k: pen(n) });
        }
        if !touches(&clamp_ring) {
            for (n, _, normal) in node_weights(mesh, &clamp_ring) {
                contacts.push(ContactPoint { node: n, normal, k: pen(n) });
            }
        }
        let clamp = start..contacts.len();
        let clamp_nodes = {
            let mut v: Vec<usize> = clamp_ring.iter().flat_map(|f| f.nodes.iter().map(|&n| n as usize)).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        groups.push((format!("{label} (bearing + clamp)"), clamp.clone()));
        bolts_out.push(BoltModel {
            name: label,
            hole,
            nominal,
            stress_area: area,
            proof_load: proof,
            preload: *preload,
            out,
            springs,
            clamp_contacts: clamp,
            clamp_nodes,
            head_at_end,
            washer_diameter: wd,
        });
    }
    Ok(NonlinearSetup { contact_groups: groups, contacts, bolts: bolts_out, preload_load })
}

#[derive(Clone, Debug, Serialize)]
pub struct ContactResult {
    pub name: String,
    /// Fraction of the support's points in contact.
    pub in_contact: f64,
    /// Total force the support pushes with (N).
    pub force: [f64; 3],
}

#[derive(Clone, Debug, Serialize)]
pub struct BoltResult {
    pub name: String,
    /// e.g. "M10 8.8".
    pub size: String,
    pub preload: f64,
    /// Bolt tension under load (N).
    pub tension: f64,
    pub proof_load: f64,
    /// tension / proof load.
    pub utilisation: f64,
    /// True when the clamped faces have lost contact (the joint opened).
    pub joint_open: bool,
}

/// A static system with its supports, contacts and tightened bolts, ready for repeated
/// solves under changing external loads (one assembly; warm starts; the contact set is
/// carried from one solve to the next).
pub struct Session<'a> {
    pub sys: StaticSystem<'a>,
    pub setup: NonlinearSetup,
    springs: Vec<Spring>,
    /// Preload forces plus the tightened-state offset of the bolt springs.
    pub bolt_load: Vec<f64>,
    pub active: Vec<bool>,
    /// Current displacement.
    pub u: Vec<f64>,
    /// Displacement after tightening, before any external load.
    pub u0: Vec<f64>,
    pcg: sv_fem::solver::PcgOptions,
}

impl<'a> Session<'a> {
    pub fn new(
        study: &Study,
        p: &'a Prepared,
        field: &'a sv_fem::material::MaterialField,
        pcg: &sv_fem::solver::PcgOptions,
    ) -> Result<Self> {
        let mut sys = StaticSystem::new(&p.mesh, field, p.dirichlet.clone())?;
        // The device chosen for the study (or in the app's settings): a GPU runs the
        // preconditioner, the expensive part of every iteration.
        let ndof = p.load.len();
        if let Ok(crate::Device::Gpu(i, _)) = crate::resolve_device(&study.solver.device, ndof, study.solver.method) {
            sys.set_accelerator(Box::new(sv_gpu::GpuAccelerator::new(i)));
        }
        let setup = build(study, p, &sys)?;
        let springs = setup.springs();
        let mut all: Vec<Spring> = springs.clone();
        all.extend(setup.contacts.iter().map(|c| Spring { node: c.node, dir: c.normal, k: c.k }));
        sys.prepare_preconditioner(&all, &Default::default());
        let device = sys.accelerator().unwrap_or_else(|| format!("CPU · {} threads", rayon::current_num_threads()));
        if std::env::var_os("STRAINVUE_DEBUG").is_some() {
            eprintln!("[sv-core] solves run on {device} ({ndof} unknowns)");
        }
        sv_fem::monitor::device(&device);
        let mut u = vec![0.0; p.load.len()];
        let mut active = Vec::new();
        // Tightening: solve the preload alone, then take that state as the bolts' reference so
        // tension equals the preload before any external load (the joint diagram's start point).
        let mut bolt_load = setup.preload_load.clone();
        if !setup.bolts.is_empty() {
            // Force-controlled tightening: bolts push with exactly their preload (no axial spring).
            let axial: Vec<Spring> =
                setup.bolts.iter().flat_map(|b| b.springs.iter().filter(|s| s.dir == b.out).copied()).collect();
            let others: Vec<Spring> =
                setup.bolts.iter().flat_map(|b| b.springs.iter().filter(|s| s.dir != b.out).copied()).collect();
            let _ = sv_fem::system::solve_with_contact(
                &mut sys,
                &bolt_load,
                &others,
                &setup.contacts,
                &mut active,
                &mut u,
                pcg,
            );
            for s in &axial {
                let f = s.k * s.stretch(&u);
                for c in 0..3 {
                    bolt_load[3 * s.node + c] += f * s.dir[c];
                }
            }
        }
        let u0 = u.clone();
        Ok(Self { sys, setup, springs, bolt_load, active, u, u0, pcg: *pcg })
    }

    /// Solve for this external load, starting from the current state.
    pub fn solve(
        &mut self,
        external: &[f64],
    ) -> (Vec<Spring>, sv_fem::solver::SolveStats, sv_fem::system::ContactStats) {
        let load: Vec<f64> = external.iter().zip(&self.bolt_load).map(|(a, b)| a + b).collect();
        sv_fem::system::solve_with_contact(
            &mut self.sys,
            &load,
            &self.springs,
            &self.setup.contacts,
            &mut self.active,
            &mut self.u,
            &self.pcg,
        )
    }

    /// Fraction of all contact points in contact (None without contacts).
    pub fn contact_fraction(&self) -> Option<f64> {
        (!self.active.is_empty()).then(|| self.active.iter().filter(|a| **a).count() as f64 / self.active.len() as f64)
    }

    /// Tension of each preloaded bolt now.
    pub fn bolt_tensions(&self) -> Vec<(String, f64, f64)> {
        self.setup.bolts.iter().map(|b| (b.name.clone(), b.tension(&self.u, &self.u0), b.proof_load)).collect()
    }
}

/// Solution, contact and bolt results, and warnings.
pub type Solved = (sv_fem::StaticSolution, Vec<ContactResult>, Vec<BoltResult>, Vec<String>);

/// Static solve with contact supports and preloaded bolts. The constraint DOF lists of
/// bolts are widened to every node the bolt acts on, so reactions report bolt forces.
pub fn solve(
    study: &Study,
    p: &mut Prepared,
    field: &sv_fem::material::MaterialField,
    pcg: &sv_fem::solver::PcgOptions,
) -> Result<Solved> {
    let t = std::time::Instant::now();
    let (sol, setup, active, u0, bolt_load, stats_ok) = {
        let mut session = Session::new(study, p, field, pcg)?;
        let (used, stats, cs) = session.solve(&p.load);
        let solve_s = t.elapsed().as_secs_f64();
        let ok = (cs.clone(), stats.converged);
        let sol = session.sys.postprocess(session.u.clone(), &p.load, &used, stats, solve_s);
        (sol, session.setup, session.active, session.u0, session.bolt_load, ok)
    };
    let (cs, converged) = stats_ok;
    let mut warnings = Vec::new();
    if !cs.converged {
        warnings.push(format!(
            "contact did not settle after {} iterations ({} of {} points in contact); results are approximate",
            cs.iterations, cs.active, cs.total
        ));
    }
    if !converged {
        warnings.push(
            "the solver did not converge: the part may be free to move (contact alone does not stop sliding; add a fixed support or a bolt)"
                .into(),
        );
    }
    let mut sol = sol;
    for (r, f) in sol.reaction.iter_mut().zip(&bolt_load) {
        *r += f;
    }
    let u = &sol.displacement;
    let contacts = setup
        .contact_groups
        .iter()
        .filter(|(n, _)| !n.ends_with("(bearing + clamp)"))
        .map(|(name, r)| {
            // Force each active point pushes with (nodes may also carry other supports).
            let mut force = [0.0; 3];
            for (c, a) in setup.contacts[r.clone()].iter().zip(&active[r.clone()]) {
                if *a {
                    let push = (0..3).map(|k| c.normal[k] * u[3 * c.node + k]).sum::<f64>();
                    for k in 0..3 {
                        force[k] -= c.k * push * c.normal[k];
                    }
                }
            }
            let on = active[r.clone()].iter().filter(|a| **a).count();
            ContactResult { name: name.clone(), in_contact: on as f64 / r.len().max(1) as f64, force }
        })
        .collect::<Vec<_>>();
    // Contact group reactions already count bolt springs at shared nodes; a bolt's own
    // reaction set is its hole, head ring and clamp ring.
    let mut bolts_res = Vec::new();
    for b in &setup.bolts {
        let tension = b.tension(u, &u0);
        let at_clamp: Vec<bool> = setup
            .contacts
            .iter()
            .zip(&active)
            .filter(|(c, _)| b.clamp_nodes.binary_search(&c.node).is_ok())
            .map(|(_, a)| *a)
            .collect();
        let joint_open = !at_clamp.is_empty() && !at_clamp.iter().any(|a| *a);
        let grade = match study.constraints.iter().find_map(|c| match c {
            Constraint::Bolt { name: Some(n), grade, .. } if *n == b.name => grade.clone(),
            _ => None,
        }) {
            Some(g) => g,
            None => "8.8".into(),
        };
        if tension > b.proof_load {
            warnings.push(format!(
                "{}: bolt tension {:.0} N exceeds the M{} {grade} proof load {:.0} N",
                b.name, tension, b.nominal, b.proof_load
            ));
        }
        if tension < 0.05 * b.preload {
            warnings.push(format!("{}: the joint separates (bolt clamp force lost)", b.name));
        }
        if let Some((_, dofs)) = p.constraint_dofs.iter_mut().find(|(n, _)| *n == b.name) {
            let mut nodes: Vec<usize> = dofs.iter().map(|d| d / 3).collect();
            nodes.extend(b.springs.iter().map(|s| s.node));
            nodes.extend(setup.contacts[b.clamp_contacts.clone()].iter().map(|c| c.node));
            nodes.sort_unstable();
            nodes.dedup();
            *dofs = nodes.iter().flat_map(|n| [3 * n, 3 * n + 1, 3 * n + 2]).collect();
        }
        if let Some(info) = p.bolts.iter_mut().find(|i| i.name == b.name) {
            info.head_at_end = b.head_at_end;
        }
        bolts_res.push(BoltResult {
            name: b.name.clone(),
            size: format!("M{} {grade}", b.nominal),
            preload: b.preload,
            tension,
            proof_load: b.proof_load,
            utilisation: tension / b.proof_load,
            joint_open,
        });
    }
    Ok((sol, contacts, bolts_res, warnings))
}

#[cfg(test)]
mod tests {
    use crate::study::Study;

    fn run(preload: f64, pull: f64) -> crate::Summary {
        // 40×40×5 plate, Ø10 hole, resting on the floor z = 0, bolted down through the hole,
        // pulled up evenly over the top face.
        let text = format!(
            r#"
[geometry]
type = "box"
size = [1.0, 1.0, 1.0]
cells = [1, 1, 1]
[material]
name = "al-6061-t6"
[[constraint]]
type = "contact"
name = "floor"
where = {{ plane = {{ axis = "z", value = 0.0 }} }}
[[constraint]]
type = "bolt"
name = "bolt"
where = {{ cylinder = {{ point = [0.0, 0.0, 0.0], direction = [0.0, 0.0, 1.0], radius = 5.0 }} }}
preload = {preload}
[[load]]
type = "force"
where = {{ plane = {{ axis = "z", value = 5.0 }} }}
vector = [0.0, 0.0, {pull}]
"#
        );
        let study = Study::from_toml(&text).unwrap();
        let mesh = crate::bolts::tests::plate_with_hole();
        crate::run_static_inner(&study, mesh, None).unwrap().summary
    }

    #[test]
    fn bolt_joint_diagram() {
        let p = 10_000.0;
        let s0 = run(p, 0.0);
        let b0 = &s0.bolts[0];
        assert_eq!(b0.size, "M8 8.8"); // a Ø10 clearance hole takes an M8
        assert!((b0.tension - p).abs() < 1e-6 * p, "tension at rest {}", b0.tension);
        assert!(!b0.joint_open);
        // Floor carries the clamp force.
        assert!((s0.contacts[0].force[2] - p).abs() < 1e-3 * p, "{:?}", s0.contacts[0]);
        assert!(s0.results.equilibrium_error < 1e-6, "{}", s0.results.equilibrium_error);
        // Below separation the bolt sees only part of the external load.
        let s1 = run(p, 4_000.0);
        let t1 = s1.bolts[0].tension;
        assert!(t1 > p && t1 < p + 4_000.0, "tension {t1}");
        assert!(s1.results.equilibrium_error < 1e-6);
        // Far beyond the preload the joint opens and the bolt carries everything (≥ the pull).
        let s2 = run(p, 30_000.0);
        let b2 = &s2.bolts[0];
        assert!(b2.tension >= 30_000.0 * 0.999 && b2.tension < 30_000.0 * 1.3, "tension {}", b2.tension);
        assert!(s2.results.equilibrium_error < 1e-6);
        assert!(s2.contacts[0].in_contact < s0.contacts[0].in_contact);
    }

    #[test]
    fn pulled_block_lifts_off_contact() {
        // A plate resting on the floor, pinned at one edge, pulled up at the other: the floor
        // must not hold it down (frictionless contact releases where it pulls).
        let text = r#"
[geometry]
type = "box"
size = [60.0, 10.0, 6.0]
cells = [24, 4, 3]
[material]
name = "steel-1018"
[[constraint]]
type = "contact"
name = "floor"
where = { plane = { axis = "z", value = 0.0 } }
[[constraint]]
type = "fixed"
where = { plane = { axis = "x", value = 0.0 } }
[[load]]
type = "force"
where = { plane = { axis = "x", value = 60.0 } }
vector = [0.0, 0.0, 500.0]
"#;
        let study = Study::from_toml(text).unwrap();
        let mesh = crate::build_mesh(&study, std::path::Path::new(".")).unwrap();
        let s = crate::run_static_inner(&study, mesh, None).unwrap().summary;
        let floor = &s.contacts[0];
        assert!(floor.in_contact < 0.2, "{floor:?}");
        assert!(floor.force[2] >= -1e-6, "contact must only push: {floor:?}");
        assert!(s.results.max_displacement.location[0] > 59.0);
    }
}
