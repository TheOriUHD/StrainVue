//! Sparse matrix storage and deterministic parallel assembly.
//!
//! Elements are greedily coloured so that no two elements of one colour share
//! a node. Each colour is then assembled in parallel with plain writes: no
//! atomics, no locks, and the summation order is fixed, so results are
//! bit-identical regardless of thread count.

use crate::material::MaterialField;
use crate::tet10;
use rayon::prelude::*;
use sv_mesh::Mesh;

/// Compressed sparse row matrix.
#[derive(Clone, Debug)]
pub struct Csr {
    pub nrows: usize,
    pub ncols: usize,
    pub row_ptr: Vec<usize>,
    pub cols: Vec<u32>,
    pub vals: Vec<f64>,
}

impl Csr {
    pub fn nnz(&self) -> usize {
        self.vals.len()
    }

    /// y = A x, parallel over rows.
    pub fn spmv(&self, x: &[f64], y: &mut [f64]) {
        y.par_iter_mut().enumerate().with_min_len(1024).for_each(|(r, yr)| {
            let (s, e) = (self.row_ptr[r], self.row_ptr[r + 1]);
            let mut acc = 0.0;
            for k in s..e {
                acc += self.vals[k] * x[self.cols[k] as usize];
            }
            *yr = acc;
        });
    }

    pub fn diagonal(&self) -> Vec<f64> {
        (0..self.nrows)
            .into_par_iter()
            .map(|r| {
                (self.row_ptr[r]..self.row_ptr[r + 1])
                    .find(|&k| self.cols[k] as usize == r)
                    .map_or(0.0, |k| self.vals[k])
            })
            .collect()
    }
}

/// Raw shared pointer for disjoint parallel writes.
///
/// Safety contract: concurrent users must never touch the same index.
#[derive(Clone, Copy)]
pub(crate) struct SharedMut<T> {
    ptr: *mut T,
    len: usize,
}
unsafe impl<T: Send> Send for SharedMut<T> {}
unsafe impl<T: Send> Sync for SharedMut<T> {}

impl<T> SharedMut<T> {
    pub(crate) fn new(s: &mut [T]) -> Self {
        Self { ptr: s.as_mut_ptr(), len: s.len() }
    }

    /// # Safety
    /// No other thread may access index `i` concurrently.
    #[allow(clippy::mut_from_ref)]
    pub(crate) unsafe fn get(&self, i: usize) -> &mut T {
        assert!(i < self.len);
        unsafe { &mut *self.ptr.add(i) }
    }
}

/// Node-to-node adjacency (sorted, includes self).
pub struct NodeGraph {
    pub adj: Vec<Vec<u32>>,
}

impl NodeGraph {
    pub fn build(mesh: &Mesh) -> Self {
        let mut adj: Vec<Vec<u32>> = vec![Vec::new(); mesh.nodes.len()];
        for t in &mesh.tets {
            for &a in t {
                adj[a as usize].extend_from_slice(t);
            }
        }
        adj.par_iter_mut().for_each(|v| {
            v.sort_unstable();
            v.dedup();
        });
        Self { adj }
    }

    /// CSR pattern for 3 DOFs per node, values zeroed.
    pub fn csr_pattern(&self) -> Csr {
        let n = self.adj.len();
        let mut row_ptr = Vec::with_capacity(3 * n + 1);
        row_ptr.push(0);
        for a in &self.adj {
            for _ in 0..3 {
                row_ptr.push(row_ptr.last().unwrap() + 3 * a.len());
            }
        }
        let nnz = *row_ptr.last().unwrap();
        let mut cols = Vec::with_capacity(nnz);
        for a in &self.adj {
            for _ in 0..3 {
                for &m in a {
                    cols.extend_from_slice(&[3 * m, 3 * m + 1, 3 * m + 2]);
                }
            }
        }
        Csr { nrows: 3 * n, ncols: 3 * n, row_ptr, cols, vals: vec![0.0; nnz] }
    }
}

/// Element colouring: elements within one colour share no nodes.
pub struct Coloring {
    pub colors: Vec<Vec<u32>>,
}

impl Coloring {
    pub fn build(mesh: &Mesh) -> Self {
        // Colours used at each node, as a bit set of `words` 64-bit words per node. Most
        // meshes need fewer than 64 colours; a node shared by very many elements (the
        // centre of a fan of thin STL triangles) needs more, and the sets grow.
        let n = mesh.nodes.len();
        let mut words = 1usize;
        let mut used = vec![0u64; n];
        let mut colors: Vec<Vec<u32>> = Vec::new();
        for (e, t) in mesh.tets.iter().enumerate() {
            let c = (0..words)
                .find_map(|w| {
                    let taken = t.iter().fold(0u64, |m, &v| m | used[v as usize * words + w]);
                    (taken != u64::MAX).then(|| 64 * w + (!taken).trailing_zeros() as usize)
                })
                .unwrap_or(64 * words);
            if c >= 64 * words {
                let grown = words + 1;
                let mut next = vec![0u64; n * grown];
                for v in 0..n {
                    next[v * grown..v * grown + words].copy_from_slice(&used[v * words..(v + 1) * words]);
                }
                used = next;
                words = grown;
            }
            for &v in t {
                used[v as usize * words + c / 64] |= 1u64 << (c % 64);
            }
            if colors.len() <= c {
                colors.resize_with(c + 1, Vec::new);
            }
            colors[c].push(e as u32);
        }
        Self { colors }
    }

    /// Run `f` on every element: colours in sequence, elements within a colour in parallel.
    pub fn for_each<F: Fn(usize) + Sync + Send>(&self, f: F) {
        for col in &self.colors {
            col.par_iter().with_min_len(64).for_each(|&e| f(e as usize));
        }
    }
}

/// Assemble the global stiffness matrix.
pub fn assemble_stiffness(
    mesh: &Mesh,
    materials: &MaterialField,
    graph: &NodeGraph,
    coloring: &Coloring,
) -> Result<Csr, AssemblyError> {
    let mut k = graph.csr_pattern();
    let vals = SharedMut::new(&mut k.vals);
    let row_ptr = &k.row_ptr;
    let bad = std::sync::Mutex::new(None::<(usize, f64)>);
    coloring.for_each(|e| {
        let t = &mesh.tets[e];
        let ke = match tet10::stiffness(&mesh.element_coords(e), materials.d_of(e)) {
            Ok(ke) => ke,
            Err(b) => {
                bad.lock().unwrap().get_or_insert((e, b.det_j));
                return;
            }
        };
        for a in 0..10 {
            let ga = t[a] as usize;
            let adj = &graph.adj[ga];
            for b in 0..10 {
                let p = adj.binary_search(&t[b]).expect("node graph is missing an element edge");
                for i in 0..3 {
                    let base = row_ptr[3 * ga + i] + 3 * p;
                    for j in 0..3 {
                        // SAFETY: rows belong to node `ga`; elements of one colour share no nodes.
                        unsafe { *vals.get(base + j) += ke[3 * a + i][3 * b + j] };
                    }
                }
            }
        }
    });
    match bad.into_inner().unwrap() {
        Some((element, det_j)) => Err(AssemblyError::BadElement { element, det_j }),
        None => Ok(k),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AssemblyError {
    BadElement { element: usize, det_j: f64 },
}

impl std::fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadElement { element, det_j } => {
                write!(f, "element {element} is inverted or degenerate (det J = {det_j:e})")
            }
        }
    }
}

impl std::error::Error for AssemblyError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A node shared by 300 elements (the centre of a fan of thin STL triangles) needs
    /// more than 128 colours: the colouring grows, and no two elements of a colour share
    /// a node.
    #[test]
    fn colouring_has_no_colour_limit() {
        let fan = 300;
        let mut nodes = vec![[0.0; 3]; 2];
        let mut tets = Vec::new();
        for i in 0..fan {
            let base = nodes.len() as u32;
            nodes.extend(std::iter::repeat_n([0.0; 3], 8));
            tets.push([0, 1, base, base + 1, base + 2, base + 3, base + 4, base + 5, base + 6, base + 7]);
            let _ = i;
        }
        let mesh = Mesh { nodes, tets, groups: Vec::new() };
        let c = Coloring::build(&mesh);
        assert_eq!(c.colors.len(), fan);
        for col in &c.colors {
            let mut seen = std::collections::HashSet::new();
            for &e in col {
                for &n in &mesh.tets[e as usize] {
                    assert!(seen.insert(n), "two elements of one colour share node {n}");
                }
            }
        }
    }
}
