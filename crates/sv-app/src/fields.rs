//! Result fields the viewer can contour.

use sv_core::RunOutput;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Thermal analysis temperature (values come from the thermal solution).
    Temperature,
    /// Share of the material strength used (%, 100 = first failure), worst criterion.
    StrengthUsed,
    VonMises,
    Displacement,
    Interlayer,
    Ux,
    Uy,
    Uz,
    SafetyFactor,
    MaxPrincipal,
    MinPrincipal,
    Sxx,
    Syy,
    Szz,
    Sxy,
    Syz,
    Szx,
}

impl Field {
    pub const ALL: [Field; 16] = [
        Field::StrengthUsed,
        Field::VonMises,
        Field::SafetyFactor,
        Field::Interlayer,
        Field::Displacement,
        Field::Ux,
        Field::Uy,
        Field::Uz,
        Field::MaxPrincipal,
        Field::MinPrincipal,
        Field::Sxx,
        Field::Syy,
        Field::Szz,
        Field::Sxy,
        Field::Syz,
        Field::Szx,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Temperature => "Temperature",
            Field::StrengthUsed => "Strength used",
            Field::VonMises => "Von Mises stress",
            Field::Displacement => "Displacement |u|",
            Field::Ux => "Displacement ux",
            Field::Uy => "Displacement uy",
            Field::Uz => "Displacement uz",
            Field::SafetyFactor => "Safety factor",
            Field::Interlayer => "Interlayer safety (FDM)",
            Field::MaxPrincipal => "Max principal stress",
            Field::MinPrincipal => "Min principal stress",
            Field::Sxx => "Stress σxx",
            Field::Syy => "Stress σyy",
            Field::Szz => "Stress σzz",
            Field::Sxy => "Stress τxy",
            Field::Syz => "Stress τyz",
            Field::Szx => "Stress τzx",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Field::Displacement | Field::Ux | Field::Uy | Field::Uz => "mm",
            Field::SafetyFactor | Field::Interlayer => "",
            Field::StrengthUsed => "%",
            Field::Temperature => "°C",
            _ => "MPa",
        }
    }

    /// Nodal values, or `None` if unavailable (no strength data, or not an FDM part).
    pub fn values(self, run: &RunOutput) -> Option<Vec<f64>> {
        let sol = &run.solution;
        let u = &sol.displacement;
        Some(match self {
            Field::Temperature => return None,
            Field::StrengthUsed => {
                run.summary.results.min_safety_factor.as_ref()?;
                run.safety
                    .iter()
                    .enumerate()
                    .map(|(i, &s)| {
                        let il = run.interlayer.as_ref().map_or(f64::INFINITY, |v| v[i]);
                        (100.0 / s.min(il)).min(1000.0)
                    })
                    .collect()
            }
            Field::VonMises => sol.von_mises.clone(),
            Field::Displacement => u.chunks(3).map(|v| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()).collect(),
            Field::Ux => u.chunks(3).map(|v| v[0]).collect(),
            Field::Uy => u.chunks(3).map(|v| v[1]).collect(),
            Field::Uz => u.chunks(3).map(|v| v[2]).collect(),
            Field::SafetyFactor => {
                run.summary.results.min_safety_factor.as_ref()?;
                run.safety.iter().map(|&s| s.min(10.0)).collect()
            }
            Field::Interlayer => run.interlayer.as_ref()?.iter().map(|&s| s.min(10.0)).collect(),
            Field::MaxPrincipal => sol.stress.iter().map(|s| principal(s)[0]).collect(),
            Field::MinPrincipal => sol.stress.iter().map(|s| principal(s)[2]).collect(),
            Field::Sxx => sol.stress.iter().map(|s| s[0]).collect(),
            Field::Syy => sol.stress.iter().map(|s| s[1]).collect(),
            Field::Szz => sol.stress.iter().map(|s| s[2]).collect(),
            Field::Sxy => sol.stress.iter().map(|s| s[3]).collect(),
            Field::Syz => sol.stress.iter().map(|s| s[4]).collect(),
            Field::Szx => sol.stress.iter().map(|s| s[5]).collect(),
        })
    }
}

/// Principal stresses (descending) of a Voigt stress, via the trigonometric cubic solution.
pub fn principal(s: &[f64; 6]) -> [f64; 3] {
    let [xx, yy, zz, xy, yz, zx] = *s;
    let p1 = xy * xy + yz * yz + zx * zx;
    let q = (xx + yy + zz) / 3.0;
    if p1 < 1e-30 * (q * q).max(1e-300) {
        let mut e = [xx, yy, zz];
        e.sort_by(|a, b| b.total_cmp(a));
        return e;
    }
    let p2 = (xx - q).powi(2) + (yy - q).powi(2) + (zz - q).powi(2) + 2.0 * p1;
    let p = (p2 / 6.0).sqrt();
    let b = [(xx - q) / p, xy / p, zx / p, (yy - q) / p, yz / p, (zz - q) / p];
    // det(B) / 2 with B symmetric [[b0 b1 b2] [b1 b3 b4] [b2 b4 b5]]
    let r = 0.5
        * (b[0] * (b[3] * b[5] - b[4] * b[4]) - b[1] * (b[1] * b[5] - b[4] * b[2])
            + b[2] * (b[1] * b[4] - b[3] * b[2]));
    let phi = r.clamp(-1.0, 1.0).acos() / 3.0;
    let e1 = q + 2.0 * p * phi.cos();
    let e3 = q + 2.0 * p * (phi + 2.0 * std::f64::consts::PI / 3.0).cos();
    [e1, 3.0 * q - e1 - e3, e3]
}

#[cfg(test)]
mod tests {
    use super::principal;

    #[test]
    fn principal_of_known_tensor() {
        // Pure shear τ: principal ±τ, 0.
        let p = principal(&[0.0, 0.0, 0.0, 5.0, 0.0, 0.0]);
        assert!((p[0] - 5.0).abs() < 1e-12 && p[1].abs() < 1e-12 && (p[2] + 5.0).abs() < 1e-12);
        let d = principal(&[3.0, -1.0, 2.0, 0.0, 0.0, 0.0]);
        assert_eq!(d, [3.0, 2.0, -1.0]);
    }
}
