//! Boundary conditions: prescribed displacements and surface loads.

use crate::assembly::{Csr, SharedMut};
use rayon::prelude::*;
use sv_mesh::{BoundaryFace, Mesh, Point};

/// Prescribed displacement per DOF (`None` = free).
#[derive(Clone, Debug)]
pub struct Dirichlet {
    pub value: Vec<Option<f64>>,
}

impl Dirichlet {
    pub fn new(ndof: usize) -> Self {
        Self { value: vec![None; ndof] }
    }

    /// Prescribe all three components of node `n`.
    pub fn fix_node(&mut self, n: usize, u: [f64; 3]) {
        for (i, v) in u.into_iter().enumerate() {
            self.value[3 * n + i] = Some(v);
        }
    }

    pub fn count(&self) -> usize {
        self.value.iter().filter(|v| v.is_some()).count()
    }
}

/// Eliminate prescribed DOFs symmetrically: fixed rows/columns become identity,
/// their contribution moves to the right-hand side.
pub fn apply_dirichlet(k: &mut Csr, rhs: &mut [f64], bc: &Dirichlet) {
    assert_eq!(rhs.len(), k.nrows);
    let vals = SharedMut::new(&mut k.vals);
    let rh = SharedMut::new(rhs);
    let (row_ptr, cols) = (&k.row_ptr, &k.cols);
    (0..k.nrows).into_par_iter().with_min_len(256).for_each(|r| {
        let range = row_ptr[r]..row_ptr[r + 1];
        // SAFETY: each task touches only row `r` of `vals` and entry `r` of `rhs`.
        unsafe {
            if let Some(v) = bc.value[r] {
                for idx in range {
                    *vals.get(idx) = if cols[idx] as usize == r { 1.0 } else { 0.0 };
                }
                *rh.get(r) = v;
            } else {
                let mut shift = 0.0;
                for idx in range {
                    if let Some(v) = bc.value[cols[idx] as usize] {
                        let a = vals.get(idx);
                        shift += *a * v;
                        *a = 0.0;
                    }
                }
                *rh.get(r) -= shift;
            }
        }
    });
}

/// TRI6 shape functions at area coordinates (s, t).
pub fn tri6_shape(s: f64, t: f64) -> [f64; 6] {
    let l = [1.0 - s - t, s, t];
    [
        l[0] * (2.0 * l[0] - 1.0),
        l[1] * (2.0 * l[1] - 1.0),
        l[2] * (2.0 * l[2] - 1.0),
        4.0 * l[0] * l[1],
        4.0 * l[1] * l[2],
        4.0 * l[2] * l[0],
    ]
}

fn tri6_dshape(s: f64, t: f64) -> [[f64; 2]; 6] {
    let l = [1.0 - s - t, s, t];
    let dl = [[-1.0, -1.0], [1.0, 0.0], [0.0, 1.0]];
    let mut d = [[0.0; 2]; 6];
    for i in 0..3 {
        for c in 0..2 {
            d[i][c] = (4.0 * l[i] - 1.0) * dl[i][c];
        }
    }
    for (k, (a, b)) in [(0, 1), (1, 2), (2, 0)].into_iter().enumerate() {
        for c in 0..2 {
            d[3 + k][c] = 4.0 * (l[b] * dl[a][c] + l[a] * dl[b][c]);
        }
    }
    d
}

/// 3-point triangle rule, exact for degree 2 (weights sum to 1/2).
const TRI3: [(f64, f64, f64); 3] =
    [(1.0 / 6.0, 1.0 / 6.0, 1.0 / 6.0), (2.0 / 3.0, 1.0 / 6.0, 1.0 / 6.0), (1.0 / 6.0, 2.0 / 3.0, 1.0 / 6.0)];

/// Outward area vector dA·n at (s, t) on a TRI6 face.
fn area_vector(x: &[Point; 6], s: f64, t: f64) -> Point {
    let d = tri6_dshape(s, t);
    let mut xs = [0.0; 3];
    let mut xt = [0.0; 3];
    for i in 0..6 {
        for a in 0..3 {
            xs[a] += d[i][0] * x[i][a];
            xt[a] += d[i][1] * x[i][a];
        }
    }
    [xs[1] * xt[2] - xs[2] * xt[1], xs[2] * xt[0] - xs[0] * xt[2], xs[0] * xt[1] - xs[1] * xt[0]]
}

fn face_coords(mesh: &Mesh, f: &BoundaryFace) -> [Point; 6] {
    f.nodes.map(|n| mesh.nodes[n as usize])
}

/// Area of a (possibly curved) TRI6 face.
pub fn face_area(mesh: &Mesh, f: &BoundaryFace) -> f64 {
    let x = face_coords(mesh, f);
    TRI3.iter()
        .map(|&(s, t, w)| {
            let a = area_vector(&x, s, t);
            w * (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
        })
        .sum()
}

/// Add consistent nodal forces for a uniform traction `t` (force/area) over `faces`.
pub fn add_traction(mesh: &Mesh, faces: &[BoundaryFace], traction: Point, rhs: &mut [f64]) {
    for f in faces {
        let x = face_coords(mesh, f);
        for &(s, t, w) in &TRI3 {
            let a = area_vector(&x, s, t);
            let da = w * (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let n = tri6_shape(s, t);
            for i in 0..6 {
                for c in 0..3 {
                    rhs[3 * f.nodes[i] as usize + c] += n[i] * traction[c] * da;
                }
            }
        }
    }
}

/// Add a total force `force` spread uniformly (per area) over `faces`.
pub fn add_total_force(mesh: &Mesh, faces: &[BoundaryFace], force: Point, rhs: &mut [f64]) {
    let area: f64 = faces.iter().map(|f| face_area(mesh, f)).sum();
    assert!(area > 0.0, "load faces have zero area");
    add_traction(mesh, faces, force.map(|c| c / area), rhs);
}

/// Add a pressure `p` (positive pushes into the surface) over `faces`.
pub fn add_pressure(mesh: &Mesh, faces: &[BoundaryFace], p: f64, rhs: &mut [f64]) {
    for f in faces {
        let x = face_coords(mesh, f);
        for &(s, t, w) in &TRI3 {
            let a = area_vector(&x, s, t);
            let n = tri6_shape(s, t);
            for i in 0..6 {
                for c in 0..3 {
                    rhs[3 * f.nodes[i] as usize + c] -= p * n[i] * a[c] * w;
                }
            }
        }
    }
}

/// Add a body force density `b` (force per volume, e.g. ρ·g) over all elements.
pub fn add_body_force(mesh: &Mesh, b: Point, rhs: &mut [f64]) {
    for e in 0..mesh.tets.len() {
        let x = mesh.element_coords(e);
        for (p, w) in crate::tet10::GAUSS4 {
            let det = crate::tet10::gradients(&x, p).1;
            let n = crate::tet10::shape(p);
            for (a, &node) in mesh.tets[e].iter().enumerate() {
                for c in 0..3 {
                    rhs[3 * node as usize + c] += n[a] * b[c] * w * det;
                }
            }
        }
    }
}

/// Add a position- and normal-dependent traction over `faces`. `traction(point, unit
/// outward normal)` returns the traction vector (force per area) at a quadrature point.
pub fn add_traction_fn(mesh: &Mesh, faces: &[BoundaryFace], traction: impl Fn(Point, Point) -> Point, rhs: &mut [f64]) {
    for f in faces {
        let x = face_coords(mesh, f);
        for &(s, t, w) in &TRI3 {
            let a = area_vector(&x, s, t);
            let len = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            if len == 0.0 {
                continue;
            }
            let n = a.map(|v| v / len);
            let nn = tri6_shape(s, t);
            let p = [0, 1, 2].map(|c| (0..6).map(|i| nn[i] * x[i][c]).sum::<f64>());
            let tr = traction(p, n);
            for i in 0..6 {
                for c in 0..3 {
                    rhs[3 * f.nodes[i] as usize + c] += nn[i] * tr[c] * len * w;
                }
            }
        }
    }
}
