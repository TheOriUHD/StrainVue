//! Reusable static system for repeated solves: contact iterations, bolt
//! preload, and incremental (live) load ramps.
//!
//! The stiffness is assembled once. Point springs (contact, bolt springs)
//! are added on the nodal diagonal blocks per solve, one AMG preconditioner
//! is built once (with all springs active), and each solve starts from the
//! previous displacement.

use crate::amg::{Amg, AmgOptions, build_elasticity_amg};
use crate::assembly::{Coloring, Csr, NodeGraph, assemble_stiffness};
use crate::bc::{Dirichlet, apply_dirichlet};
use crate::material::{MaterialField, von_mises};
use crate::solver::{PcgOptions, Preconditioner, SolveStats, pcg, pcg_flexible};
use crate::{AssemblyError, StaticSolution, Timings, error, internal_force, nodal_stress};
use sv_mesh::Mesh;

/// Runs the AMG preconditioner, the expensive part of every iteration, somewhere
/// faster than the CPU (a GPU). The CG iterations stay on the CPU in FP64.
pub trait Accelerator {
    /// Take a new AMG hierarchy (upload it). False when it cannot be used: the CPU runs it.
    fn load(&mut self, amg: &Amg) -> bool;
    /// z = M⁻¹ r. False on failure (the solve then finishes on the CPU).
    fn apply(&mut self, r: &[f64], z: &mut [f64]) -> bool;
    /// Where it runs, e.g. "GPU · Apple M4 Pro (Metal)".
    fn name(&self) -> String;
    /// Run the whole solve of k u = rhs (`u` the initial guess) on the device, if it can;
    /// `None` leaves it to CG on the CPU with [`Accelerator::apply`].
    fn solve(&mut self, _k: &Csr, _rhs: &[f64], _u: &mut [f64], _opt: &PcgOptions) -> Option<SolveStats> {
        None
    }
}

struct Accelerated<'a> {
    accel: &'a mut dyn Accelerator,
    failed: bool,
}

impl Preconditioner for Accelerated<'_> {
    fn apply(&mut self, r: &[f64], z: &mut [f64]) {
        if self.failed || !self.accel.apply(r, z) {
            self.failed = true;
            z.copy_from_slice(r);
        }
    }
    fn name(&self) -> &'static str {
        "accelerated SA-AMG"
    }
}

/// A spring from a node to ground along `dir`: force on the node −k (dir·u) dir.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub node: usize,
    pub dir: [f64; 3],
    pub k: f64,
}

impl Spring {
    pub fn stretch(&self, u: &[f64]) -> f64 {
        (0..3).map(|c| self.dir[c] * u[3 * self.node + c]).sum()
    }
}

pub struct StaticSystem<'a> {
    pub mesh: &'a Mesh,
    pub materials: &'a MaterialField,
    pub bc: Dirichlet,
    k0: Csr,
    graph: NodeGraph,
    coloring: Coloring,
    amg: Option<Amg>,
    /// Mean diagonal stiffness per node (for penalty scaling).
    pub node_stiffness: Vec<f64>,
    pub assembly_s: f64,
    /// Contact set the preconditioner was last built for (by `solve_with_contact`).
    built_for: Option<(usize, Vec<bool>)>,
    /// Runs the preconditioner on a GPU, when one is set and took the hierarchy.
    accel: Option<Box<dyn Accelerator>>,
    accel_ready: bool,
}

impl<'a> StaticSystem<'a> {
    pub fn new(mesh: &'a Mesh, materials: &'a MaterialField, bc: Dirichlet) -> Result<Self, AssemblyError> {
        let t = std::time::Instant::now();
        let graph = NodeGraph::build(mesh);
        let coloring = Coloring::build(mesh);
        let k0 = assemble_stiffness(mesh, materials, &graph, &coloring)?;
        let diag = k0.diagonal();
        let node_stiffness = diag.chunks(3).map(|d| (d[0] + d[1] + d[2]) / 3.0).collect();
        Ok(Self {
            mesh,
            materials,
            bc,
            k0,
            graph,
            coloring,
            amg: None,
            node_stiffness,
            assembly_s: t.elapsed().as_secs_f64(),
            built_for: None,
            accel: None,
            accel_ready: false,
        })
    }

    /// Run the preconditioner on `accel` from now on (the CPU stays the fallback).
    pub fn set_accelerator(&mut self, mut accel: Box<dyn Accelerator>) {
        self.accel_ready = self.amg.as_ref().is_some_and(|amg| accel.load(amg));
        self.accel = Some(accel);
    }

    /// Where the solves run: the accelerator's name, or `None` for the CPU.
    pub fn accelerator(&self) -> Option<String> {
        self.accel.as_ref().filter(|_| self.accel_ready).map(|a| a.name())
    }

    fn with_springs(&self, springs: &[Spring]) -> Csr {
        let mut k = self.k0.clone();
        for s in springs {
            let n = s.node as u32;
            let p = self.graph.adj[s.node].binary_search(&n).expect("diagonal block");
            for i in 0..3 {
                let base = k.row_ptr[3 * s.node + i] + 3 * p;
                for j in 0..3 {
                    k.vals[base + j] += s.k * s.dir[i] * s.dir[j];
                }
            }
        }
        k
    }

    /// Build the preconditioner on the stiffness with these springs (call with the stiffest set).
    pub fn prepare_preconditioner(&mut self, springs: &[Spring], opt: &AmgOptions) {
        self.built_for = None;
        let mut k = self.with_springs(springs);
        let mut rhs = vec![0.0; k.nrows];
        apply_dirichlet(&mut k, &mut rhs, &self.bc);
        self.amg = Some(build_elasticity_amg(&k, &self.mesh.nodes, opt));
        if let (Some(a), Some(amg)) = (self.accel.as_mut(), self.amg.as_ref()) {
            self.accel_ready = a.load(amg);
        }
    }

    /// Solve (K + springs) u = f. `u` is the initial guess on entry (prescribed values are enforced).
    pub fn solve(&mut self, load: &[f64], springs: &[Spring], u: &mut [f64], opt: &PcgOptions) -> SolveStats {
        if self.amg.is_none() {
            self.prepare_preconditioner(springs, &AmgOptions::default());
        }
        let mut k = self.with_springs(springs);
        let mut rhs = load.to_vec();
        self.materials.add_thermal_load(self.mesh, &mut rhs);
        apply_dirichlet(&mut k, &mut rhs, &self.bc);
        for (i, v) in self.bc.value.iter().enumerate() {
            if let Some(v) = v {
                u[i] = *v;
            }
        }
        if self.accel_ready
            && let Some(a) = self.accel.as_mut()
        {
            if let Some(st) = a.solve(&k, &rhs, u, opt) {
                return st;
            }
            let start = u.to_vec();
            let mut m = Accelerated { accel: a.as_mut(), failed: false };
            let mut st = pcg_flexible(&k, &rhs, u, &mut m, opt);
            if !m.failed {
                st.method = format!("PCG (FP64, CPU) + SA-AMG on {}", a.name());
                return st;
            }
            // The accelerator failed mid-solve: finish on the CPU from where it started.
            self.accel_ready = false;
            u.copy_from_slice(&start);
        }
        let amg = self.amg.as_mut().unwrap();
        pcg(&k, &rhs, u, amg, opt)
    }

    /// Stresses, reactions (including spring forces) and the error estimate for `u`.
    pub fn postprocess(
        &self,
        u: Vec<f64>,
        load: &[f64],
        springs: &[Spring],
        stats: SolveStats,
        solve_s: f64,
    ) -> StaticSolution {
        let t = std::time::Instant::now();
        let stress = nodal_stress(self.mesh, self.materials, &u, &self.coloring);
        let vm = stress.iter().map(von_mises).collect();
        let err = error::zz_estimate(self.mesh, self.materials, &u, &stress);
        let mut reaction = internal_force(self.mesh, self.materials, &u, &self.coloring);
        // Reaction = internal − external at constrained DOFs; springs carry their own force.
        for (i, r) in reaction.iter_mut().enumerate() {
            *r = if self.bc.value[i].is_some() { *r - load[i] } else { 0.0 };
        }
        // Force the support exerts on the part through each spring: −k (d·u) d.
        for s in springs {
            let f = -s.k * s.stretch(&u);
            for c in 0..3 {
                reaction[3 * s.node + c] += f * s.dir[c];
            }
        }
        StaticSolution {
            displacement: u,
            stress,
            von_mises: vm,
            reaction,
            stats,
            error: err,
            amg_levels: self.amg.as_ref().map(|a| a.info.clone()).unwrap_or_default(),
            timings: Timings {
                assembly_s: self.assembly_s,
                solve_s,
                post_s: t.elapsed().as_secs_f64(),
                ..Default::default()
            },
            ndof: self.k0.nrows,
            nnz: self.k0.nnz(),
            colors: self.coloring.colors.len(),
        }
    }
}

/// Contact penalty relative to the node's own stiffness: stiff enough that penetration
/// is a few percent of the local deformation, soft enough to keep PCG well conditioned.
pub const CONTACT_PENALTY: f64 = 20.0;

/// A compression-only contact point against a rigid support.
#[derive(Clone, Copy, Debug)]
pub struct ContactPoint {
    pub node: usize,
    /// Unit outward normal of the part surface (pointing into the support).
    pub normal: [f64; 3],
    /// Penalty stiffness (N/mm).
    pub k: f64,
}

/// Outcome of the contact iterations.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct ContactStats {
    pub iterations: usize,
    pub active: usize,
    pub total: usize,
    pub converged: bool,
}

/// Solve with fixed springs plus compression-only contacts (active-set iterations).
/// Returns the active flags so a following solve (next load step) can start from them.
pub fn solve_with_contact(
    sys: &mut StaticSystem,
    load: &[f64],
    fixed_springs: &[Spring],
    contacts: &[ContactPoint],
    active: &mut Vec<bool>,
    u: &mut [f64],
    opt: &PcgOptions,
) -> (Vec<Spring>, SolveStats, ContactStats) {
    let push = |c: &ContactPoint, u: &[f64]| (0..3).map(|k| c.normal[k] * u[3 * c.node + k]).sum::<f64>();
    if active.len() != contacts.len() {
        // First solve: probe with very soft springs on every point (keeps a part that only
        // rests on its supports from floating) and engage where it presses. Starting from
        // the right side of the answer avoids peeling the contact off one row at a time.
        let start = u.to_vec();
        let mut springs = fixed_springs.to_vec();
        springs.extend(contacts.iter().map(|c| Spring { node: c.node, dir: c.normal, k: 1e-3 * c.k }));
        let probe = PcgOptions { rel_tol: opt.rel_tol.max(1e-6), ..*opt };
        sys.solve(load, &springs, u, &probe);
        *active = contacts.iter().map(|c| push(c, u) > 0.0).collect();
        u.copy_from_slice(&start);
    }
    // Loose tolerance while the contact set is still changing, full tolerance at the end.
    let loose = PcgOptions { rel_tol: opt.rel_tol.max(1e-7), ..*opt };
    let mut last_stats = None;
    let mut iterations = 0;
    let mut converged = contacts.is_empty();
    let mut settled = false;
    let mut built_for: Option<(usize, Vec<bool>)> = sys.built_for.take().filter(|b| b.0 == fixed_springs.len());
    for it in 0..60 {
        iterations = it + 1;
        let mut springs = fixed_springs.to_vec();
        springs.extend(contacts.iter().zip(active.iter()).filter(|(_, a)| **a).map(|(c, _)| Spring {
            node: c.node,
            dir: c.normal,
            k: c.k,
        }));
        // The contact springs are stiff: a preconditioner built for another contact set
        // costs hundreds of PCG iterations, so rebuild it (cheap next to that).
        // Skip the rebuild when the contact set barely changed since the last one.
        let changed_since =
            built_for.as_ref().map_or(usize::MAX, |b| b.1.iter().zip(active.iter()).filter(|(a, b)| a != b).count());
        if !contacts.is_empty() && changed_since > 0 {
            built_for = Some((fixed_springs.len(), active.clone()));
            let t = std::time::Instant::now();
            sys.prepare_preconditioner(&springs, &AmgOptions::default());
            if std::env::var_os("STRAINVUE_DEBUG").is_some() {
                eprintln!("  amg rebuild {:.2} s", t.elapsed().as_secs_f64());
            }
        }
        let st = sys.solve(load, &springs, u, if settled || contacts.is_empty() { opt } else { &loose });
        if std::env::var_os("STRAINVUE_DEBUG").is_some() {
            eprintln!(
                "contact it {it}: pcg {} it, res {:.1e}, active {}",
                st.iterations,
                st.rel_residual,
                active.iter().filter(|a| **a).count()
            );
        }
        last_stats = Some((springs, st));
        // Switching tolerance relative to the current deformation.
        let umax = u.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let tol = 1e-6 * umax;
        if contacts.is_empty() {
            converged = true;
            break;
        }
        if settled {
            converged = true;
            break;
        }
        let mut changed = 0;
        for (c, a) in contacts.iter().zip(active.iter_mut()) {
            let push = push(c, u);
            if *a && push < -tol {
                *a = false; // pulling away: release
                changed += 1;
            } else if !*a && push > tol {
                *a = true; // moving into the support: engage
                changed += 1;
            }
        }
        if changed == 0 {
            // Set is stable: one more solve at full accuracy (unless already there).
            if loose.rel_tol <= opt.rel_tol {
                converged = true;
                break;
            }
            settled = true;
        }
    }
    sys.built_for = built_for;
    let (springs, stats) = last_stats.unwrap();
    let n_active = active.iter().filter(|a| **a).count();
    (springs, stats, ContactStats { iterations, active: n_active, total: contacts.len(), converged })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::{Elastic, Isotropic};

    /// A block resting on a frictionless floor (contact on z = 0), pressed down near one
    /// end and pulled up at the other: the pulled end must lift off, the pressed end stay.
    #[test]
    fn block_lifts_off_where_pulled() {
        let mesh = sv_mesh::to_tet10(&sv_mesh::box_tet4([40.0, 10.0, 10.0], [8, 2, 2]));
        let mat = MaterialField::uniform(Elastic::Isotropic(Isotropic::new(1000.0, 0.3)), mesh.tets.len());
        let mut bc = Dirichlet::new(3 * mesh.nodes.len());
        // Stop rigid sliding: fix x and y at one node line.
        for (n, p) in mesh.nodes.iter().enumerate() {
            if p[0] == 0.0 && p[2] == 0.0 {
                bc.value[3 * n] = Some(0.0);
                bc.value[3 * n + 1] = Some(0.0);
            }
        }
        let mut sys = StaticSystem::new(&mesh, &mat, bc).unwrap();
        let floor: Vec<ContactPoint> = mesh
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, p)| p[2] == 0.0)
            .map(|(n, _)| ContactPoint {
                node: n,
                normal: [0.0, 0.0, -1.0],
                k: CONTACT_PENALTY * sys.node_stiffness[n],
            })
            .collect();
        let faces = mesh.boundary_faces();
        let top = |x0: f64, x1: f64| {
            faces
                .iter()
                .filter(|f| {
                    f.nodes.iter().all(|&n| {
                        let p = mesh.nodes[n as usize];
                        p[2] == 10.0 && p[0] >= x0 && p[0] <= x1
                    })
                })
                .copied()
                .collect::<Vec<_>>()
        };
        let mut load = vec![0.0; 3 * mesh.nodes.len()];
        // Resultant 75 N down at x ≈ 7.5 (inside the base, so the block is stable) but well
        // left of centre, so contact pressure would turn negative on the right: it lifts.
        crate::bc::add_total_force(&mesh, &top(10.0, 20.0), [0.0, 0.0, -100.0], &mut load);
        crate::bc::add_total_force(&mesh, &top(35.0, 40.0), [0.0, 0.0, 25.0], &mut load);
        let mut active = Vec::new();
        let mut u = vec![0.0; 3 * mesh.nodes.len()];
        sys.prepare_preconditioner(
            &floor.iter().map(|c| Spring { node: c.node, dir: c.normal, k: c.k }).collect::<Vec<_>>(),
            &Default::default(),
        );
        let (springs, stats, cs) =
            solve_with_contact(&mut sys, &load, &[], &floor, &mut active, &mut u, &PcgOptions::default());
        assert!(stats.converged && cs.converged, "{cs:?}");
        assert!(cs.active > 0 && cs.active < cs.total, "partial contact expected: {cs:?}");
        // The pulled end (x = 40) lifts: positive uz on the floor there.
        let lifted =
            mesh.nodes.iter().enumerate().filter(|(_, p)| p[0] == 40.0 && p[2] == 0.0).all(|(n, _)| u[3 * n + 2] > 0.0);
        assert!(lifted, "far end should lift off");
        // Contact forces only push (never pull) and balance the net vertical load (70 N down).
        let sol = sys.postprocess(u, &load, &springs, stats, 0.0);
        let rz: f64 = (0..mesh.nodes.len()).map(|n| sol.reaction[3 * n + 2]).sum();
        assert!((rz - 75.0).abs() < 1e-3 * 75.0, "net reaction {rz}");
    }
}
