//! FDM printer presets: the stock "0.20 mm standard" process profile each printer's
//! own slicer ships, so a study can start from the settings the part will really be
//! printed with.
//!
//! Values were read from the slicer profile files (inheritance chains resolved):
//! - Bambu Studio `resources/profiles/BBL/process/0.20mm Standard @BBL <printer>.json`
//!   → `fdm_process_single_0.20.json` / `fdm_process_dual_0.20_nozzle_0.4.json` → `fdm_process_common.json`.
//! - PrusaSlicer `PrusaSlicer-settings-prusa-fff/PrusaResearch/2.5.16.ini`, the printer's
//!   `default_print_profile` (or its 0.20 mm sibling where the default is another height).
//! - OrcaSlicer `resources/profiles/<Vendor>/process/0.20mm Standard @<printer>.json`.
//!
//! `line_width` is the slicer's default / outer-wall extrusion width (Bambu and Orca use
//! 0.42 outer and 0.45 inner walls; Prusa uses 0.45 for every extrusion).

use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Printer {
    pub id: &'static str,
    pub name: &'static str,
    pub vendor: &'static str,
    /// Nozzle diameter (mm).
    pub nozzle: f64,
    /// Layer height (mm).
    pub layer_height: f64,
    /// Default extrusion line width (mm).
    pub line_width: f64,
    /// Perimeters / wall loops.
    pub wall_loops: u32,
    pub top_layers: u32,
    pub bottom_layers: u32,
    /// Sparse infill density in (0, 1].
    pub infill_density: f64,
    /// Infill pattern id (see [`crate::process::INFILL_PATTERNS`]).
    pub infill_pattern: &'static str,
    /// Slicer profile the values come from.
    pub source: &'static str,
}

#[allow(clippy::too_many_arguments)]
const fn p(
    id: &'static str,
    name: &'static str,
    vendor: &'static str,
    nozzle: f64,
    layer_height: f64,
    line_width: f64,
    walls: u32,
    top: u32,
    bottom: u32,
    infill_density: f64,
    infill_pattern: &'static str,
    source: &'static str,
) -> Printer {
    Printer {
        id,
        name,
        vendor,
        nozzle,
        layer_height,
        line_width,
        wall_loops: walls,
        top_layers: top,
        bottom_layers: bottom,
        infill_density,
        infill_pattern,
        source,
    }
}

const BBL: &str = "Bambu Studio \"0.20mm Standard\" (fdm_process_common: 2 walls, 3 bottom, 15% grid; fdm_process_single_0.20: 5 top)";
const BBL_H2D: &str =
    "Bambu Studio \"0.20mm Standard @BBL H2D\" (fdm_process_dual_0.20_nozzle_0.4: 5 top; fdm_process_common)";

pub const PRINTERS: &[Printer] = &[
    // Generic presets first.
    p(
        "generic-0.4",
        "Generic 0.4 mm nozzle",
        "Generic",
        0.4,
        0.20,
        0.42,
        2,
        5,
        3,
        0.15,
        "grid",
        "OrcaSlicer fdm_process_common defaults (0.20 mm, 0.42 mm lines, 2 walls, 5 top / 3 bottom, 15% grid)",
    ),
    p(
        "generic-0.6",
        "Generic 0.6 mm nozzle",
        "Generic",
        0.6,
        0.30,
        0.62,
        2,
        3,
        3,
        0.15,
        "grid",
        "Bambu Studio / OrcaSlicer \"0.30mm Standard 0.6 nozzle\" (fdm_process_single_0.30_nozzle_0.6)",
    ),
    // Bambu Lab (Bambu Studio).
    p("bambu-x1c", "Bambu Lab X1 Carbon", "Bambu Lab", 0.4, 0.20, 0.42, 2, 5, 3, 0.15, "grid", BBL),
    p("bambu-x1e", "Bambu Lab X1E", "Bambu Lab", 0.4, 0.20, 0.42, 2, 5, 3, 0.15, "grid", BBL),
    p("bambu-p1s", "Bambu Lab P1S", "Bambu Lab", 0.4, 0.20, 0.42, 2, 5, 3, 0.15, "grid", BBL),
    p("bambu-p1p", "Bambu Lab P1P", "Bambu Lab", 0.4, 0.20, 0.42, 2, 5, 3, 0.15, "grid", BBL),
    p("bambu-a1", "Bambu Lab A1", "Bambu Lab", 0.4, 0.20, 0.42, 2, 5, 3, 0.15, "grid", BBL),
    p("bambu-a1-mini", "Bambu Lab A1 mini", "Bambu Lab", 0.4, 0.20, 0.42, 2, 5, 3, 0.15, "grid", BBL),
    p("bambu-h2d", "Bambu Lab H2D", "Bambu Lab", 0.4, 0.20, 0.42, 2, 5, 3, 0.15, "grid", BBL_H2D),
    // Prusa Research (PrusaSlicer).
    p(
        "prusa-mk4s",
        "Prusa MK4S",
        "Prusa Research",
        0.4,
        0.20,
        0.45,
        2,
        5,
        3,
        0.15,
        "grid",
        "PrusaSlicer \"0.20mm SPEED @MK4S 0.4\" (default; via *MK4IS_common*)",
    ),
    p(
        "prusa-mk4",
        "Prusa MK4 (input shaper)",
        "Prusa Research",
        0.4,
        0.20,
        0.45,
        2,
        5,
        3,
        0.15,
        "grid",
        "PrusaSlicer \"0.20mm SPEED @MK4IS 0.4\" (default; pre-IS firmware: 0.20mm QUALITY @MK4, 4 bottom)",
    ),
    p(
        "prusa-mk3s",
        "Prusa MK3S / MK3S+",
        "Prusa Research",
        0.4,
        0.20,
        0.45,
        2,
        5,
        4,
        0.15,
        "gyroid",
        "PrusaSlicer \"0.20mm QUALITY @MK3\" (default is 0.15mm QUALITY: 6 top / 5 bottom)",
    ),
    p(
        "prusa-core-one",
        "Prusa CORE One",
        "Prusa Research",
        0.4,
        0.20,
        0.45,
        2,
        5,
        3,
        0.15,
        "grid",
        "PrusaSlicer \"0.20mm SPEED @COREONE 0.4\" (default; inherits 0.20mm SPEED @MK4S 0.4)",
    ),
    p(
        "prusa-xl",
        "Prusa XL (input shaper)",
        "Prusa Research",
        0.4,
        0.20,
        0.45,
        2,
        5,
        3,
        0.15,
        "grid",
        "PrusaSlicer \"0.20mm SPEED @XLIS 0.4\" (default)",
    ),
    p(
        "prusa-mini",
        "Prusa MINI+ (input shaper)",
        "Prusa Research",
        0.4,
        0.20,
        0.45,
        2,
        5,
        4,
        0.15,
        "grid",
        "PrusaSlicer \"0.20mm SPEED @MINIIS 0.4\" (default; *MINIIS_common*: 5 top / 4 bottom)",
    ),
    // Creality (OrcaSlicer).
    p(
        "creality-k1",
        "Creality K1",
        "Creality",
        0.4,
        0.20,
        0.42,
        2,
        5,
        3,
        0.15,
        "grid",
        "OrcaSlicer \"0.20mm Standard @Creality K1 (0.4 nozzle)\"",
    ),
    p(
        "creality-k1-max",
        "Creality K1 Max",
        "Creality",
        0.4,
        0.20,
        0.42,
        2,
        5,
        3,
        0.15,
        "grid",
        "OrcaSlicer \"0.20mm Standard @Creality K1Max (0.4 nozzle)\"",
    ),
    p(
        "creality-ender3-v3",
        "Creality Ender-3 V3",
        "Creality",
        0.4,
        0.20,
        0.42,
        3,
        3,
        3,
        0.15,
        "crosshatch",
        "OrcaSlicer \"0.20mm Standard @Creality Ender3V3 0.4 nozzle\"",
    ),
    // Others (OrcaSlicer).
    p(
        "voron-2.4",
        "Voron 2.4",
        "Voron Design",
        0.4,
        0.20,
        0.40,
        3,
        4,
        3,
        0.15,
        "crosshatch",
        "OrcaSlicer \"0.20mm Standard @Voron\" (voron_common: 0.40 mm walls, 0.45 mm infill lines)",
    ),
    p(
        "elegoo-neptune-4",
        "Elegoo Neptune 4",
        "Elegoo",
        0.4,
        0.20,
        0.42,
        2,
        5,
        4,
        0.15,
        "cubic",
        "OrcaSlicer \"0.20mm Standard @Elegoo N4 0.4 nozzle\" (fdm_process_elegoo_04020 / elegoo_common)",
    ),
    p(
        "anycubic-kobra-3",
        "Anycubic Kobra 3",
        "Anycubic",
        0.4,
        0.20,
        0.42,
        2,
        5,
        3,
        0.15,
        "crosshatch",
        "OrcaSlicer \"0.20mm Standard @Anycubic Kobra 3 0.4 nozzle\"",
    ),
];

pub fn find(id: &str) -> Option<&'static Printer> {
    let id = id.to_ascii_lowercase();
    PRINTERS.iter().find(|p| p.id == id)
}

/// Printer vendors, sorted, unique, "Generic" first.
pub fn vendors() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = PRINTERS.iter().map(|p| p.vendor).filter(|v| *v != "Generic").collect();
    v.sort_unstable();
    v.dedup();
    v.insert(0, "Generic");
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_and_unique_ids() {
        let x1c = find("bambu-x1c").unwrap();
        assert_eq!((x1c.wall_loops, x1c.top_layers, x1c.bottom_layers), (2, 5, 3));
        assert_eq!(find("PRUSA-MK4S").unwrap().line_width, 0.45);
        assert!(find("nope").is_none());
        let mut ids: Vec<_> = PRINTERS.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PRINTERS.len());
        assert_eq!(vendors()[0], "Generic");
        for p in PRINTERS {
            assert!(p.nozzle > 0.0 && p.layer_height > 0.0 && p.line_width >= p.nozzle * 0.9, "{}", p.id);
            assert!(p.infill_density > 0.0 && p.infill_density <= 1.0);
            assert!(crate::process::infill_pattern(p.infill_pattern).is_some(), "{}", p.infill_pattern);
        }
    }
}
