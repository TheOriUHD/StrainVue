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
