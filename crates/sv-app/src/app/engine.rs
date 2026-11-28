//! The solver engine: one long-lived background thread that keeps the breaking test's
//! system ready.
//!
//! Whenever the part, supports or material settle (no change for a moment), the app asks
//! the engine to *warm* that setup: it prepares the supports, assembles and preconditions
//! the system, and solves the unloaded state and the first unit of load, silently. When
//! the breaking test then starts it only has to raise the load. Changing only the loads
//! keeps the assembled system and redoes just the two start solves.
//!
//! Every job runs with a [`Monitor`] installed, so Stop (or a newer request) interrupts
//! even a single long solve, and the app can show what the engine is doing.

use super::breaking::RampMsg;
use eframe::egui;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use sv_core::loadtest::{RampLoads, RampSetup, RampStart, loads_key, setup_key};
use sv_core::study::Study;
use sv_fem::monitor::{self, Monitor};
use sv_mesh::Mesh;

/// What a breaking test is run on: the placed mesh (with its generation number, which
/// changes whenever the mesh does) and the study.
#[derive(Clone)]
pub(super) struct Job {
    pub generation: u64,
    pub mesh: Arc<Mesh>,
    pub study: Study,
}

impl Job {
    /// (mesh generation, setup key, loads key): equal keys give equal results.
    pub fn key(&self) -> (u64, u64, u64) {
        (self.generation, setup_key(&self.study), loads_key(&self.study))
    }
}

enum Cmd {
    Warm(Job, Arc<Monitor>),
    Ramp { job: Job, monitor: Arc<Monitor>, tx: Sender<RampMsg>, ctx: egui::Context },
}

impl Cmd {
    fn job(&self) -> &Job {
        match self {
            Cmd::Warm(j, _) | Cmd::Ramp { job: j, .. } => j,
        }
    }
    fn monitor(&self) -> &Arc<Monitor> {
        match self {
            Cmd::Warm(_, m) | Cmd::Ramp { monitor: m, .. } => m,
        }
    }
}

pub(super) struct Engine {
    tx: Sender<Cmd>,
    /// The last warm-up asked for (key and its monitor, to call it off when superseded).
    warming: Option<((u64, u64, u64), Arc<Monitor>)>,
}

impl Default for Engine {
    fn default() -> Self {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("strainvue-engine".into())
            .spawn(move || {
                // A panic inside a job drops that job (its test reports the failure) and
                // the engine carries on with the next request.
                while std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker(&rx))).is_err() {}
            })
            .expect("start the solver thread");
        Self { tx, warming: None }
    }
}

impl Engine {
    /// Get this setup ready in the background (no-op if it already is, or is on its way).
    pub fn warm(&mut self, job: Job) {
        let key = job.key();
        if self.warming.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        self.supersede();
        let m = Monitor::new();
        self.warming = Some((key, m.clone()));
        let _ = self.tx.send(Cmd::Warm(job, m));
    }

    /// Run the breaking test; steps and the result arrive on the returned channel.
    pub fn ramp(&mut self, job: Job, monitor: Arc<Monitor>, ctx: &egui::Context) -> Receiver<RampMsg> {
        // A warm-up of this very setup is the start of this test: let it finish.
        if self.warming.as_ref().is_some_and(|(k, _)| *k != job.key()) {
            self.supersede();
        }
        let (tx, rx) = channel();
        let _ = self.tx.send(Cmd::Ramp { job, monitor, tx, ctx: ctx.clone() });
        rx
    }

    fn supersede(&mut self) {
        if let Some((_, m)) = self.warming.take() {
            m.cancel();
        }
    }
}

/// Wait for the next request, then take whatever else is queued: the newest test wins
/// over warm-ups, the newest warm-up over older ones; cancelled tests are dropped.
fn next(rx: &Receiver<Cmd>, first: Option<Cmd>) -> Option<Cmd> {
    let mut best = match first {
        Some(c) => c,
        None => rx.recv().ok()?,
    };
    loop {
        match rx.try_recv() {
            Ok(c) => {
                let keep_old = matches!(best, Cmd::Ramp { .. }) && matches!(c, Cmd::Warm(..));
                let old_dead = best.monitor().is_cancelled();
                if !keep_old || old_dead {
                    best = c;
                }
            }
            Err(TryRecvError::Empty) => return Some(best),
            Err(TryRecvError::Disconnected) => return Some(best),
        }
    }
}

fn fail(cmd: &Cmd, e: anyhow::Error) {
    if let Cmd::Ramp { tx, ctx, monitor, .. } = cmd {
        let msg = if monitor.is_cancelled() { "Stopped.".to_string() } else { format!("{e:#}") };
        let _ = tx.send(RampMsg::Done(Err(msg)));
        ctx.request_repaint();
    }
}

fn worker(rx: &Receiver<Cmd>) {
    let mut pending: Option<Cmd> = None;
    loop {
        // Outer loop: one setup (mesh, supports, material) at a time.
        let Some(cmd) = next(rx, pending.take()) else { return };
        if cmd.monitor().is_cancelled() {
            fail(&cmd, anyhow::anyhow!("stopped"));
            continue;
        }
        monitor::install(Some(cmd.monitor().clone()));
        let job = cmd.job().clone();
        let skey = setup_key(&job.study);
        let setup = match RampSetup::new(&job.study, (*job.mesh).clone()) {
            Ok(s) => s,
            Err(e) => {
                fail(&cmd, e);
                continue;
            }
        };
        let mut sess = match setup.session() {
            Ok(s) => s,
            Err(e) => {
                fail(&cmd, e);
                continue;
            }
        };
        let mut primed: Option<(u64, RampLoads, RampStart)> = None;
        let mut current = Some(cmd);
        loop {
            // Inner loop: requests on this setup (any loads).
            let cmd = match current.take() {
                Some(c) => c,
                None => match next(rx, None) {
                    Some(c) => c,
                    None => return,
                },
            };
            let j = cmd.job();
            if j.generation != job.generation || setup_key(&j.study) != skey {
                pending = Some(cmd);
                break;
            }
            if cmd.monitor().is_cancelled() {
                fail(&cmd, anyhow::anyhow!("stopped"));
                continue;
            }
            monitor::install(Some(cmd.monitor().clone()));
            let lkey = loads_key(&j.study);
            if primed.as_ref().is_none_or(|p| p.0 != lkey) {
                primed = None;
                let r = setup.loads(&j.study).and_then(|l| {
                    let s = setup.start(&mut sess, &l)?;
                    Ok((lkey, l, s))
                });
                match r {
                    Ok(p) => primed = Some(p),
                    Err(e) => {
                        fail(&cmd, e);
                        continue;
                    }
                }
            }
            let Cmd::Ramp { job: rj, monitor: m, tx, ctx } = &cmd else { continue };
            let (_, loads, start) = primed.as_ref().expect("primed above");
            let send = |msg: RampMsg| {
                let _ = tx.send(msg);
                ctx.request_repaint();
            };
            let t0 = std::time::Instant::now();
            let r = setup.run(
                &mut sess,
                loads,
                start,
                rj.study.mesh.size,
                3.0,
                &mut |step| {
                    send(RampMsg::Step(Box::new(step)));
                    !m.is_cancelled()
                },
                true,
            );
            match r {
                Ok((mut r, fields)) => {
                    r.seconds = t0.elapsed().as_secs_f64();
                    send(RampMsg::Done(Ok(Box::new(r))));
                    let b = if m.is_cancelled() {
                        None
                    } else {
                        sv_core::loadtest::buckling_factor(&rj.study, &fields).ok().flatten()
                    };
                    send(RampMsg::Buckling(b, !m.is_cancelled()));
                }
                Err(e) => fail(&cmd, e),
            }
        }
    }
}
