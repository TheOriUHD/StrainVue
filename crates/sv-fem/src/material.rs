//! Constitutive models.

use serde::Serialize;

/// 6x6 elasticity matrix in Voigt order (xx, yy, zz, xy, yz, zx),
/// with engineering shear strains.
pub type DMatrix = [[f64; 6]; 6];

/// Isotropic linear elastic material. Units are the caller's (StrainVue uses mm, N, MPa).
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Isotropic {
    pub youngs: f64,
    pub poisson: f64,
}

impl Isotropic {
    pub fn new(youngs: f64, poisson: f64) -> Self {
        assert!(youngs > 0.0, "Young's modulus must be positive");
        assert!(poisson > -1.0 && poisson < 0.5, "Poisson's ratio must be in (-1, 0.5)");
        Self { youngs, poisson }
    }

    pub fn shear_modulus(&self) -> f64 {
        self.youngs / (2.0 * (1.0 + self.poisson))
    }

    pub fn d_matrix(&self) -> DMatrix {
        let (e, nu) = (self.youngs, self.poisson);
        let c = e / ((1.0 + nu) * (1.0 - 2.0 * nu));
        let mut d = [[0.0; 6]; 6];
        for i in 0..3 {
            for j in 0..3 {
                d[i][j] = if i == j { c * (1.0 - nu) } else { c * nu };
            }
            d[i + 3][i + 3] = self.shear_modulus();
        }
        d
    }

    /// Compliance matrix S = D⁻¹ (Voigt, engineering shear).
    pub fn compliance(&self) -> DMatrix {
        let (e, nu) = (self.youngs, self.poisson);
        let mut s = [[0.0; 6]; 6];
        for i in 0..3 {
            for j in 0..3 {
                s[i][j] = if i == j { 1.0 / e } else { -nu / e };
            }
            s[i + 3][i + 3] = 1.0 / self.shear_modulus();
        }
        s
    }
}

/// Von Mises equivalent stress from a Voigt stress vector.
pub fn von_mises(s: &[f64; 6]) -> f64 {
    let [xx, yy, zz, xy, yz, zx] = *s;
    (0.5 * ((xx - yy).powi(2) + (yy - zz).powi(2) + (zz - xx).powi(2)) + 3.0 * (xy * xy + yz * yz + zx * zx)).sqrt()
}

/// Transversely isotropic linear elastic material (e.g. FDM prints): isotropic in
/// the plane normal to `axis`, different along `axis` (the build direction).
#[derive(Clone, Copy, Debug, Serialize)]
pub struct TransverselyIsotropic {
    /// In-plane Young's modulus.
    pub e_plane: f64,
    /// Young's modulus along the axis.
    pub e_axis: f64,
    /// In-plane Poisson's ratio ν_p.
    pub nu_plane: f64,
    /// Poisson's ratio ν_zp: in-plane contraction from axial stress, ε_p = −ν_zp σ_z / E_z.
    pub nu_axis_plane: f64,
    /// Shear modulus for planes containing the axis.
    pub g_axis: f64,
    /// Unit vector of the material axis in model coordinates.
    pub axis: [f64; 3],
}

/// Rotation matrix whose rows are the material axes (1, 2 in plane; 3 = `axis`).
pub fn frame_from_axis(axis: [f64; 3]) -> [[f64; 3]; 3] {
    let n = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let e3 = axis.map(|v| v / n);
    let helper = if e3[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let cross =
        |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let e1 = cross(helper, e3);
    let l = (e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2]).sqrt();
    let e1 = e1.map(|v| v / l);
    let e2 = cross(e3, e1);
    [e1, e2, e3]
}

const VOIGT: [(usize, usize); 6] = [(0, 0), (1, 1), (2, 2), (0, 1), (1, 2), (2, 0)];

/// Rotate a Voigt stress (tensor shear components) into the frame with rows `r`.
pub fn rotate_stress(r: &[[f64; 3]; 3], s: &[f64; 6]) -> [f64; 6] {
    let mut t = [[0.0; 3]; 3];
    for (k, &(i, j)) in VOIGT.iter().enumerate() {
        t[i][j] = s[k];
        t[j][i] = s[k];
    }
    let mut out = [0.0; 6];
    for (k, &(a, b)) in VOIGT.iter().enumerate() {
        let mut v = 0.0;
        for i in 0..3 {
            for j in 0..3 {
                v += r[a][i] * r[b][j] * t[i][j];
            }
        }
        out[k] = v;
    }
    out
}

/// Strain transformation (engineering shear) from model to material frame: ε' = T ε.
fn strain_transform(r: &[[f64; 3]; 3]) -> [[f64; 6]; 6] {
    let mut t = [[0.0; 6]; 6];
    for col in 0..6 {
        // Unit engineering strain in component `col`, as a tensor.
        let mut e = [[0.0; 3]; 3];
        let (i, j) = VOIGT[col];
        if i == j {
            e[i][i] = 1.0;
        } else {
            e[i][j] = 0.5;
            e[j][i] = 0.5;
        }
        for (row, &(a, b)) in VOIGT.iter().enumerate() {
            let mut v = 0.0;
            for p in 0..3 {
                for q in 0..3 {
                    v += r[a][p] * r[b][q] * e[p][q];
                }
            }
            t[row][col] = if a == b { v } else { 2.0 * v };
        }
    }
    t
}

fn invert6(m: &DMatrix) -> DMatrix {
    let mut a = *m;
    let mut inv = [[0.0; 6]; 6];
    for (i, row) in inv.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for c in 0..6 {
        let p = (c..6).max_by(|&x, &y| a[x][c].abs().total_cmp(&a[y][c].abs())).unwrap();
        a.swap(c, p);
        inv.swap(c, p);
        let d = a[c][c];
        for k in 0..6 {
            a[c][k] /= d;
            inv[c][k] /= d;
        }
        for r in 0..6 {
            if r != c {
                let f = a[r][c];
                for k in 0..6 {
                    a[r][k] -= f * a[c][k];
                    inv[r][k] -= f * inv[c][k];
                }
            }
        }
    }
    inv
}

impl TransverselyIsotropic {
    /// Compliance in the material frame (1, 2 in plane, 3 = axis).
    fn local_compliance(&self) -> DMatrix {
        let (ep, ez, nup, nuzp) = (self.e_plane, self.e_axis, self.nu_plane, self.nu_axis_plane);
        let gp = ep / (2.0 * (1.0 + nup));
        let mut s = [[0.0; 6]; 6];
        s[0][0] = 1.0 / ep;
        s[1][1] = 1.0 / ep;
        s[2][2] = 1.0 / ez;
        s[0][1] = -nup / ep;
        s[1][0] = s[0][1];
        s[0][2] = -nuzp / ez;
        s[2][0] = s[0][2];
        s[1][2] = -nuzp / ez;
        s[2][1] = s[1][2];
        s[3][3] = 1.0 / gp; // 12
        s[4][4] = 1.0 / self.g_axis; // 23
        s[5][5] = 1.0 / self.g_axis; // 31
        s
    }

    /// Stiffness in model coordinates.
    pub fn d_matrix(&self) -> DMatrix {
        let dl = invert6(&self.local_compliance());
        let t = strain_transform(&frame_from_axis(self.axis));
        // D = Tᵀ D_local T
        let mut out = [[0.0; 6]; 6];
        for i in 0..6 {
            for j in 0..6 {
                let mut v = 0.0;
                for a in 0..6 {
                    for b in 0..6 {
                        v += t[a][i] * dl[a][b] * t[b][j];
                    }
                }
                out[i][j] = v;
            }
        }
        out
    }

    pub fn compliance(&self) -> DMatrix {
        invert6(&self.d_matrix())
    }
}

/// Elastic law of one material zone.
#[derive(Clone, Copy, Debug, Serialize)]
pub enum Elastic {
    Isotropic(Isotropic),
    TransverselyIsotropic(TransverselyIsotropic),
}

impl Elastic {
    pub fn d_matrix(&self) -> DMatrix {
        match self {
            Elastic::Isotropic(m) => m.d_matrix(),
            Elastic::TransverselyIsotropic(m) => m.d_matrix(),
        }
    }
    pub fn compliance(&self) -> DMatrix {
        match self {
            Elastic::Isotropic(m) => m.compliance(),
            Elastic::TransverselyIsotropic(m) => m.compliance(),
        }
    }
}

/// Thermal expansion load: temperature change per node and expansion coefficient per zone.
#[derive(Clone, Debug)]
pub struct ThermalStrain {
    /// T − T_reference per mesh node (K).
    pub delta_t: Vec<f64>,
    /// Linear expansion coefficient α per material zone (1/K).
    pub alpha: Vec<f64>,
}

/// Material zones and the zone of each element.
#[derive(Clone, Debug)]
pub struct MaterialField {
    pub zones: Vec<Elastic>,
    /// Zone index per element.
    pub of_element: Vec<u16>,
    pub d: Vec<DMatrix>,
    pub compliance: Vec<DMatrix>,
    /// Optional free thermal strain α·ΔT (stress = D(ε − ε_th)).
    pub thermal: Option<std::sync::Arc<ThermalStrain>>,
}

impl MaterialField {
    pub fn new(zones: Vec<Elastic>, of_element: Vec<u16>) -> Self {
        assert!(!zones.is_empty());
        assert!(of_element.iter().all(|&z| (z as usize) < zones.len()));
        let d = zones.iter().map(Elastic::d_matrix).collect();
        let compliance = zones.iter().map(Elastic::compliance).collect();
        Self { zones, of_element, d, compliance, thermal: None }
    }

    pub fn with_thermal(mut self, t: ThermalStrain) -> Self {
        assert_eq!(t.alpha.len(), self.zones.len(), "one expansion coefficient per zone");
        self.thermal = Some(std::sync::Arc::new(t));
        self
    }

    /// Isotropic free thermal strain α·ΔT at natural point `p` of element `e`.
    pub fn thermal_strain(&self, tet: &[u32; 10], e: usize, p: [f64; 3]) -> f64 {
        match &self.thermal {
            None => 0.0,
            Some(t) => {
                let n = crate::tet10::shape(p);
                let dt: f64 = tet.iter().enumerate().map(|(a, &node)| n[a] * t.delta_t[node as usize]).sum();
                t.alpha[self.of_element[e] as usize] * dt
            }
        }
    }

    /// Stress σ = D(B uₑ − ε_th) at natural point `p` of element `e`.
    pub fn stress_at(&self, tet: &[u32; 10], e: usize, x: &[[f64; 3]; 10], ue: &[f64; 30], p: [f64; 3]) -> [f64; 6] {
        let d = self.d_of(e);
        let mut s = crate::tet10::stress_at(x, d, ue, p);
        let eth = self.thermal_strain(tet, e, p);
        if eth != 0.0 {
            for r in 0..6 {
                s[r] -= (d[r][0] + d[r][1] + d[r][2]) * eth;
            }
        }
        s
    }

    /// Equivalent nodal load of the thermal strain, ∫ Bᵀ D ε_th dV, added to `f`.
    pub fn add_thermal_load(&self, mesh: &sv_mesh::Mesh, f: &mut [f64]) {
        if self.thermal.is_none() {
            return;
        }
        for (e, t) in mesh.tets.iter().enumerate() {
            let x = mesh.element_coords(e);
            let d = self.d_of(e);
            for (p, w) in crate::tet10::GAUSS4 {
                let eth = self.thermal_strain(t, e, p);
                if eth == 0.0 {
                    continue;
                }
                let (g, det) = crate::tet10::gradients(&x, p);
                let b = crate::tet10::b_matrix(&g);
                let s: [f64; 6] = std::array::from_fn(|r| (d[r][0] + d[r][1] + d[r][2]) * eth);
                for (a, &node) in t.iter().enumerate() {
                    for c in 0..3 {
                        let col = 3 * a + c;
                        f[3 * node as usize + c] += w * det * (0..6).map(|k| b[k][col] * s[k]).sum::<f64>();
                    }
                }
            }
        }
    }

    pub fn uniform(m: Elastic, elements: usize) -> Self {
        Self::new(vec![m], vec![0; elements])
    }

    pub fn d_of(&self, element: usize) -> &DMatrix {
        &self.d[self.of_element[element] as usize]
    }

    pub fn compliance_of(&self, element: usize) -> &DMatrix {
        &self.compliance[self.of_element[element] as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transversely_isotropic_reduces_to_isotropic() {
        let iso = Isotropic::new(2000.0, 0.3);
        let ti = TransverselyIsotropic {
            e_plane: 2000.0,
            e_axis: 2000.0,
            nu_plane: 0.3,
            nu_axis_plane: 0.3,
            g_axis: iso.shear_modulus(),
            axis: [0.3, -0.5, 0.8],
        };
        let (a, b) = (iso.d_matrix(), ti.d_matrix());
        for i in 0..6 {
            for j in 0..6 {
                assert!((a[i][j] - b[i][j]).abs() < 1e-8 * a[0][0], "{i},{j}: {} vs {}", a[i][j], b[i][j]);
            }
        }
    }

    #[test]
    fn axis_along_x_is_soft_in_x() {
        let ti = TransverselyIsotropic {
            e_plane: 3000.0,
            e_axis: 1500.0,
            nu_plane: 0.35,
            nu_axis_plane: 0.35 * 1500.0 / 3000.0,
            g_axis: 600.0,
            axis: [1.0, 0.0, 0.0],
        };
        let s = ti.compliance();
        assert!((1.0 / s[0][0] - 1500.0).abs() < 1e-6);
        assert!((1.0 / s[1][1] - 3000.0).abs() < 1e-6);
        assert!((1.0 / s[2][2] - 3000.0).abs() < 1e-6);
        // Rotation of stress: uniaxial σ along the axis becomes σ33 in the material frame.
        let r = frame_from_axis([1.0, 0.0, 0.0]);
        let local = rotate_stress(&r, &[10.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert!((local[2] - 10.0).abs() < 1e-12 && local[0].abs() < 1e-12);
    }
}
