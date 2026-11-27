//! Sparse matrix kernels used by the AMG hierarchy: transpose, SpGEMM, merges.
//! All kernels are deterministic (row-wise, sorted columns).

use crate::assembly::Csr;
use rayon::prelude::*;

impl Csr {
    pub fn from_rows(nrows: usize, ncols: usize, rows: Vec<(Vec<u32>, Vec<f64>)>) -> Csr {
        assert_eq!(rows.len(), nrows);
        let mut row_ptr = Vec::with_capacity(nrows + 1);
        row_ptr.push(0);
        for (c, _) in &rows {
            row_ptr.push(row_ptr.last().unwrap() + c.len());
        }
        let nnz = *row_ptr.last().unwrap();
        let mut cols = Vec::with_capacity(nnz);
        let mut vals = Vec::with_capacity(nnz);
        for (c, v) in rows {
            cols.extend(c);
            vals.extend(v);
        }
        Csr { nrows, ncols, row_ptr, cols, vals }
    }

    pub fn row(&self, r: usize) -> (&[u32], &[f64]) {
        let (s, e) = (self.row_ptr[r], self.row_ptr[r + 1]);
        (&self.cols[s..e], &self.vals[s..e])
    }

    pub fn transpose(&self) -> Csr {
        let mut count = vec![0usize; self.ncols + 1];
        for &c in &self.cols {
            count[c as usize + 1] += 1;
        }
        for i in 0..self.ncols {
            count[i + 1] += count[i];
        }
        let row_ptr = count.clone();
        let mut next = count;
        let mut cols = vec![0u32; self.nnz()];
        let mut vals = vec![0.0; self.nnz()];
        for r in 0..self.nrows {
            let (c, v) = self.row(r);
            for (&ci, &vi) in c.iter().zip(v) {
                let k = next[ci as usize];
                cols[k] = r as u32;
                vals[k] = vi;
                next[ci as usize] += 1;
            }
        }
        Csr { nrows: self.ncols, ncols: self.nrows, row_ptr, cols, vals }
    }

    /// y += A x, parallel over rows.
    pub fn spmv_add(&self, x: &[f64], y: &mut [f64]) {
        y.par_iter_mut().enumerate().with_min_len(1024).for_each(|(r, yr)| {
            let (c, v) = self.row(r);
            *yr += c.iter().zip(v).map(|(&ci, vi)| vi * x[ci as usize]).sum::<f64>();
        });
    }
}

/// C = A · B (Gustavson, parallel over rows of A).
pub fn spgemm(a: &Csr, b: &Csr) -> Csr {
    assert_eq!(a.ncols, b.nrows);
    let rows: Vec<(Vec<u32>, Vec<f64>)> = (0..a.nrows)
        .into_par_iter()
        .with_min_len(64)
        .map_init(
            || (vec![usize::MAX; b.ncols], Vec::<u32>::new(), Vec::<f64>::new()),
            |(marker, cols, vals), r| {
                cols.clear();
                vals.clear();
                let (ac, av) = a.row(r);
                for (&k, &akv) in ac.iter().zip(av) {
                    if akv == 0.0 {
                        continue;
                    }
                    let (bc, bv) = b.row(k as usize);
                    for (&j, &bjv) in bc.iter().zip(bv) {
                        let m = &mut marker[j as usize];
                        if *m == usize::MAX {
                            *m = cols.len();
                            cols.push(j);
                            vals.push(akv * bjv);
                        } else {
                            vals[*m] += akv * bjv;
                        }
                    }
                }
                for &j in cols.iter() {
                    marker[j as usize] = usize::MAX;
                }
                let mut idx: Vec<usize> = (0..cols.len()).collect();
                idx.sort_unstable_by_key(|&i| cols[i]);
                (idx.iter().map(|&i| cols[i]).collect(), idx.iter().map(|&i| vals[i]).collect())
            },
        )
        .collect();
    Csr::from_rows(a.nrows, b.ncols, rows)
}

/// C = α·A + β·B for matrices of equal shape (sorted rows merged).
pub fn add(alpha: f64, a: &Csr, beta: f64, b: &Csr) -> Csr {
    assert!(a.nrows == b.nrows && a.ncols == b.ncols);
    let rows = (0..a.nrows)
        .into_par_iter()
        .with_min_len(256)
        .map(|r| {
            let (ac, av) = a.row(r);
            let (bc, bv) = b.row(r);
            let (mut i, mut j) = (0, 0);
            let mut c = Vec::with_capacity(ac.len().max(bc.len()));
            let mut v = Vec::with_capacity(c.capacity());
            while i < ac.len() || j < bc.len() {
                let ka = ac.get(i).copied().unwrap_or(u32::MAX);
                let kb = bc.get(j).copied().unwrap_or(u32::MAX);
                if ka == kb {
                    c.push(ka);
                    v.push(alpha * av[i] + beta * bv[j]);
                    i += 1;
                    j += 1;
                } else if ka < kb {
                    c.push(ka);
                    v.push(alpha * av[i]);
                    i += 1;
                } else {
                    c.push(kb);
                    v.push(beta * bv[j]);
                    j += 1;
                }
            }
            (c, v)
        })
        .collect();
    Csr::from_rows(a.nrows, a.ncols, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dense(m: &Csr) -> Vec<Vec<f64>> {
        let mut d = vec![vec![0.0; m.ncols]; m.nrows];
        for r in 0..m.nrows {
            let (c, v) = m.row(r);
            for (&ci, &vi) in c.iter().zip(v) {
                d[r][ci as usize] += vi;
            }
        }
        d
    }

    fn sample(nr: usize, nc: usize, seed: u64) -> Csr {
        let mut s = seed;
        let rows = (0..nr)
            .map(|_| {
                let mut c = Vec::new();
                let mut v = Vec::new();
                for j in 0..nc {
                    s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    if (s >> 33).is_multiple_of(3) {
                        c.push(j as u32);
                        v.push(((s >> 40) % 17) as f64 - 8.0);
                    }
                }
                (c, v)
            })
            .collect();
        Csr::from_rows(nr, nc, rows)
    }

    #[test]
    fn spgemm_transpose_add_match_dense() {
        let a = sample(7, 5, 1);
        let b = sample(5, 6, 2);
        let c = dense(&spgemm(&a, &b));
        let (da, db) = (dense(&a), dense(&b));
        for i in 0..7 {
            for j in 0..6 {
                let e: f64 = (0..5).map(|k| da[i][k] * db[k][j]).sum();
                assert!((c[i][j] - e).abs() < 1e-12);
            }
        }
        let t = dense(&a.transpose());
        for i in 0..7 {
            for j in 0..5 {
                assert_eq!(t[j][i], da[i][j]);
            }
        }
        let a2 = sample(7, 5, 3);
        let s = dense(&add(2.0, &a, -1.0, &a2));
        let d2 = dense(&a2);
        for i in 0..7 {
            for j in 0..5 {
                assert!((s[i][j] - (2.0 * da[i][j] - d2[i][j])).abs() < 1e-12);
            }
        }
    }
}
