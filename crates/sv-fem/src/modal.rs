//! Natural frequencies and mode shapes: K φ = ω² M φ.
//!
//! - Consistent TET10 mass matrix (exact for straight-sided elements).
//! - Block LOBPCG (Knyazev 2001) with the SA-AMG V-cycle as preconditioner,
//!   B-orthonormalised blocks and dense Rayleigh–Ritz.
//!
//! Units follow the model: mm, N, tonne/mm³ give ω in rad/s.

use crate::amg::{Amg, AmgOptions, build_elasticity_amg};
use crate::assembly::{Coloring, Csr, NodeGraph, SharedMut, assemble_stiffness};
use crate::bc::{Dirichlet, apply_dirichlet};
use crate::material::MaterialField;
use crate::solver::Preconditioner;
use crate::{AssemblyError, tet10};
use rayon::prelude::*;
use serde::Serialize;
use sv_mesh::Mesh;

/// Consistent TET10 mass matrix coefficients (× ρV/420) for straight-sided elements.
fn tet10_mass_pattern() -> [[f64; 10]; 10] {
    use sv_mesh::TET10_EDGES as E;
    let mut m = [[0.0; 10]; 10];
    for i in 0..4 {
        for j in 0..4 {
            m[i][j] = if i == j { 6.0 } else { 1.0 };
        }
        for (k, &(a, b)) in E.iter().enumerate() {
            let v = if a == i || b == i { -4.0 } else { -6.0 };
            m[i][4 + k] = v;
            m[4 + k][i] = v;
        }
    }
    for (p, &(a, b)) in E.iter().enumerate() {
        for (q, &(c, d)) in E.iter().enumerate() {
            m[4 + p][4 + q] = if p == q {
                32.0
            } else if a == c || a == d || b == c || b == d {
                16.0
            } else {
                8.0
            };
        }
    }
    m
}

/// Assemble the consistent mass matrix on the stiffness sparsity pattern.
pub fn assemble_mass(mesh: &Mesh, density: &[f64], graph: &NodeGraph, coloring: &Coloring) -> Csr {
    let pattern = tet10_mass_pattern();
    let mut m = graph.csr_pattern();
    let vals = SharedMut::new(&mut m.vals);
    let row_ptr = &m.row_ptr;
    coloring.for_each(|e| {
        let x = mesh.element_coords(e);
        let vol: f64 = tet10::GAUSS4.iter().map(|&(p, w)| w * tet10::gradients(&x, p).1).sum();
        let s = density[e] * vol / 420.0;
        let t = &mesh.tets[e];
        for a in 0..10 {
            let ga = t[a] as usize;
            let adj = &graph.adj[ga];
            for b in 0..10 {
                let p = adj.binary_search(&t[b]).expect("mass pattern");
                let v = s * pattern[a][b];
                for i in 0..3 {
                    // SAFETY: rows of node `ga`; elements of one colour share no nodes.
                    unsafe { *vals.get(row_ptr[3 * ga + i] + 3 * p + i) += v };
                }
            }
        }
    });
    m
}

/// Zero the rows and columns of constrained DOFs (their modes move to infinity).
fn constrain_mass(m: &mut Csr, fixed: &[bool]) {
    let vals = SharedMut::new(&mut m.vals);
    let (row_ptr, cols) = (&m.row_ptr, &m.cols);
    (0..m.nrows).into_par_iter().for_each(|r| {
        for k in row_ptr[r]..row_ptr[r + 1] {
            if fixed[r] || fixed[cols[k] as usize] {
                // SAFETY: each task writes only row r.
                unsafe { *vals.get(k) = 0.0 };
            }
        }
    });
}

#[derive(Clone, Debug, Serialize)]
pub struct ModalStats {
    pub iterations: usize,
    pub converged: usize,
    /// Relative residual ‖Kφ − λMφ‖ / ‖Kφ‖ per mode.
    pub residuals: Vec<f64>,
    pub assembly_s: f64,
    pub preconditioner_s: f64,
    pub solve_s: f64,
}

pub struct ModalSolution {
    /// Natural frequencies (Hz), ascending.
    pub frequencies: Vec<f64>,
    /// Mode shapes (3 per node), scaled so the largest nodal displacement is 1.
    pub modes: Vec<Vec<f64>>,
    /// Generalised (modal) mass φᵀMφ of each unscaled mass-normalised mode times scale², for reference.
    pub stats: ModalStats,
    pub ndof: usize,
}

// ---------- small dense linear algebra ----------

/// Symmetric eigen-decomposition by cyclic Jacobi rotations: returns (values, vectors as columns), ascending.
fn jacobi_eigen(a: &[Vec<f64>]) -> (Vec<f64>, Vec<Vec<f64>>) {
    let n = a.len();
    let mut a: Vec<Vec<f64>> = a.to_vec();
    let mut v = vec![vec![0.0; n]; n];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _sweep in 0..100 {
        let off: f64 = (0..n)
            .flat_map(|i| (0..n).filter(move |&j| j != i).map(move |j| (i, j)))
            .map(|(i, j)| a[i][j] * a[i][j])
            .sum();
        let scale: f64 = (0..n).map(|i| a[i][i] * a[i][i]).sum::<f64>().max(1e-300);
        if off < 1e-30 * scale {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                if a[p][q].abs() < 1e-300 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let t = if theta == 0.0 { 1.0 } else { t };
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for k in 0..n {
                    let (akp, akq) = (a[k][p], a[k][q]);
                    a[k][p] = c * akp - s * akq;
                    a[k][q] = s * akp + c * akq;
                }
                for k in 0..n {
                    let (apk, aqk) = (a[p][k], a[q][k]);
                    a[p][k] = c * apk - s * aqk;
                    a[q][k] = s * apk + c * aqk;
                }
                for row in v.iter_mut() {
                    let (vp, vq) = (row[p], row[q]);
                    row[p] = c * vp - s * vq;
                    row[q] = s * vp + c * vq;
                }
            }
        }
    }
    let mut idx: Vec<usize> = (0..n).collect();
    idx.sort_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
    let vals = idx.iter().map(|&i| a[i][i]).collect();
    let vecs = idx.iter().map(|&i| (0..n).map(|k| v[k][i]).collect()).collect();
    (vals, vecs)
}

type Block = Vec<Vec<f64>>;

fn apply(m: &Csr, x: &Block) -> Block {
    // Block SpMV: each matrix row is read once for all columns.
    let nc = x.len();
    let mut out = vec![vec![0.0; m.nrows]; nc];
    let ptrs: Vec<SharedMut<f64>> = out.iter_mut().map(|v| SharedMut::new(v)).collect();
    (0..m.nrows).into_par_iter().with_min_len(128).for_each(|r| {
        let (cols, vals) = m.row(r);
        let mut acc = [0.0f64; 32];
        for chunk in 0..nc.div_ceil(32) {
            let lo = chunk * 32;
            let hi = (lo + 32).min(nc);
            acc[..hi - lo].fill(0.0);
            for (&c, &v) in cols.iter().zip(vals) {
                for j in lo..hi {
                    acc[j - lo] += v * x[j][c as usize];
                }
            }
            for j in lo..hi {
                // SAFETY: each task writes only row r of every output column.
                unsafe { *ptrs[j].get(r) = acc[j - lo] };
            }
        }
    });
    out
}

fn seq_dot(a: &[f64], b: &[f64]) -> f64 {
    // Fixed 4-way split keeps the sum order deterministic.
    let mut s = [0.0; 4];
    for (ca, cb) in a.chunks(4).zip(b.chunks(4)) {
        for k in 0..ca.len() {
            s[k] += ca[k] * cb[k];
        }
    }
    (s[0] + s[1]) + (s[2] + s[3])
}

fn gram(a: &Block, b: &Block) -> Vec<Vec<f64>> {
    a.par_iter().map(|x| b.iter().map(|y| seq_dot(x, y)).collect()).collect()
}

/// Columns combination: out_j = Σ_i blocks_i · c[i][j].
fn combine(blocks: &[&Block], c: &[Vec<f64>], cols: usize) -> Block {
    let n = blocks.iter().find_map(|b| b.first().map(Vec::len)).unwrap_or(0);
    let inputs: Vec<&Vec<f64>> = blocks.iter().flat_map(|b| b.iter()).collect();
    (0..cols)
        .into_par_iter()
        .map(|j| {
            let mut out = vec![0.0; n];
            for (row, v) in inputs.iter().enumerate() {
                let w = c[row][j];
                if w != 0.0 {
                    for (o, x) in out.iter_mut().zip(v.iter()) {
                        *o += w * x;
                    }
                }
            }
            out
        })
        .collect()
}

/// B-orthonormalise a block (and drop near-dependent vectors) via eigen-decomposition of its Gram matrix.
fn b_orthonormalize(x: Block, mx: Block, others: &[(&Block, &Block)]) -> (Block, Block) {
    // Remove components along the (already B-orthonormal) `others`.
    let mut x = x;
    let mut mx = mx;
    for (o, mo) in others {
        let c = gram(&x, mo); // xᵢ·M oⱼ
        for (i, xi) in x.iter_mut().enumerate() {
            for (j, oj) in o.iter().enumerate() {
                let w = c[i][j];
                xi.par_iter_mut().zip(oj).for_each(|(a, b)| *a -= w * b);
            }
        }
        for (i, mxi) in mx.iter_mut().enumerate() {
            for (j, moj) in mo.iter().enumerate() {
                let w = c[i][j];
                mxi.par_iter_mut().zip(moj).for_each(|(a, b)| *a -= w * b);
            }
        }
    }
    let g = gram(&x, &mx);
    let (vals, vecs) = jacobi_eigen(&g);
    let top = vals.iter().cloned().fold(0.0, f64::max);
    let keep: Vec<usize> = (0..vals.len()).filter(|&i| vals[i] > 1e-12 * top && vals[i] > 0.0).collect();
    let c: Vec<Vec<f64>> = (0..x.len()).map(|r| keep.iter().map(|&k| vecs[k][r] / vals[k].sqrt()).collect()).collect();
    (combine(&[&x], &c, keep.len()), combine(&[&mx], &c, keep.len()))
}

/// Lowest `count` eigenpairs of K φ = λ M φ with LOBPCG.
pub fn lobpcg(
    k: &Csr,
    m: &Csr,
    precond: &mut dyn Preconditioner,
    count: usize,
    tol: f64,
    max_iter: usize,
) -> (Vec<f64>, Block, usize, Vec<f64>) {
    let n = k.nrows;
    let bs = (count + 4).min(n);
    // Deterministic pseudo-random start.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let x: Block = (0..bs)
        .map(|_| {
            (0..n)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5
                })
                .collect()
        })
        .collect();
    let mx = apply(m, &x);
    let (mut x, mut mx) = b_orthonormalize(x, mx, &[]);
    let mut kx = apply(k, &x);
    let mut p: Option<(Block, Block, Block)> = None; // (P, MP, KP)
    let mut lambda = vec![0.0; x.len()];
    let mut res = vec![f64::INFINITY; x.len()];
    let mut it = 0;
    // Initial Rayleigh-Ritz on X.
    {
        let (vals, vecs) = jacobi_eigen(&gram(&x, &kx));
        let c: Vec<Vec<f64>> = (0..x.len()).map(|r| vecs.iter().map(|v| v[r]).collect()).collect();
        x = combine(&[&x], &c, x.len());
        mx = combine(&[&mx], &c, mx.len());
        kx = combine(&[&kx], &c, kx.len());
        lambda = vals;
    }
    while it < max_iter {
        if crate::monitor::cancelled() {
            break;
        }
        it += 1;
        // Residuals.
        let r: Block =
            (0..x.len()).map(|j| kx[j].par_iter().zip(&mx[j]).map(|(a, b)| a - lambda[j] * b).collect()).collect();
        res = (0..x.len())
            .into_par_iter()
            .map(|j| seq_dot(&r[j], &r[j]).sqrt() / seq_dot(&kx[j], &kx[j]).sqrt().max(1e-300))
            .collect();
        if res[..count.min(res.len())].iter().all(|&v| v < tol) {
            break;
        }
        // Precondition only unconverged residuals (soft locking).
        let active: Vec<usize> = (0..x.len()).filter(|&j| res[j] >= tol).collect();
        let w: Block = active
            .iter()
            .map(|&j| {
                let mut z = vec![0.0; n];
                precond.apply(&r[j], &mut z);
                z
            })
            .collect();
        let mw = apply(m, &w);
        let (w, mw) = b_orthonormalize(w, mw, &[(&x, &mx)]);
        let kw = apply(k, &w);
        let (pp, mp, kp) = match p.take() {
            Some((pb, mpb, _)) => {
                let (pb, mpb) = b_orthonormalize(pb, mpb, &[(&x, &mx), (&w, &mw)]);
                let kpb = apply(k, &pb);
                (pb, mpb, kpb)
            }
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        // Rayleigh-Ritz on S = [X W P] (B-orthonormal by construction).
        let s: Vec<&Block> = vec![&x, &w, &pp];
        let ks: Vec<&Block> = vec![&kx, &kw, &kp];
        let dim = x.len() + w.len() + pp.len();
        let flat: Vec<&Vec<f64>> = s.iter().flat_map(|b| b.iter()).collect();
        let kflat: Vec<&Vec<f64>> = ks.iter().flat_map(|b| b.iter()).collect();
        let ga: Vec<Vec<f64>> =
            (0..dim).into_par_iter().map(|i| (0..dim).map(|j| seq_dot(flat[i], kflat[j])).collect()).collect();
        let ga: Vec<Vec<f64>> = (0..dim).map(|i| (0..dim).map(|j| 0.5 * (ga[i][j] + ga[j][i])).collect()).collect();
        let (vals, vecs) = jacobi_eigen(&ga);
        let keep = x.len();
        let c: Vec<Vec<f64>> = (0..dim).map(|r| (0..keep).map(|j| vecs[j][r]).collect()).collect();
        // New P = W and P parts of the combination.
        let cp: Vec<Vec<f64>> = (x.len()..dim).map(|r| c[r].clone()).collect();
        let new_p = combine(&[&w, &pp], &cp, keep);
        let new_mp = combine(&[&mw, &mp], &cp, keep);
        let new_kp = combine(&[&kw, &kp], &cp, keep);
        x = combine(&[&x, &w, &pp], &c, keep);
        mx = combine(&[&mx, &mw, &mp], &c, keep);
        kx = combine(&[&kx, &kw, &kp], &c, keep);
        lambda = vals[..keep].to_vec();
        p = Some((new_p, new_mp, new_kp));
    }
    (lambda, x, it, res)
}

/// Assemble and solve the generalised eigenproblem for the lowest `count` modes.
pub fn solve_modal(
    mesh: &Mesh,
    materials: &MaterialField,
    density: &[f64],
    bc: &Dirichlet,
    count: usize,
    amg: &AmgOptions,
) -> Result<ModalSolution, AssemblyError> {
    assert_eq!(density.len(), mesh.tets.len());
    let t0 = std::time::Instant::now();
    let graph = NodeGraph::build(mesh);
    let coloring = Coloring::build(mesh);
    let mut k = assemble_stiffness(mesh, materials, &graph, &coloring)?;
    let mut mm = assemble_mass(mesh, density, &graph, &coloring);
    // Homogeneous constraints: zero prescribed values (modes are about free vibration).
    let mut homogeneous = bc.clone();
    for v in homogeneous.value.iter_mut().flatten() {
        *v = 0.0;
    }
    let mut dummy = vec![0.0; k.nrows];
    apply_dirichlet(&mut k, &mut dummy, &homogeneous);
    let fixed: Vec<bool> = homogeneous.value.iter().map(Option::is_some).collect();
    constrain_mass(&mut mm, &fixed);
    let assembly_s = t0.elapsed().as_secs_f64();

    let t1 = std::time::Instant::now();
    let mut pre: Amg = build_elasticity_amg(&k, &mesh.nodes, amg);
    let preconditioner_s = t1.elapsed().as_secs_f64();

    let t2 = std::time::Instant::now();
    let (lambda, x, iterations, residuals) = lobpcg(&k, &mm, &mut pre, count, 1e-6, 400);
    let solve_s = t2.elapsed().as_secs_f64();

    let count = count.min(lambda.len());
    let frequencies = lambda[..count].iter().map(|&l| l.max(0.0).sqrt() / (2.0 * std::f64::consts::PI)).collect();
    let modes = x[..count]
        .iter()
        .map(|v| {
            let umax =
                v.chunks(3).map(|u| (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt()).fold(0.0, f64::max).max(1e-300);
            // Sign convention: largest component positive.
            let big = v.iter().copied().fold(0.0f64, |a, b| if b.abs() > a.abs() { b } else { a });
            let s = big.signum() / umax;
            v.iter().map(|a| a * s).collect()
        })
        .collect();
    let converged = residuals[..count].iter().filter(|&&r| r < 1e-6).count();
    Ok(ModalSolution {
        frequencies,
        modes,
        stats: ModalStats {
            iterations,
            converged,
            residuals: residuals[..count].to_vec(),
            assembly_s,
            preconditioner_s,
            solve_s,
        },
        ndof: k.nrows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::{Elastic, Isotropic};

    #[test]
    fn mass_pattern_sums_to_420() {
        let m = tet10_mass_pattern();
        assert_eq!(m.iter().flatten().sum::<f64>(), 420.0);
    }

    #[test]
    fn total_mass_and_jacobi() {
        let mesh = sv_mesh::to_tet10(&sv_mesh::box_tet4([2.0, 1.0, 1.0], [3, 2, 2]));
        let g = NodeGraph::build(&mesh);
        let c = Coloring::build(&mesh);
        let m = assemble_mass(&mesh, &vec![3.0; mesh.tets.len()], &g, &c);
        // Translational rigid motion: 1ᵀ M 1 per direction = total mass.
        let ones: Vec<f64> = (0..m.nrows).map(|i| if i % 3 == 0 { 1.0 } else { 0.0 }).collect();
        let mut y = vec![0.0; m.nrows];
        m.spmv(&ones, &mut y);
        assert!((crate::solver::dot(&ones, &y) - 6.0).abs() < 1e-12);
        let (vals, _) = jacobi_eigen(&[vec![2.0, 1.0], vec![1.0, 2.0]]);
        assert!((vals[0] - 1.0).abs() < 1e-12 && (vals[1] - 3.0).abs() < 1e-12);
    }

    #[test]
    fn cantilever_first_frequency() {
        // Steel 100 x 10 x 10 mm, clamped at x = 0. Euler-Bernoulli f1 = 1.875²/(2π) √(EI/ρAL⁴) ≈ 835 Hz;
        // shear and rotary inertia lower it by ~1% at L/h = 10.
        let mesh = sv_mesh::to_tet10(&sv_mesh::box_tet4([100.0, 10.0, 10.0], [30, 3, 3]));
        let mat = MaterialField::uniform(Elastic::Isotropic(Isotropic::new(210_000.0, 0.3)), mesh.tets.len());
        let mut bc = Dirichlet::new(3 * mesh.nodes.len());
        for (n, p) in mesh.nodes.iter().enumerate() {
            if p[0] == 0.0 {
                bc.fix_node(n, [0.0; 3]);
            }
        }
        let sol = solve_modal(&mesh, &mat, &vec![7.85e-9; mesh.tets.len()], &bc, 4, &Default::default()).unwrap();
        let (e, i, rho, a, l): (f64, f64, f64, f64, f64) = (210_000.0, 10.0 * 1000.0 / 12.0, 7.85e-9, 100.0, 100.0);
        let f1 = 1.875f64.powi(2) / (2.0 * std::f64::consts::PI) * (e * i / (rho * a * l.powi(4))).sqrt();
        let f = &sol.frequencies;
        assert_eq!(sol.stats.converged, 4, "residuals {:?}", sol.stats.residuals);
        assert!((f[0] - f1).abs() < 0.03 * f1, "f1 {} vs {}", f[0], f1);
        assert!((f[0] - f[1]).abs() < 0.01 * f[0], "square section: two equal bending modes {f:?}");
    }
}
