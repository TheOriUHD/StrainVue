//! Smoothed-aggregation algebraic multigrid (SA-AMG) for 3D elasticity.
//!
//! - Near-nullspace: the six rigid-body modes, so coarse levels represent
//!   translation and rotation exactly (essential for elasticity).
//! - Node-level strength of connection on 3x3 blocks, Vaněk-style
//!   three-pass aggregation, tentative prolongator from a per-aggregate QR of
//!   the nullspace, one damped-Jacobi prolongator smoothing step.
//! - Chebyshev polynomial smoothing (parallel and symmetric: GPU-friendly).
//! - Dense Cholesky on the coarsest level.
//!
//! Setup is fully deterministic; this is the hierarchy that GPU backends
//! will receive (built here, applied on device), per PLAN.md §2.1.

use crate::assembly::Csr;
use crate::solver::{Preconditioner, dot};
use crate::sparse::{add, spgemm};
use rayon::prelude::*;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct AmgOptions {
    /// Strength-of-connection threshold θ.
    pub theta: f64,
    /// Stop coarsening below this many unknowns.
    pub coarse_size: usize,
    pub max_levels: usize,
    /// Chebyshev polynomial degree for pre- and post-smoothing.
    pub smoother_degree: usize,
}

impl Default for AmgOptions {
    fn default() -> Self {
        Self { theta: 0.02, coarse_size: 800, max_levels: 12, smoother_degree: 3 }
    }
}

struct Level {
    a: Csr,
    inv_diag: Vec<f64>,
    lambda_max: f64,
    /// Prolongation to this level from the next coarser one, and its transpose.
    p: Option<Csr>,
    r: Option<Csr>,
    // Work vectors.
    x: Vec<f64>,
    b: Vec<f64>,
    res: Vec<f64>,
    d: Vec<f64>,
    tmp: Vec<f64>,
}

/// Per-level statistics.
#[derive(Clone, Debug, Serialize)]
pub struct LevelInfo {
    pub unknowns: usize,
    pub nonzeros: usize,
}

pub struct Amg {
    levels: Vec<Level>,
    coarse: DenseCholesky,
    degree: usize,
    pub info: Vec<LevelInfo>,
}

impl Amg {
    /// Operator complexity: total nonzeros over all levels / finest nonzeros.
    pub fn operator_complexity(&self) -> f64 {
        let fine = self.info[0].nonzeros as f64;
        self.info.iter().map(|l| l.nonzeros as f64).sum::<f64>() / fine
    }
}

/// Unknown ranges per "node" of a level (finest: 3 per mesh node; coarse: per aggregate).
struct NodeMap {
    start: Vec<usize>, // len = nodes + 1
}

impl NodeMap {
    fn nodes(&self) -> usize {
        self.start.len() - 1
    }
    fn range(&self, n: usize) -> std::ops::Range<usize> {
        self.start[n]..self.start[n + 1]
    }
    fn dof_to_node(&self) -> Vec<u32> {
        let mut m = vec![0u32; *self.start.last().unwrap()];
        for n in 0..self.nodes() {
            for d in self.range(n) {
                m[d] = n as u32;
            }
        }
        m
    }
}

/// Rigid-body modes at nodal coordinates (centred for conditioning).
/// Constrained (identity) rows get zero rows.
pub fn rigid_body_modes(coords: &[[f64; 3]], fixed: &[bool]) -> Vec<[f64; 6]> {
    let n = coords.len() as f64;
    let c = [0, 1, 2].map(|a| coords.iter().map(|p| p[a]).sum::<f64>() / n);
    let mut ns = vec![[0.0; 6]; 3 * coords.len()];
    for (i, p) in coords.iter().enumerate() {
        let [x, y, z] = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
        ns[3 * i] = [1.0, 0.0, 0.0, 0.0, z, -y];
        ns[3 * i + 1] = [0.0, 1.0, 0.0, -z, 0.0, x];
        ns[3 * i + 2] = [0.0, 0.0, 1.0, y, -x, 0.0];
    }
    for (d, row) in ns.iter_mut().enumerate() {
        if fixed[d] {
            *row = [0.0; 6];
        }
    }
    ns
}

/// Rows whose off-diagonal entries are all zero (eliminated Dirichlet DOFs).
pub fn identity_rows(a: &Csr) -> Vec<bool> {
    (0..a.nrows)
        .into_par_iter()
        .map(|r| {
            let (c, v) = a.row(r);
            c.iter().zip(v).all(|(&ci, &vi)| ci as usize == r || vi == 0.0)
        })
        .collect()
}

fn spectral_radius_dinv_a(a: &Csr, inv_diag: &[f64]) -> f64 {
    let n = a.nrows;
    let mut v: Vec<f64> = (0..n).map(|i| ((i as f64 * 0.618_033_988_7).fract() - 0.5) + 1e-3).collect();
    let mut w = vec![0.0; n];
    let mut lambda = 1.0;
    for _ in 0..20 {
        let nv = dot(&v, &v).sqrt();
        v.par_iter_mut().with_min_len(crate::solver::PAR_MIN).for_each(|x| *x /= nv);
        a.spmv(&v, &mut w);
        w.par_iter_mut().zip(inv_diag).with_min_len(crate::solver::PAR_MIN).for_each(|(x, d)| *x *= d);
        lambda = dot(&w, &w).sqrt();
        std::mem::swap(&mut v, &mut w);
    }
    // Power iteration approaches ρ(D⁻¹A) from below; pad it.
    (lambda * 1.1).max(1e-12)
}

/// Node-level strong connections: |A_ij|_F ≥ θ √(|A_ii|_F |A_jj|_F).
fn strength(a: &Csr, nodes: &NodeMap, theta: f64) -> Vec<Vec<u32>> {
    let d2n = nodes.dof_to_node();
    let nn = nodes.nodes();
    let blocks: Vec<Vec<(u32, f64)>> = (0..nn)
        .into_par_iter()
        .map(|n| {
            let mut acc: Vec<(u32, f64)> = Vec::new();
            for r in nodes.range(n) {
                let (c, v) = a.row(r);
                for (&ci, &vi) in c.iter().zip(v) {
                    acc.push((d2n[ci as usize], vi * vi));
                }
            }
            acc.sort_unstable_by_key(|e| e.0);
            let mut out: Vec<(u32, f64)> = Vec::with_capacity(acc.len() / 4);
            for (j, s) in acc {
                match out.last_mut() {
                    Some(last) if last.0 == j => last.1 += s,
                    _ => out.push((j, s)),
                }
            }
            out
        })
        .collect();
    let diag: Vec<f64> =
        (0..nn).map(|n| blocks[n].iter().find(|e| e.0 as usize == n).map_or(0.0, |e| e.1.sqrt())).collect();
    (0..nn)
        .into_par_iter()
        .map(|n| {
            blocks[n]
                .iter()
                .filter(|&&(j, s)| {
                    j as usize != n && s.sqrt() >= theta * (diag[n] * diag[j as usize]).sqrt() && s > 0.0
                })
                .map(|&(j, _)| j)
                .collect()
        })
        .collect()
}

/// Three-pass aggregation. Returns aggregate id per node (u32::MAX = isolated) and count.
fn aggregate(strong: &[Vec<u32>]) -> (Vec<u32>, usize) {
    const NONE: u32 = u32::MAX;
    let n = strong.len();
    let mut agg = vec![NONE; n];
    let mut count = 0u32;
    // Pass 1: root nodes whose whole strong neighbourhood is free.
    for i in 0..n {
        if strong[i].is_empty() || agg[i] != NONE {
            continue;
        }
        if strong[i].iter().all(|&j| agg[j as usize] == NONE) {
            agg[i] = count;
            for &j in &strong[i] {
                agg[j as usize] = count;
            }
            count += 1;
        }
    }
    // Pass 2: attach leftovers to a neighbouring pass-1 aggregate.
    let snapshot = agg.clone();
    for i in 0..n {
        if strong[i].is_empty() || agg[i] != NONE {
            continue;
        }
        if let Some(&j) = strong[i].iter().find(|&&j| snapshot[j as usize] != NONE) {
            agg[i] = snapshot[j as usize];
        }
    }
    // Pass 3: remaining nodes form new aggregates with their free neighbours.
    for i in 0..n {
        if strong[i].is_empty() || agg[i] != NONE {
            continue;
        }
        agg[i] = count;
        for &j in &strong[i] {
            if agg[j as usize] == NONE {
                agg[j as usize] = count;
            }
        }
        count += 1;
    }
    (agg, count as usize)
}

/// (aggregate DOFs, orthonormal columns Q, rows of R) for one aggregate.
type AggregateBasis = (Vec<usize>, Vec<Vec<f64>>, Vec<[f64; 6]>);

/// Tentative prolongator from per-aggregate modified Gram-Schmidt of the nullspace.
/// Returns (P_tent, coarse nullspace, coarse node map).
fn tentative(
    nodes: &NodeMap,
    agg: &[u32],
    n_agg: usize,
    ns: &[[f64; 6]],
    nrows: usize,
) -> (Csr, Vec<[f64; 6]>, NodeMap) {
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); n_agg];
    for (node, &a) in agg.iter().enumerate() {
        if a != u32::MAX {
            members[a as usize].push(node);
        }
    }
    // Per aggregate: orthonormal columns Q (dofs x k) and R (k x 6).
    let per_agg: Vec<AggregateBasis> = members
        .par_iter()
        .map(|m| {
            let dofs: Vec<usize> = m.iter().flat_map(|&n| nodes.range(n)).collect();
            let mut q: Vec<Vec<f64>> = Vec::with_capacity(6);
            let mut r_rows: Vec<[f64; 6]> = Vec::with_capacity(6);
            for col in 0..6 {
                let mut v: Vec<f64> = dofs.iter().map(|&d| ns[d][col]).collect();
                let norm0 = v.iter().map(|x| x * x).sum::<f64>().sqrt();
                let mut coeffs = [0.0; 6];
                for (k, qk) in q.iter().enumerate() {
                    let c: f64 = qk.iter().zip(&v).map(|(a, b)| a * b).sum();
                    coeffs[k] = c;
                    for (vi, qi) in v.iter_mut().zip(qk) {
                        *vi -= c * qi;
                    }
                }
                let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
                // Column `col` of R: coefficients on existing q's plus the new one.
                for (k, rr) in r_rows.iter_mut().enumerate() {
                    rr[col] = coeffs[k];
                }
                if norm > 1e-10 * norm0.max(1e-300) && norm > 0.0 {
                    v.iter_mut().for_each(|x| *x /= norm);
                    q.push(v);
                    let mut row = [0.0; 6];
                    row[col] = norm;
                    r_rows.push(row);
                }
            }
            (dofs, q, r_rows)
        })
        .collect();

    let mut start = vec![0usize];
    for (_, q, _) in &per_agg {
        start.push(start.last().unwrap() + q.len());
    }
    let ncoarse = *start.last().unwrap();
    let mut rows: Vec<(Vec<u32>, Vec<f64>)> = vec![(Vec::new(), Vec::new()); nrows];
    let mut coarse_ns = vec![[0.0; 6]; ncoarse];
    for (a, (dofs, q, r)) in per_agg.iter().enumerate() {
        for (k, qk) in q.iter().enumerate() {
            let c = (start[a] + k) as u32;
            for (i, &d) in dofs.iter().enumerate() {
                if qk[i] != 0.0 {
                    rows[d].0.push(c);
                    rows[d].1.push(qk[i]);
                }
            }
            coarse_ns[start[a] + k] = r[k];
        }
    }
    (Csr::from_rows(nrows, ncoarse, rows), coarse_ns, NodeMap { start })
}

/// (P, R, coarse A, coarse nullspace, coarse node map).
type NextLevel = (Csr, Csr, Csr, Vec<[f64; 6]>, NodeMap);

impl Amg {
    /// Build the hierarchy for `a` with nodal near-nullspace `ns` (one row per DOF)
    /// and `block` DOFs per node on the finest level.
    pub fn new(a: Csr, ns: Vec<[f64; 6]>, block: usize, opt: &AmgOptions) -> Amg {
        assert_eq!(a.nrows % block, 0);
        let mut nodes = NodeMap { start: (0..=a.nrows / block).map(|n| n * block).collect() };
        let mut ns = ns;
        let mut levels = Vec::new();
        let mut a = a;
        loop {
            let inv_diag: Vec<f64> = a.diagonal().iter().map(|&d| if d > 0.0 { 1.0 / d } else { 0.0 }).collect();
            let lambda_max = spectral_radius_dinv_a(&a, &inv_diag);
            let n = a.nrows;
            let done = n <= opt.coarse_size || levels.len() + 1 >= opt.max_levels;
            let mut next: Option<NextLevel> = None;
            if !done {
                let strong = strength(&a, &nodes, if levels.is_empty() { opt.theta } else { opt.theta * 0.5 });
                let (agg, n_agg) = aggregate(&strong);
                let (pt, cns, cnodes) = tentative(&nodes, &agg, n_agg, &ns, n);
                if pt.ncols > 0 && pt.ncols < n * 9 / 10 {
                    // P = (I − ω D⁻¹ A) P_tent, ω = 4/(3 ρ(D⁻¹A)).
                    let omega = 4.0 / (3.0 * lambda_max);
                    let mut ap = spgemm(&a, &pt);
                    for r in 0..ap.nrows {
                        let s = -omega * inv_diag[r];
                        let (st, en) = (ap.row_ptr[r], ap.row_ptr[r + 1]);
                        ap.vals[st..en].iter_mut().for_each(|v| *v *= s);
                    }
                    let p = add(1.0, &pt, 1.0, &ap);
                    let r = p.transpose();
                    let ac = spgemm(&r, &spgemm(&a, &p));
                    next = Some((p, r, ac, cns, cnodes));
                }
            }
            let mut level = Level {
                x: vec![0.0; n],
                b: vec![0.0; n],
                res: vec![0.0; n],
                d: vec![0.0; n],
                tmp: vec![0.0; n],
                a,
                inv_diag,
                lambda_max,
                p: None,
                r: None,
            };
            match next {
                Some((p, r, ac, cns, cnodes)) => {
                    level.p = Some(p);
                    level.r = Some(r);
                    levels.push(level);
                    a = ac;
                    ns = cns;
                    nodes = cnodes;
                }
                None => {
                    levels.push(level);
                    break;
                }
            }
        }
        let coarse = DenseCholesky::new(&levels.last().unwrap().a);
        let info = levels.iter().map(|l| LevelInfo { unknowns: l.a.nrows, nonzeros: l.a.nnz() }).collect();
        Amg { levels, coarse, degree: opt.smoother_degree, info }
    }

    fn chebyshev(l: &mut Level, degree: usize) {
        // Preconditioned Chebyshev on [λmax/30, λmax] for D⁻¹A (Saad, Alg. 12.1).
        let hi = l.lambda_max;
        let lo = hi / 30.0;
        let theta = 0.5 * (hi + lo);
        let delta = 0.5 * (hi - lo);
        let sigma = theta / delta;
        let mut rho = 1.0 / sigma;
        l.a.spmv(&l.x, &mut l.tmp);
        let (b, inv) = (&l.b, &l.inv_diag);
        l.res
            .par_iter_mut()
            .zip(&l.tmp)
            .zip(b)
            .with_min_len(crate::solver::PAR_MIN)
            .for_each(|((r, ax), bi)| *r = bi - ax);
        l.d.par_iter_mut()
            .zip(&l.res)
            .zip(inv)
            .with_min_len(crate::solver::PAR_MIN)
            .for_each(|((d, r), di)| *d = r * di / theta);
        for i in 0..degree {
            l.x.par_iter_mut().zip(&l.d).with_min_len(crate::solver::PAR_MIN).for_each(|(x, d)| *x += d);
            if i + 1 == degree {
                break;
            }
            l.a.spmv(&l.d, &mut l.tmp);
            l.res.par_iter_mut().zip(&l.tmp).with_min_len(crate::solver::PAR_MIN).for_each(|(r, ad)| *r -= ad);
            let rho_new = 1.0 / (2.0 * sigma - rho);
            let (c1, c2) = (rho_new * rho, 2.0 * rho_new / delta);
            l.d.par_iter_mut()
                .zip(&l.res)
                .zip(inv)
                .with_min_len(crate::solver::PAR_MIN)
                .for_each(|((d, r), di)| *d = c1 * *d + c2 * r * di);
            rho = rho_new;
        }
    }

    fn vcycle(&mut self, k: usize) {
        if k + 1 == self.levels.len() {
            let l = &mut self.levels[k];
            l.x.copy_from_slice(&l.b);
            self.coarse.solve(&mut l.x);
            return;
        }
        let degree = self.degree;
        {
            let l = &mut self.levels[k];
            l.x.fill(0.0);
            Self::chebyshev(l, degree);
            l.a.spmv(&l.x, &mut l.tmp);
            l.res
                .par_iter_mut()
                .zip(&l.tmp)
                .zip(&l.b)
                .with_min_len(crate::solver::PAR_MIN)
                .for_each(|((r, ax), b)| *r = b - ax);
        }
        let (fine, coarse) = self.levels.split_at_mut(k + 1);
        let (lf, lc) = (&mut fine[k], &mut coarse[0]);
        lf.r.as_ref().unwrap().spmv(&lf.res, &mut lc.b);
        self.vcycle(k + 1);
        let (fine, coarse) = self.levels.split_at_mut(k + 1);
        let (lf, lc) = (&mut fine[k], &coarse[0]);
        lf.p.as_ref().unwrap().spmv_add(&lc.x, &mut lf.x);
        Self::chebyshev(lf, degree);
    }
}

impl Preconditioner for Amg {
    fn apply(&mut self, r: &[f64], z: &mut [f64]) {
        self.levels[0].b.copy_from_slice(r);
        self.vcycle(0);
        z.copy_from_slice(&self.levels[0].x);
    }
    fn name(&self) -> &'static str {
        "SA-AMG"
    }
}

/// Dense Cholesky for the coarsest level (rows with no coupling are kept as identity).
struct DenseCholesky {
    n: usize,
    l: Vec<f64>,
}

impl DenseCholesky {
    fn new(a: &Csr) -> Self {
        let n = a.nrows;
        let mut m = vec![0.0; n * n];
        for r in 0..n {
            let (c, v) = a.row(r);
            for (&ci, &vi) in c.iter().zip(v) {
                m[r * n + ci as usize] += vi;
            }
        }
        for j in 0..n {
            let mut d = m[j * n + j] - (0..j).map(|k| m[j * n + k] * m[j * n + k]).sum::<f64>();
            if !(d > 0.0) {
                d = 1e-300_f64.max(m[j * n + j].abs() * 1e-12).max(1e-30);
            }
            let ljj = d.sqrt();
            m[j * n + j] = ljj;
            for i in j + 1..n {
                let s = m[i * n + j] - (0..j).map(|k| m[i * n + k] * m[j * n + k]).sum::<f64>();
                m[i * n + j] = s / ljj;
            }
        }
        Self { n, l: m }
    }

    fn solve(&self, x: &mut [f64]) {
        let n = self.n;
        for i in 0..n {
            let s: f64 = (0..i).map(|k| self.l[i * n + k] * x[k]).sum();
            x[i] = (x[i] - s) / self.l[i * n + i];
        }
        for i in (0..n).rev() {
            let s: f64 = (i + 1..n).map(|k| self.l[k * n + i] * x[k]).sum();
            x[i] = (x[i] - s) / self.l[i * n + i];
        }
    }
}

/// Read-only view of one AMG level, for device backends that apply the cycle themselves.
pub struct LevelView<'a> {
    pub a: &'a Csr,
    pub inv_diag: &'a [f64],
    pub lambda_max: f64,
    /// Prolongation from the next coarser level (None on the coarsest level).
    pub p: Option<&'a Csr>,
    pub r: Option<&'a Csr>,
}

impl Amg {
    pub fn levels(&self) -> Vec<LevelView<'_>> {
        self.levels
            .iter()
            .map(|l| LevelView {
                a: &l.a,
                inv_diag: &l.inv_diag,
                lambda_max: l.lambda_max,
                p: l.p.as_ref(),
                r: l.r.as_ref(),
            })
            .collect()
    }

    pub fn smoother_degree(&self) -> usize {
        self.degree
    }

    /// Dense inverse of the coarsest operator (row-major), for device-side coarse solves.
    pub fn coarse_inverse(&self) -> (usize, Vec<f64>) {
        let n = self.coarse.n;
        let mut inv = vec![0.0; n * n];
        let cols: Vec<Vec<f64>> = (0..n)
            .into_par_iter()
            .map(|j| {
                let mut e = vec![0.0; n];
                e[j] = 1.0;
                self.coarse.solve(&mut e);
                e
            })
            .collect();
        for (j, c) in cols.iter().enumerate() {
            for i in 0..n {
                inv[i * n + j] = c[i];
            }
        }
        (n, inv)
    }
}

/// Chebyshev coefficients used by [`Amg`] smoothing on a level: (1/θ, then (c1, c2) per later step).
pub fn chebyshev_coefficients(lambda_max: f64, degree: usize) -> (f64, Vec<(f64, f64)>) {
    let hi = lambda_max;
    let lo = hi / 30.0;
    let theta = 0.5 * (hi + lo);
    let delta = 0.5 * (hi - lo);
    let sigma = theta / delta;
    let mut rho = 1.0 / sigma;
    let mut steps = Vec::new();
    for _ in 1..degree {
        let rho_new = 1.0 / (2.0 * sigma - rho);
        steps.push((rho_new * rho, 2.0 * rho_new / delta));
        rho = rho_new;
    }
    (1.0 / theta, steps)
}

/// Build the AMG preconditioner for an assembled elasticity operator with eliminated
/// Dirichlet rows, using rigid-body modes at `coords`.
pub fn build_elasticity_amg(k: &Csr, coords: &[[f64; 3]], opt: &AmgOptions) -> Amg {
    let fixed = identity_rows(k);
    let ns = rigid_body_modes(coords, &fixed);
    Amg::new(k.clone(), ns, 3, opt)
}
