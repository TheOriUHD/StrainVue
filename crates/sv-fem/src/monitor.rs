//! Progress and cancellation for long solves.
//!
//! A caller (the desktop app) installs a [`Monitor`] on the thread that runs a job. The
//! solvers check it every iteration, so Stop takes effect within one iteration even when
//! a single solve would take minutes, and they report how far the current solve is, for a
//! progress bar. Without a monitor installed everything runs as before.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Monitor {
    cancel: AtomicBool,
    stage: Mutex<String>,
    /// Overall progress of the job, 0..1 (f64 bits; NaN = unknown).
    overall: AtomicU64,
    /// Progress of the solve running now, 0..1 (f64 bits).
    solve: AtomicU64,
    iterations: AtomicUsize,
    /// Where the solves run, e.g. "GPU · Apple M4 Pro (Metal)" or "CPU · 32 threads".
    device: Mutex<String>,
}

/// What a progress bar shows.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub stage: String,
    /// Overall progress, if the job knows it.
    pub overall: Option<f64>,
    /// Progress of the current solve (0 when none is running).
    pub solve: f64,
    pub iterations: usize,
    pub device: String,
}

impl Monitor {
    pub fn new() -> Arc<Self> {
        let m = Self::default();
        m.overall.store(f64::NAN.to_bits(), Ordering::Relaxed);
        Arc::new(m)
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn set_stage(&self, stage: &str, overall: Option<f64>) {
        if let Ok(mut s) = self.stage.lock()
            && *s != stage
        {
            *s = stage.to_string();
        }
        self.overall.store(overall.map_or(f64::NAN, |f| f.clamp(0.0, 1.0)).to_bits(), Ordering::Relaxed);
        self.solve.store(0f64.to_bits(), Ordering::Relaxed);
    }
    pub fn progress(&self) -> Progress {
        let overall = f64::from_bits(self.overall.load(Ordering::Relaxed));
        Progress {
            stage: self.stage.lock().map(|s| s.clone()).unwrap_or_default(),
            overall: overall.is_finite().then_some(overall),
            solve: f64::from_bits(self.solve.load(Ordering::Relaxed)),
            iterations: self.iterations.load(Ordering::Relaxed),
            device: self.device.lock().map(|s| s.clone()).unwrap_or_default(),
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Monitor>>> = const { RefCell::new(None) };
}

/// Install (or remove) the monitor for jobs run on this thread.
pub fn install(m: Option<Arc<Monitor>>) {
    CURRENT.with(|c| *c.borrow_mut() = m);
}

/// The monitor installed on this thread.
pub fn current() -> Option<Arc<Monitor>> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Stop was pressed for the job on this thread.
pub fn cancelled() -> bool {
    CURRENT.with(|c| c.borrow().as_ref().is_some_and(|m| m.is_cancelled()))
}

/// Set the stage shown for the job on this thread (no-op without a monitor).
pub fn stage(stage: &str, overall: Option<f64>) {
    CURRENT.with(|c| {
        if let Some(m) = c.borrow().as_ref() {
            m.set_stage(stage, overall);
        }
    });
}

/// Say where the solves of the job on this thread run (no-op without a monitor).
pub fn device(name: &str) {
    CURRENT.with(|c| {
        if let Some(m) = c.borrow().as_ref()
            && let Ok(mut d) = m.device.lock()
        {
            *d = name.to_string();
        }
    });
}

/// For solvers outside this crate (the GPU): records the residual like [`iteration`],
/// counts `done` more iterations, and returns true to stop.
pub fn report(rel: f64, tol: f64, done: usize) -> bool {
    CURRENT.with(|c| {
        let c = c.borrow();
        let Some(m) = c.as_ref() else { return false };
        let f = if rel > 0.0 && tol > 0.0 && tol < 1.0 { (rel.ln() / tol.ln()).clamp(0.0, 1.0) } else { 1.0 };
        m.solve.store(f.to_bits(), Ordering::Relaxed);
        m.iterations.fetch_add(done, Ordering::Relaxed);
        m.is_cancelled()
    })
}

/// Called by the iterative solvers each iteration: records how far the residual has
/// come (on a log scale, from 1 down to the tolerance) and returns true to stop.
pub(crate) fn iteration(rel: f64, tol: f64) -> bool {
    CURRENT.with(|c| {
        let c = c.borrow();
        let Some(m) = c.as_ref() else { return false };
        let f = if rel > 0.0 && tol > 0.0 && tol < 1.0 { (rel.ln() / tol.ln()).clamp(0.0, 1.0) } else { 1.0 };
        m.solve.store(f.to_bits(), Ordering::Relaxed);
        m.iterations.fetch_add(1, Ordering::Relaxed);
        m.is_cancelled()
    })
}
