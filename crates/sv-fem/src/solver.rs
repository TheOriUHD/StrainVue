//! Iterative linear solvers (FP64).
//!
//! Reductions use fixed-size chunks summed in order, so results do not depend
//! on the number of threads.

use crate::assembly::Csr;
use rayon::prelude::*;
use serde::Serialize;

const CHUNK: usize = 8192;

pub fn dot(a: &[f64], b: &[f64]) -> f64 {
    let parts: Vec<f64> = a
        .par_chunks(CHUNK)
        .zip(b.par_chunks(CHUNK))
        .map(|(x, y)| x.iter().zip(y).map(|(p, q)| p * q).sum())
        .collect();
    parts.iter().sum()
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

#[derive(Clone, Copy, Debug, Serialize)]
pub struct SolveStats {
    pub method: &'static str,
    pub iterations: usize,
    pub rel_residual: f64,
    pub converged: bool,
}

/// Jacobi-preconditioned conjugate gradients for SPD `a`. `x` holds the initial guess.
pub fn pcg_jacobi(a: &Csr, b: &[f64], x: &mut [f64], opt: &PcgOptions) -> SolveStats {
    let n = a.nrows;
    assert!(b.len() == n && x.len() == n);
    let inv_diag: Vec<f64> = a.diagonal().into_par_iter().map(|d| if d != 0.0 { 1.0 / d } else { 1.0 }).collect();

    let mut r = vec![0.0; n];
    a.spmv(x, &mut r);
    r.par_iter_mut().zip(b).for_each(|(ri, bi)| *ri = bi - *ri);

    let b_norm = dot(b, b).sqrt();
    let stats = |iterations, res: f64, converged| SolveStats {
        method: "PCG + Jacobi (FP64)",
        iterations,
        rel_residual: res,
        converged,
    };
    if b_norm == 0.0 {
        x.fill(0.0);
        return stats(0, 0.0, true);
    }

    let mut z: Vec<f64> = r.par_iter().zip(&inv_diag).map(|(ri, di)| ri * di).collect();
    let mut p = z.clone();
    let mut ap = vec![0.0; n];
    let mut rz = dot(&r, &z);
    let mut rel = dot(&r, &r).sqrt() / b_norm;

    for it in 0..opt.max_iter {
        if rel < opt.rel_tol {
            return stats(it, rel, true);
        }
        a.spmv(&p, &mut ap);
        let alpha = rz / dot(&p, &ap);
        x.par_iter_mut().zip(&p).for_each(|(xi, pi)| *xi += alpha * pi);
        r.par_iter_mut().zip(&ap).for_each(|(ri, api)| *ri -= alpha * api);
        rel = dot(&r, &r).sqrt() / b_norm;
        z.par_iter_mut().zip(&r).zip(&inv_diag).for_each(|((zi, ri), di)| *zi = ri * di);
        let rz_new = dot(&r, &z);
        let beta = rz_new / rz;
        rz = rz_new;
        p.par_iter_mut().zip(&z).for_each(|(pi, zi)| *pi = zi + beta * *pi);
    }
    stats(opt.max_iter, rel, rel < opt.rel_tol)
}
