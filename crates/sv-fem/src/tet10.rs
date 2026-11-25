//! Quadratic tetrahedron (TET10) element.
//!
//! Natural coordinates p = (ξ, η, ζ), barycentric L = (1-ξ-η-ζ, ξ, η, ζ).
//! Corner shape functions Lᵢ(2Lᵢ-1), mid-edge 4·Lₐ·L_b.

use crate::material::DMatrix;
use sv_mesh::{Point, TET10_EDGES};

/// Derivatives of the barycentric coordinates with respect to (ξ, η, ζ).
const DL: [[f64; 3]; 4] = [[-1.0, -1.0, -1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// 4-point Gauss rule, exact for degree 2 (weights sum to the reference volume 1/6).
pub const GAUSS4: [([f64; 3], f64); 4] = {
    const A: f64 = 0.585_410_196_624_968_5;
    const B: f64 = 0.138_196_601_125_010_5;
    const W: f64 = 1.0 / 24.0;
    [([B, B, B], W), ([A, B, B], W), ([B, A, B], W), ([B, B, A], W)]
};

/// Natural coordinates of the ten element nodes.
pub const NODE_NATURAL: [[f64; 3]; 10] = [
    [0.0, 0.0, 0.0],
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
    [0.5, 0.0, 0.0],
    [0.5, 0.5, 0.0],
    [0.0, 0.5, 0.0],
    [0.0, 0.0, 0.5],
    [0.5, 0.0, 0.5],
    [0.0, 0.5, 0.5],
];

fn bary(p: [f64; 3]) -> [f64; 4] {
    [1.0 - p[0] - p[1] - p[2], p[0], p[1], p[2]]
}

pub fn shape(p: [f64; 3]) -> [f64; 10] {
    let l = bary(p);
    let mut n = [0.0; 10];
    for i in 0..4 {
        n[i] = l[i] * (2.0 * l[i] - 1.0);
    }
    for (k, &(a, b)) in TET10_EDGES.iter().enumerate() {
        n[4 + k] = 4.0 * l[a] * l[b];
    }
    n
}

/// Shape function derivatives with respect to (ξ, η, ζ).
pub fn dshape(p: [f64; 3]) -> [[f64; 3]; 10] {
    let l = bary(p);
    let mut dn = [[0.0; 3]; 10];
    for i in 0..4 {
        for c in 0..3 {
            dn[i][c] = (4.0 * l[i] - 1.0) * DL[i][c];
        }
    }
    for (k, &(a, b)) in TET10_EDGES.iter().enumerate() {
        for c in 0..3 {
            dn[4 + k][c] = 4.0 * (l[b] * DL[a][c] + l[a] * DL[b][c]);
        }
    }
    dn
}

/// Inverse and determinant of a 3x3 matrix.
fn inv3(m: &[[f64; 3]; 3]) -> ([[f64; 3]; 3], f64) {
    let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    let c01 = m[1][2] * m[2][0] - m[1][0] * m[2][2];
    let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    let inv_det = 1.0 / det;
    let inv = [
        [
            c00 * inv_det,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det,
        ],
        [
            c01 * inv_det,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv_det,
        ],
        [
            c02 * inv_det,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv_det,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv_det,
        ],
    ];
    (inv, det)
}

/// Physical shape-function gradients and the Jacobian determinant at `p`.
pub fn gradients(x: &[Point; 10], p: [f64; 3]) -> ([[f64; 3]; 10], f64) {
    let dn = dshape(p);
    // J[a][b] = ∂x_b / ∂ξ_a
    let mut j = [[0.0; 3]; 3];
    for i in 0..10 {
        for a in 0..3 {
            for b in 0..3 {
                j[a][b] += dn[i][a] * x[i][b];
            }
        }
    }
    let (jinv, det) = inv3(&j);
    let mut g = [[0.0; 3]; 10];
    for i in 0..10 {
        for b in 0..3 {
            g[i][b] = jinv[b][0] * dn[i][0] + jinv[b][1] * dn[i][1] + jinv[b][2] * dn[i][2];
        }
    }
    (g, det)
}

/// Strain-displacement matrix (6 x 30), Voigt order xx, yy, zz, xy, yz, zx.
pub fn b_matrix(g: &[[f64; 3]; 10]) -> [[f64; 30]; 6] {
    let mut b = [[0.0; 30]; 6];
    for (i, &[gx, gy, gz]) in g.iter().enumerate() {
        let c = 3 * i;
        b[0][c] = gx;
        b[1][c + 1] = gy;
        b[2][c + 2] = gz;
        b[3][c] = gy;
        b[3][c + 1] = gx;
        b[4][c + 1] = gz;
        b[4][c + 2] = gy;
        b[5][c] = gz;
        b[5][c + 2] = gx;
    }
    b
}

/// Error raised when an element is inverted or degenerate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BadElement {
    pub det_j: f64,
}

/// Element stiffness matrix Kₑ = ∫ Bᵀ D B dV (30 x 30).
pub fn stiffness(x: &[Point; 10], d: &DMatrix) -> Result<[[f64; 30]; 30], BadElement> {
    let mut ke = [[0.0; 30]; 30];
    for (p, w) in GAUSS4 {
        let (g, det) = gradients(x, p);
        if !(det > 0.0) {
            return Err(BadElement { det_j: det });
        }
        let b = b_matrix(&g);
        let mut db = [[0.0; 30]; 6];
        for r in 0..6 {
            for c in 0..30 {
                db[r][c] = (0..6).map(|k| d[r][k] * b[k][c]).sum();
            }
        }
        let f = w * det;
        for i in 0..30 {
            for j in i..30 {
                ke[i][j] += f * (0..6).map(|k| b[k][i] * db[k][j]).sum::<f64>();
            }
        }
    }
    for i in 0..30 {
        for j in 0..i {
            ke[i][j] = ke[j][i];
        }
    }
    Ok(ke)
}

/// Stress σ = D B uₑ at natural point `p`.
pub fn stress_at(x: &[Point; 10], d: &DMatrix, ue: &[f64; 30], p: [f64; 3]) -> [f64; 6] {
    let (g, _) = gradients(x, p);
    let b = b_matrix(&g);
    let mut eps = [0.0; 6];
    for r in 0..6 {
        eps[r] = (0..30).map(|c| b[r][c] * ue[c]).sum();
    }
    let mut s = [0.0; 6];
    for r in 0..6 {
        s[r] = (0..6).map(|k| d[r][k] * eps[k]).sum();
    }
    s
}

/// Internal force fₑ = ∫ Bᵀ σ dV for element displacements uₑ.
pub fn internal_force(x: &[Point; 10], d: &DMatrix, ue: &[f64; 30]) -> [f64; 30] {
    let mut f = [0.0; 30];
    for (p, w) in GAUSS4 {
        let (g, det) = gradients(x, p);
        let b = b_matrix(&g);
        let mut eps = [0.0; 6];
        for r in 0..6 {
            eps[r] = (0..30).map(|c| b[r][c] * ue[c]).sum();
        }
        let mut s = [0.0; 6];
        for r in 0..6 {
            s[r] = (0..6).map(|k| d[r][k] * eps[k]).sum();
        }
        for c in 0..30 {
            f[c] += w * det * (0..6).map(|k| b[k][c] * s[k]).sum::<f64>();
        }
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::Isotropic;

    fn skewed_tet() -> [Point; 10] {
        let c = [[0.1, -0.2, 0.0], [2.0, 0.3, 0.1], [0.4, 1.7, -0.2], [0.3, 0.5, 1.4]];
        let mut x = [[0.0; 3]; 10];
        x[..4].copy_from_slice(&c);
        for (k, &(a, b)) in TET10_EDGES.iter().enumerate() {
            x[4 + k] = [0, 1, 2].map(|i| 0.5 * (c[a][i] + c[b][i]));
        }
        x
    }

    #[test]
    fn partition_of_unity_and_kronecker() {
        for (i, p) in NODE_NATURAL.iter().enumerate() {
            let n = shape(*p);
            for (j, v) in n.iter().enumerate() {
                assert!((v - if i == j { 1.0 } else { 0.0 }).abs() < 1e-14);
            }
        }
        let dn = dshape([0.2, 0.3, 0.1]);
        for c in 0..3 {
            assert!(dn.iter().map(|d| d[c]).sum::<f64>().abs() < 1e-14);
        }
    }

    #[test]
    fn quadrature_integrates_volume() {
        let x = skewed_tet();
        let v: f64 = GAUSS4.iter().map(|&(p, w)| w * gradients(&x, p).1).sum();
        let v_exact = sv_mesh::tet_volume6(x[0], x[1], x[2], x[3]) / 6.0;
        assert!((v - v_exact).abs() < 1e-13 * v_exact.abs());
        assert!((GAUSS4.iter().map(|g| g.1).sum::<f64>() - 1.0 / 6.0).abs() < 1e-15);
    }

    #[test]
    fn stiffness_annihilates_rigid_body_motion() {
        let x = skewed_tet();
        let d = Isotropic::new(210_000.0, 0.3).d_matrix();
        let ke = stiffness(&x, &d).unwrap();
        // Three translations and three infinitesimal rotations.
        let modes: Vec<[f64; 30]> = (0..6)
            .map(|m| {
                let mut u = [0.0; 30];
                for (i, p) in x.iter().enumerate() {
                    let v = match m {
                        0 => [1.0, 0.0, 0.0],
                        1 => [0.0, 1.0, 0.0],
                        2 => [0.0, 0.0, 1.0],
                        3 => [0.0, -p[2], p[1]],
                        4 => [p[2], 0.0, -p[0]],
                        _ => [-p[1], p[0], 0.0],
                    };
                    u[3 * i..3 * i + 3].copy_from_slice(&v);
                }
                u
            })
            .collect();
        let scale = ke.iter().map(|r| r.iter().map(|v| v.abs()).fold(0.0, f64::max)).fold(0.0, f64::max);
        for u in &modes {
            for row in &ke {
                let f: f64 = row.iter().zip(u).map(|(a, b)| a * b).sum();
                assert!(f.abs() < 1e-9 * scale, "rigid-body force {f}");
            }
        }
    }

    #[test]
    fn inverted_element_is_rejected() {
        let mut x = skewed_tet();
        x.swap(1, 2);
        // Fix mid-edge nodes to match the swapped corners.
        let c = [x[0], x[1], x[2], x[3]];
        for (k, &(a, b)) in TET10_EDGES.iter().enumerate() {
            x[4 + k] = [0, 1, 2].map(|i| 0.5 * (c[a][i] + c[b][i]));
        }
        let d = Isotropic::new(1.0, 0.3).d_matrix();
        assert!(stiffness(&x, &d).is_err());
    }
}
