//! Iterative linear solvers (FP64).
//!
//! Reductions use fixed-size chunks summed in order, so results do not depend
//! on the number of threads.

use crate::assembly::Csr;
use rayon::prelude::*;
use serde::Serialize;

const CHUNK: usize = 8192;

/// Fewest vector entries per parallel task. Below this, splitting an update across the
/// thread pool costs more in coordination than the arithmetic (a 12k-DOF solve spent most
/// of its time waking threads); small vectors run on one thread, large ones still use all.
pub const PAR_MIN: usize = 16 * 1024;

pub fn dot(a: &[f64], b: &[f64]) -> f64 {
    if a.len() <= 2 * CHUNK {
        // Same order as the chunked sum below, so results do not change.
        return a
            .chunks(CHUNK)
            .zip(b.chunks(CHUNK))
            .map(|(x, y)| x.iter().zip(y).map(|(p, q)| p * q).sum::<f64>())
            .sum();
    }
    let parts: Vec<f64> =
        a.par_chunks(CHUNK).zip(b.par_chunks(CHUNK)).map(|(x, y)| x.iter().zip(y).map(|(p, q)| p * q).sum()).collect();
    parts.iter().sum()
}

/// z ≈ A⁻¹ r. Must be symmetric positive definite for CG.
pub trait Preconditioner {
    fn apply(&mut self, r: &[f64], z: &mut [f64]);
    fn name(&self) -> &'static str;
}

pub struct Jacobi {
    inv_diag: Vec<f64>,
}

impl Jacobi {
    pub fn new(a: &Csr) -> Self {
        Self { inv_diag: a.diagonal().into_par_iter().map(|d| if d != 0.0 { 1.0 / d } else { 1.0 }).collect() }
    }
}

impl Preconditioner for Jacobi {
    fn apply(&mut self, r: &[f64], z: &mut [f64]) {
        z.par_iter_mut()
            .zip(r)
            .zip(&self.inv_diag)
            .with_min_len(crate::solver::PAR_MIN)
            .for_each(|((zi, ri), di)| *zi = ri * di);
    }
    fn name(&self) -> &'static str {
        "Jacobi"
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PcgOptions {
    /// Stop when ‖r‖ / ‖b‖ falls below this.
    pub rel_tol: f64,
    pub max_iter: usize,
}

impl Default for PcgOptions {
    fn default() -> Self {
        Self { rel_tol: 1e-10, max_iter: 50_000 }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SolveStats {
    pub method: String,
    pub iterations: usize,
    pub rel_residual: f64,
    pub converged: bool,
    /// Relative residual after each iteration.
    pub history: Vec<f64>,
}

/// Preconditioned conjugate gradients for SPD `a`. `x` holds the initial guess.
pub fn pcg(a: &Csr, b: &[f64], x: &mut [f64], m: &mut dyn Preconditioner, opt: &PcgOptions) -> SolveStats {
    let n = a.nrows;
    assert!(b.len() == n && x.len() == n);
    let method = format!("PCG + {} (FP64)", m.name());
    let mut history = Vec::new();

    let mut r = vec![0.0; n];
    a.spmv(x, &mut r);
    r.par_iter_mut().zip(b).with_min_len(crate::solver::PAR_MIN).for_each(|(ri, bi)| *ri = bi - *ri);

    let b_norm = dot(b, b).sqrt();
    if b_norm == 0.0 {
        x.fill(0.0);
        return SolveStats { method, iterations: 0, rel_residual: 0.0, converged: true, history };
    }

    let mut z = vec![0.0; n];
    m.apply(&r, &mut z);
    let mut p = z.clone();
    let mut ap = vec![0.0; n];
    let mut rz = dot(&r, &z);
    let mut rel = dot(&r, &r).sqrt() / b_norm;

    for it in 0..opt.max_iter {
        if rel < opt.rel_tol {
            return SolveStats { method, iterations: it, rel_residual: rel, converged: true, history };
        }
        if crate::monitor::iteration(rel, opt.rel_tol) {
            return SolveStats { method, iterations: it, rel_residual: rel, converged: false, history };
        }
        a.spmv(&p, &mut ap);
        let alpha = rz / dot(&p, &ap);
        x.par_iter_mut().zip(&p).with_min_len(crate::solver::PAR_MIN).for_each(|(xi, pi)| *xi += alpha * pi);
        r.par_iter_mut().zip(&ap).with_min_len(crate::solver::PAR_MIN).for_each(|(ri, api)| *ri -= alpha * api);
        rel = dot(&r, &r).sqrt() / b_norm;
        history.push(rel);
        m.apply(&r, &mut z);
        let rz_new = dot(&r, &z);
        let beta = rz_new / rz;
        rz = rz_new;
        p.par_iter_mut().zip(&z).with_min_len(crate::solver::PAR_MIN).for_each(|(pi, zi)| *pi = zi + beta * *pi);
    }
    let converged = rel < opt.rel_tol;
    SolveStats { method, iterations: opt.max_iter, rel_residual: rel, converged, history }
}

/// Flexible PCG (Polak–Ribière β) for preconditioners that are only approximately
/// fixed and symmetric, e.g. an FP32 V-cycle on a GPU.
pub fn pcg_flexible(a: &Csr, b: &[f64], x: &mut [f64], m: &mut dyn Preconditioner, opt: &PcgOptions) -> SolveStats {
    let n = a.nrows;
    let method = format!("flexible PCG + {} (FP64)", m.name());
    let mut history = Vec::new();
    let mut r = vec![0.0; n];
    a.spmv(x, &mut r);
    r.par_iter_mut().zip(b).with_min_len(crate::solver::PAR_MIN).for_each(|(ri, bi)| *ri = bi - *ri);
    let b_norm = dot(b, b).sqrt();
    if b_norm == 0.0 {
        x.fill(0.0);
        return SolveStats { method, iterations: 0, rel_residual: 0.0, converged: true, history };
    }
    let mut z = vec![0.0; n];
    m.apply(&r, &mut z);
    let mut p = z.clone();
    let mut ap = vec![0.0; n];
    let mut r_old = r.clone();
    let mut rz = dot(&r, &z);
    let mut rel = dot(&r, &r).sqrt() / b_norm;
    for it in 0..opt.max_iter {
        if rel < opt.rel_tol {
            return SolveStats { method, iterations: it, rel_residual: rel, converged: true, history };
        }
        if crate::monitor::iteration(rel, opt.rel_tol) {
            return SolveStats { method, iterations: it, rel_residual: rel, converged: false, history };
        }
        a.spmv(&p, &mut ap);
        let alpha = rz / dot(&p, &ap);
        x.par_iter_mut().zip(&p).with_min_len(crate::solver::PAR_MIN).for_each(|(xi, pi)| *xi += alpha * pi);
        r_old.copy_from_slice(&r);
        r.par_iter_mut().zip(&ap).with_min_len(crate::solver::PAR_MIN).for_each(|(ri, api)| *ri -= alpha * api);
        rel = dot(&r, &r).sqrt() / b_norm;
        history.push(rel);
        m.apply(&r, &mut z);
        let rz_new = dot(&r, &z);
        let beta = ((rz_new - dot(&r_old, &z)) / rz).max(0.0);
        rz = rz_new;
        p.par_iter_mut().zip(&z).with_min_len(crate::solver::PAR_MIN).for_each(|(pi, zi)| *pi = zi + beta * *pi);
    }
    let converged = rel < opt.rel_tol;
    SolveStats { method, iterations: opt.max_iter, rel_residual: rel, converged, history }
}
