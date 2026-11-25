//! Built-in material library.
//!
//! Values are typical room-temperature handbook properties (ASM Handbook /
//! Aluminum Association / vendor datasheets), not design minimums. Each
//! record names its source so results can be traced. Units: MPa, tonne/mm³.

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Material {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub youngs: f64,
    pub poisson: f64,
    #[serde(rename = "yield")]
    pub yield_strength: f64,
    pub ultimate: f64,
    /// tonne/mm³ (7.85e-9 = 7850 kg/m³).
    pub density: f64,
    pub source: &'static str,
}

pub const LIBRARY: &[Material] = &[
    Material {
        id: "steel-1018",
        name: "Steel AISI 1018, cold drawn",
        category: "metal",
        youngs: 205_000.0,
        poisson: 0.29,
        yield_strength: 370.0,
        ultimate: 440.0,
        density: 7.87e-9,
        source: "ASM Handbook Vol. 1 (typical)",
    },
    Material {
        id: "steel-4140",
        name: "Steel AISI 4140, quenched & tempered",
        category: "metal",
        youngs: 205_000.0,
        poisson: 0.29,
        yield_strength: 655.0,
        ultimate: 1020.0,
        density: 7.85e-9,
        source: "ASM Handbook Vol. 1 (typical, Q&T 540 °C)",
    },
    Material {
        id: "ss-304",
        name: "Stainless steel 304, annealed",
        category: "metal",
        youngs: 193_000.0,
        poisson: 0.29,
        yield_strength: 215.0,
        ultimate: 505.0,
        density: 8.0e-9,
        source: "ASM Handbook Vol. 1 (typical)",
    },
    Material {
        id: "al-6061-t6",
        name: "Aluminium 6061-T6",
        category: "metal",
        youngs: 68_900.0,
        poisson: 0.33,
        yield_strength: 276.0,
        ultimate: 310.0,
        density: 2.70e-9,
        source: "Aluminum Association / ASM (typical)",
    },
    Material {
        id: "al-7075-t6",
        name: "Aluminium 7075-T6",
        category: "metal",
        youngs: 71_700.0,
        poisson: 0.33,
        yield_strength: 503.0,
        ultimate: 572.0,
        density: 2.81e-9,
        source: "Aluminum Association / ASM (typical)",
    },
    Material {
        id: "ti-6al-4v",
        name: "Titanium Ti-6Al-4V, annealed",
        category: "metal",
        youngs: 113_800.0,
        poisson: 0.342,
        yield_strength: 880.0,
        ultimate: 950.0,
        density: 4.43e-9,
        source: "ASM Handbook Vol. 2 (typical)",
    },
];

pub fn find(id: &str) -> Option<&'static Material> {
    let id = id.to_ascii_lowercase();
    LIBRARY.iter().find(|m| m.id == id)
}
