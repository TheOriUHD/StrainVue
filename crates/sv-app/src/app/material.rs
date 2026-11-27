//! Process-first material picker: choose how the part is made, then pick from the
//! materials made that way (searchable, with the key numbers on every row).

use super::App;
use crate::theme::{self, BG_FIELD, BG_HOVER, BORDER, TEXT, TEXT_DIM};
use eframe::egui::{self, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Vec2};
use sv_core::materials::{LIBRARY, Material};
use sv_core::study::{MaterialSpec, ProcessKind};

fn process_of(m: &Material) -> ProcessKind {
    match m.process {
        "fdm" => ProcessKind::Fdm,
        "sla" => ProcessKind::Sla,
        "sls" => ProcessKind::Sls,
        "casting" => ProcessKind::Casting,
        "injection" => ProcessKind::Injection,
        _ => ProcessKind::Cnc,
    }
}

/// Materials offered for a process. Machining takes any wrought metal or plastic stock;
/// casting also lists the castable alloys.
fn offered(kind: ProcessKind, m: &Material) -> bool {
    let p = process_of(m);
    match kind {
        ProcessKind::Generic => true,
        ProcessKind::Cnc => p == ProcessKind::Cnc,
        k => p == k,
    }
}

fn spec_for(m: &Material) -> MaterialSpec {
    MaterialSpec {
        name: Some(m.id.into()),
        youngs: None,
        poisson: None,
        yield_strength: None,
        ultimate: None,
        density: None,
        youngs_z: None,
        strength_z: None,
        conductivity: None,
        expansion: None,
    }
}

fn fmt_modulus(mpa: f64) -> String {
    if mpa >= 1000.0 { format!("{:.1} GPa", mpa / 1000.0) } else { format!("{mpa:.0} MPa") }
}

/// How a part can be made, as tiles: process, label.
const TILES: [(ProcessKind, &str); 6] = [
    (ProcessKind::Fdm, "3D print"),
    (ProcessKind::Sla, "Resin"),
    (ProcessKind::Sls, "Powder"),
    (ProcessKind::Cnc, "Machined"),
    (ProcessKind::Casting, "Cast"),
    (ProcessKind::Injection, "Moulded"),
];

/// Material families, in the order they are offered.
const FAMILIES: [&str; 34] = [
    "PLA",
    "PLA-CF",
    "PETG",
    "PETG-CF",
    "PCTG",
    "PET-CF",
    "ABS",
    "ABS-GF",
    "ASA",
    "ASA-CF",
    "ASA-GF",
    "PC",
    "PC-CF",
    "PC-ABS",
    "PA (Nylon)",
    "PA-CF",
    "PA-GF",
    "PPA-CF",
    "TPU",
    "PPS-CF",
    "PEEK",
    "PEI",
    "HIPS",
    "PVB",
    "Steel",
    "Stainless steel",
    "Aluminium",
    "Titanium",
    "Brass",
    "Cast iron",
    "Zinc",
    "POM",
    "Resin",
    "Other",
];

/// The family a library material belongs to (PLA, ASA-CF, Aluminium, …), from its id and
/// name.
pub(super) fn family(m: &Material) -> &'static str {
    let t = format!("{} {}", m.id, m.name).to_lowercase();
    let has = |k: &str| t.contains(k);
    if m.category == "metal" {
        // Most specific first: "Ti-6Al-4V" holds "al-", "brass-" holds "ss-".
        return if has("titan") || m.id.starts_with("ti-") {
            "Titanium"
        } else if has("brass") {
            "Brass"
        } else if has("stainless") || m.id.starts_with("ss-") {
            "Stainless steel"
        } else if has("steel") {
            "Steel"
        } else if has("alumin") || m.id.starts_with("al-") {
            "Aluminium"
        } else if has("iron") {
            "Cast iron"
        } else if has("zamak") || has("zinc") {
            "Zinc"
        } else {
            "Other"
        };
    }
    if m.category == "resin" || m.process == "sla" {
        return "Resin";
    }
    let cf = has("-cf") || has(" cf") || has("carbon");
    let gf = has("-gf") || has(" gf") || has("glass");
    let base = if has("pps") {
        "PPS"
    } else if has("ppa") {
        // Polyphthalamide: a polymer of its own, not a nylon grade.
        "PPA"
    } else if has("peek") {
        "PEEK"
    } else if has("pei") || has("ultem") {
        "PEI"
    } else if has("pc-abs") || has("pc/abs") || has("pc abs") {
        "PC-ABS"
    } else if has("pctg") {
        "PCTG"
    } else if has("petg") || has("cpe") || has("ngen") || has("colorfabb-xt") || has("colorfabb-ht") {
        "PETG"
    } else if has("pet") {
        "PET"
    } else if has("asa") {
        "ASA"
    } else if has("abs") {
        "ABS"
    } else if has("hips") {
        "HIPS"
    } else if has("pvb") || has("polysmooth") {
        "PVB"
    } else if has("tpu") || has("polyflex") {
        "TPU"
    } else if has("pom") {
        "POM"
    } else if has("pla") || has("pha") || has("greentec") {
        "PLA"
    } else if has("pa") || has("nylon") || has("polymide") {
        "PA"
    } else if has("pc") {
        "PC"
    } else {
        return "Other";
    };
    let pick = |name: &str| FAMILIES.iter().copied().find(|f| *f == name).unwrap_or("Other");
    match (base, cf, gf) {
        ("PA", true, _) => "PA-CF",
        ("PA", _, true) => "PA-GF",
        ("PA", _, _) => "PA (Nylon)",
        ("PPS", ..) => "PPS-CF",
        ("PPA", ..) => "PPA-CF",
        (b, true, _) => pick(&format!("{b}-CF")),
        (b, _, true) => pick(&format!("{b}-GF")),
        (b, ..) => pick(b),
    }
}

/// The material a family chip picks: the generic grade, else the first one listed.
fn family_default(kind: ProcessKind, fam: &str) -> Option<&'static Material> {
    let in_fam = |m: &&Material| offered(kind, m) && family(m) == fam;
    LIBRARY.iter().filter(in_fam).find(|m| m.vendor == "Generic").or_else(|| LIBRARY.iter().find(in_fam))
}

/// The display name of a grade without the vendor (shown in its own column).
fn grade_name(m: &Material) -> String {
    let n = m.name.replace(", FDM", "").replace(" (FDM)", "");
    n.strip_prefix(m.vendor).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or(n)
}

/// Small line icon for a process tile.
fn process_icon(p: &egui::Painter, c: egui::Pos2, kind: ProcessKind, color: Color32) {
    let s = Stroke::new(1.5, color);
    let v = |x: f32, y: f32| c + Vec2::new(x, y);
    match kind {
        ProcessKind::Fdm => {
            // Nozzle over stacked layers.
            p.add(egui::Shape::convex_polygon(
                vec![v(-5.0, -11.0), v(5.0, -11.0), v(2.0, -4.0), v(-2.0, -4.0)],
                Color32::TRANSPARENT,
                s,
            ));
            p.line_segment([v(0.0, -4.0), v(0.0, -2.0)], s);
            for (k, w) in [(2.0, 9.0), (5.5, 11.0), (9.0, 11.0)] {
                p.line_segment([v(-w, k), v(w, k)], s);
            }
        }
        ProcessKind::Sla => {
            // A vat and a drop.
            p.line_segment([v(-11.0, 2.0), v(-11.0, 9.0)], s);
            p.line_segment([v(-11.0, 9.0), v(11.0, 9.0)], s);
            p.line_segment([v(11.0, 9.0), v(11.0, 2.0)], s);
            p.circle_stroke(v(0.0, -3.0), 3.5, s);
            p.line_segment([v(-2.6, -5.4), v(0.0, -11.0)], s);
            p.line_segment([v(2.6, -5.4), v(0.0, -11.0)], s);
        }
        ProcessKind::Sls => {
            // Powder grains.
            for (x, y) in [
                (-8.0, 6.0),
                (-3.0, 7.0),
                (2.0, 6.0),
                (7.0, 7.0),
                (-6.0, 1.0),
                (0.0, 1.5),
                (5.0, 1.0),
                (-3.0, -4.0),
                (3.0, -4.0),
                (0.0, -9.0),
            ] {
                p.circle_filled(v(x, y), 1.8, color);
            }
        }
        ProcessKind::Cnc => {
            // An end mill above a block.
            p.rect_stroke(Rect::from_min_max(v(-3.0, -11.0), v(3.0, -1.0)), 0.0, s, egui::StrokeKind::Middle);
            p.line_segment([v(-3.0, -7.0), v(3.0, -9.0)], s);
            p.line_segment([v(-3.0, -3.0), v(3.0, -5.0)], s);
            p.rect_stroke(Rect::from_min_max(v(-11.0, 3.0), v(11.0, 10.0)), 0.0, s, egui::StrokeKind::Middle);
        }
        ProcessKind::Casting => {
            // A ladle pouring into a mould.
            p.line_segment([v(-11.0, -9.0), v(-2.0, -9.0)], s);
            p.line_segment([v(-2.0, -9.0), v(1.0, -5.0)], s);
            p.line_segment([v(-11.0, -9.0), v(-9.0, -5.0)], s);
            p.line_segment([v(-9.0, -5.0), v(1.0, -5.0)], s);
            p.line_segment([v(2.0, -3.0), v(2.0, 2.0)], Stroke::new(1.5, color.gamma_multiply(0.8)));
            p.line_segment([v(-6.0, 2.0), v(-6.0, 10.0)], s);
            p.line_segment([v(-6.0, 10.0), v(10.0, 10.0)], s);
            p.line_segment([v(10.0, 10.0), v(10.0, 2.0)], s);
        }
        _ => {
            // Two mould halves.
            p.rect_stroke(Rect::from_min_max(v(-11.0, -9.0), v(11.0, -1.0)), 0.0, s, egui::StrokeKind::Middle);
            p.rect_stroke(Rect::from_min_max(v(-11.0, 2.0), v(11.0, 10.0)), 0.0, s, egui::StrokeKind::Middle);
            p.circle_stroke(v(0.0, 0.5), 3.0, s);
        }
    }
}

/// A selectable tile: icon above a label (or just the label when `kind` is None).
fn tile(ui: &mut egui::Ui, size: Vec2, label: &str, kind: Option<ProcessKind>, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    let (fill, stroke) = if on {
        (theme::ACCENT_DIM, theme::ACCENT)
    } else if resp.hovered() {
        (BG_HOVER, theme::BORDER_STRONG)
    } else {
        (theme::BG_ACTIVE, Color32::TRANSPARENT)
    };
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
    p.rect_stroke(rect, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let fg = if on || resp.hovered() { Color32::WHITE } else { TEXT };
    match kind {
        Some(k) => {
            process_icon(p, rect.center() - Vec2::new(0.0, 8.0), k, fg);
            p.text(
                rect.center() + Vec2::new(0.0, 15.0),
                egui::Align2::CENTER_CENTER,
                label,
                FontId::proportional(11.5),
                fg,
            );
        }
        None => {
            p.text(rect.center(), egui::Align2::CENTER_CENTER, label, FontId::proportional(12.0), fg);
        }
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, label));
    resp
}

impl App {
    /// The material: how the part is made (tiles), then the family (chips), then the grade
    /// (a short list by vendor), or custom values. Returns true on change.
    pub(super) fn material_section(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let found = self.study.material.name.as_deref().and_then(sv_core::materials::find);
        let custom = found.is_none();
        let kind_now = self.study.process.as_ref().map_or(ProcessKind::Generic, |p| p.kind);
        // A study made "any process" shows under the process its material is made by.
        let kind = if kind_now == ProcessKind::Generic { found.map_or(ProcessKind::Cnc, process_of) } else { kind_now };

        // Process tiles, three to a row, and Custom across the full width below.
        let gap = 4.0;
        let w = ((ui.available_width() - 2.0 * gap) / 3.0).floor();
        let mut pick = None;
        for row in TILES.chunks(3) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &(k, label) in row {
                    if tile(ui, Vec2::new(w, 52.0), label, Some(k), !custom && kind == k).clicked() {
                        pick = Some(k);
                    }
                }
            });
            ui.add_space(gap - ui.spacing().item_spacing.y);
        }
        if tile(ui, Vec2::new(3.0 * w + 2.0 * gap, 26.0), "Custom material", None, custom).clicked() && !custom {
            let r = sv_core::resolve_material(&self.study.material).ok();
            self.study.material = MaterialSpec {
                name: None,
                youngs: Some(r.as_ref().map_or(200_000.0, |m| m.youngs)),
                poisson: Some(r.as_ref().map_or(0.3, |m| m.poisson)),
                yield_strength: r.as_ref().and_then(|m| m.yield_strength),
                ultimate: r.as_ref().and_then(|m| m.ultimate),
                density: r.as_ref().and_then(|m| m.density),
                youngs_z: r.as_ref().and_then(|m| m.youngs_z),
                strength_z: r.as_ref().and_then(|m| m.strength_z),
                conductivity: r.as_ref().and_then(|m| m.conductivity),
                expansion: r.as_ref().and_then(|m| m.expansion),
            };
            changed = true;
        }
        if let Some(k) = pick.filter(|&k| custom || k != kind || kind_now == ProcessKind::Generic) {
            let p = self.study.process.get_or_insert_with(Default::default);
            p.kind = k;
            // A first print starts from a stock slicer profile, not a solid block.
            if k == ProcessKind::Fdm
                && p.printer.is_none()
                && p.wall_thickness.is_none()
                && p.infill_density >= 0.999
                && let Some(pr) = sv_core::printers::find("generic-0.4")
            {
                p.apply_printer(pr);
            }
            // Keep the material if it is made this way, else take the family's usual grade.
            if found.is_none_or(|m| !offered(k, m)) {
                let first = LIBRARY.iter().find(|m| offered(k, m)).map(family).unwrap_or("Other");
                let fam = if k == ProcessKind::Fdm { "PLA" } else { first };
                if let Some(m) = family_default(k, fam) {
                    self.study.material = spec_for(m);
                }
            }
            changed = true;
        }
        let found = self.study.material.name.as_deref().and_then(sv_core::materials::find);
        let kind = self.study.process.as_ref().map_or(ProcessKind::Generic, |p| p.kind);
        let kind = if kind == ProcessKind::Generic { found.map_or(ProcessKind::Cnc, process_of) } else { kind };

        match found {
            None => changed |= self.custom_material(ui),
            Some(cur) => {
                // Families made by this process.
                let fam_now = family(cur);
                let mut fams: Vec<&str> = FAMILIES
                    .iter()
                    .copied()
                    .filter(|f| LIBRARY.iter().any(|m| offered(kind, m) && family(m) == *f))
                    .collect();
                // Machining and casting are mostly metal work: metals first there.
                let metal = |f: &str| LIBRARY.iter().any(|m| family(m) == f && m.category == "metal");
                if kind != ProcessKind::Fdm {
                    fams.sort_by_key(|f| !metal(f));
                }
                if fams.len() > 1 {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                        for f in &fams {
                            if chip(ui, f, *f == fam_now).clicked()
                                && *f != fam_now
                                && let Some(m) = family_default(kind, f)
                            {
                                self.study.material = spec_for(m);
                                changed = true;
                            }
                        }
                    });
                }
                // The grades of the family, by vendor.
                let fam_now =
                    self.study.material.name.as_deref().and_then(sv_core::materials::find).map_or(fam_now, family);
                let mut grades: Vec<&Material> =
                    LIBRARY.iter().filter(|m| offered(kind, m) && family(m) == fam_now).collect();
                // The generic grade first, then by vendor.
                grades.sort_by_key(|m| (m.vendor != "Generic", m.vendor.to_lowercase()));
                let current = self.study.material.name.clone();
                ui.add_space(6.0);
                let frame = egui::Frame::new().fill(BG_FIELD).stroke(Stroke::new(1.0, BORDER)).inner_margin(1);
                frame.show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("grades").max_height(230.0).auto_shrink([false, true]).show(
                        ui,
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let vendors = grades.iter().any(|m| m.vendor != "Generic");
                            for m in &grades {
                                let on = current.as_deref() == Some(m.id);
                                if material_row(ui, m, on, vendors).clicked() && !on {
                                    self.study.material = spec_for(m);
                                    changed = true;
                                }
                            }
                        },
                    );
                });
                if let Some(m) = self.study.material.name.as_deref().and_then(sv_core::materials::find) {
                    ui.add_space(2.0);
                    let z = |v: Option<f64>, f: &dyn Fn(f64) -> String| {
                        v.map_or(String::new(), |x| format!(" · Z {}", f(x)))
                    };
                    theme::row(ui, "Stiffness", |ui| {
                        ui.label(theme::value_text(format!("{}{}", fmt_modulus(m.youngs), z(m.youngs_z, &fmt_modulus))))
                    });
                    theme::row(ui, "Strength", |ui| {
                        let s = if m.ultimate > m.yield_strength * 1.001 {
                            format!("{:.0} yield / {:.0} MPa", m.yield_strength, m.ultimate)
                        } else {
                            format!("{:.0} MPa", m.yield_strength)
                        };
                        ui.label(theme::value_text(format!("{s}{}", z(m.strength_z, &|x| format!("{x:.0} MPa")))));
                    });
                    theme::row(ui, "Density", |ui| {
                        ui.label(theme::value_text(format!("{:.0} kg/m³", m.density * 1e12)));
                        super::widgets::help(ui, &format!("{} · {}", m.vendor, m.source));
                    });
                }
            }
        }
        if changed {
            self.dirty = true;
            self.cap_screw_tightening();
            self.update_highlight();
        }
        changed
    }

    /// Editable values of a custom material. Returns true on change.
    fn custom_material(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.add_space(4.0);
        let m = &mut self.study.material;
        for (label, v, suffix, speed) in [
            ("Young's modulus", &mut m.youngs, " MPa", 100.0),
            ("Poisson's ratio", &mut m.poisson, "", 0.001),
            ("Yield strength", &mut m.yield_strength, " MPa", 1.0),
            ("Tensile strength", &mut m.ultimate, " MPa", 1.0),
        ] {
            theme::row(ui, label, |ui| {
                let mut x = v.unwrap_or(0.0);
                if ui.add(egui::DragValue::new(&mut x).speed(speed).suffix(suffix)).changed() {
                    *v = Some(x);
                    changed = true;
                }
            });
        }
        theme::row(ui, "Density", |ui| {
            let mut kgm3 = m.density.unwrap_or(0.0) * 1e12;
            if ui.add(egui::DragValue::new(&mut kgm3).speed(5.0).suffix(" kg/m³")).changed() {
                m.density = Some(kgm3 * 1e-12);
                changed = true;
            }
        });
        changed
    }

    /// After a material change, lower tightened screws to what the new material can take
    /// under the washer (a steel screw tightened for aluminium crushes a print).
    fn cap_screw_tightening(&mut self) {
        let Some(model) = &self.model else { return };
        let strength = sv_core::resolve_material(&self.study.material)
            .ok()
            .and_then(|m| m.yield_strength.or(m.ultimate))
            .unwrap_or(100.0);
        for c in &mut self.study.constraints {
            if let sv_core::study::Constraint::Bolt { on, preload: Some(p), grade, washer_diameter, .. } = c
                && let Ok(faces) = sv_core::select_faces(&model.mesh, &model.surface.faces, on)
                && let Ok(hole) = sv_core::bolts::fit_hole(&model.mesh, &faces)
            {
                let wd = washer_diameter.unwrap_or_else(|| sv_core::bolts::default_washer(&hole));
                let safe = sv_core::contact::suggested_preload(
                    2.0 * hole.radius,
                    wd,
                    strength,
                    grade.as_deref().unwrap_or("8.8"),
                );
                *p = p.min((safe / 100.0).round() * 100.0);
            }
        }
    }

    /// Settings of the chosen process: for prints, the slicer settings (printer preset,
    /// nozzle, layers, walls, infill); for castings, the quality. Returns true on change.
    pub(super) fn process_settings(&mut self, ui: &mut egui::Ui) -> bool {
        let kind = self.study.process.as_ref().map_or(ProcessKind::Generic, |p| p.kind);
        match kind {
            ProcessKind::Fdm => self.print_settings(ui),
            ProcessKind::Casting => {
                let p = self.study.process.get_or_insert_with(Default::default);
                let mut dirty = false;
                super::widgets::header_help(
                    ui,
                    "Casting",
                    None,
                    Some("Quality 1 = sound casting; lower values model porosity and defects."),
                );
                theme::row(ui, "Quality", |ui| {
                    dirty |=
                        super::widgets::slider(ui, &mut p.casting_quality, 1.0, 0.3..=1.0, 0.05, |v| format!("{v:.2}"));
                });
                dirty
            }
            _ => false,
        }
    }

    fn print_settings(&mut self, ui: &mut egui::Ui) -> bool {
        use sv_core::printers::{self, PRINTERS};
        use sv_core::process::{INFILL_PATTERNS, infill_pattern};
        let mut dirty = false;
        super::widgets::header_help(
            ui,
            "Print settings",
            None,
            Some(
                "Set these as in your slicer. Walls come from wall loops × line width, top and bottom skins from \
                 layers × layer height; the rest is infill.",
            ),
        );
        let p = self.study.process.get_or_insert_with(Default::default);
        let snapshot = |p: &sv_core::study::ProcessSpec| {
            format!(
                "{:?}",
                (
                    p.nozzle,
                    p.layer_height,
                    p.line_width,
                    p.wall_loops,
                    p.top_layers,
                    p.bottom_layers,
                    p.infill_density,
                    &p.infill_pattern
                )
            )
        };
        let before = snapshot(p);
        // Printer preset.
        let current = p.printer.as_deref().and_then(printers::find);
        let mut preset = None;
        theme::row(ui, "Printer", |ui| {
            let modified = current.is_some_and(|pr| {
                let mut shipped = p.clone();
                shipped.apply_printer(pr);
                snapshot(&shipped) != snapshot(p)
            });
            let label = current.map_or("Custom".to_string(), |pr| {
                if modified { format!("{} (modified)", pr.name) } else { pr.name.to_string() }
            });
            egui::ComboBox::from_id_salt("printer")
                .truncate()
                .selected_text(&label)
                .width(ui.available_width() - 4.0)
                .height(420.0)
                .show_ui(ui, |ui| {
                    ui.set_min_width(240.0);
                    for vendor in printers::vendors() {
                        ui.label(RichText::new(vendor).size(11.5).family(theme::semibold()).color(TEXT_DIM));
                        for pr in PRINTERS.iter().filter(|pr| pr.vendor == vendor) {
                            if ui
                                .selectable_label(current.is_some_and(|c| c.id == pr.id), pr.name)
                                .on_hover_text(pr.source)
                                .clicked()
                            {
                                preset = Some(pr);
                            }
                        }
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, format!("Printer: {label}")));
        });
        if let Some(pr) = preset {
            p.apply_printer(pr);
            dirty = true;
        }
        // Defaults (double-click) are the printer preset's values.
        let base = p.printer.as_deref().and_then(printers::find).or_else(|| printers::find("generic-0.4")).copied();
        let mm = |ui: &mut egui::Ui, v: &mut f64, default: f64, lo: f64, hi: f64| {
            super::widgets::number(ui, v, default, |d| d.range(lo..=hi).speed(0.01).max_decimals(2).suffix(" mm"))
        };
        theme::row(ui, "Nozzle", |ui| {
            let mut d = p.nozzle;
            egui::ComboBox::from_id_salt("nozzle")
                .selected_text(format!("{d:.2} mm"))
                .width(96.0)
                .show_ui(ui, |ui| {
                    for n in [0.2, 0.25, 0.4, 0.5, 0.6, 0.8, 1.0] {
                        ui.selectable_value(&mut d, n, format!("{n:.2} mm"));
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Nozzle"));
            if d != p.nozzle {
                // A new nozzle brings its usual line width.
                p.line_width = (d * 1.05 * 100.0).round() / 100.0;
                p.nozzle = d;
                dirty = true;
            }
        });
        let b = |f: fn(&printers::Printer) -> f64, fallback: f64| base.as_ref().map_or(fallback, f);
        let bu = |f: fn(&printers::Printer) -> u32, fallback: u32| base.as_ref().map_or(fallback, f);
        let lh = b(|p| p.layer_height, 0.2);
        let lw = b(|p| p.line_width, 0.42);
        theme::row(ui, "Layer height", |ui| dirty |= mm(ui, &mut p.layer_height, lh, 0.04, 1.2));
        theme::row(ui, "Line width", |ui| dirty |= mm(ui, &mut p.line_width, lw, 0.1, 2.0));
        let count = |ui: &mut egui::Ui, v: &mut u32, default: u32, max: u32| {
            super::widgets::number(ui, v, default, |d| d.range(0..=max).speed(0.05))
        };
        let (wl, tl, bl) = (bu(|p| p.wall_loops, 2), bu(|p| p.top_layers, 5), bu(|p| p.bottom_layers, 3));
        theme::row(ui, "Wall loops", |ui| dirty |= count(ui, &mut p.wall_loops, wl, 20));
        theme::row(ui, "Top layers", |ui| dirty |= count(ui, &mut p.top_layers, tl, 50));
        theme::row(ui, "Bottom layers", |ui| dirty |= count(ui, &mut p.bottom_layers, bl, 50));
        let infill_default = 100.0 * b(|p| p.infill_density, 0.15);
        theme::row(ui, "Infill", |ui| {
            let mut pct = p.infill_density * 100.0;
            if super::widgets::slider(ui, &mut pct, infill_default, 0.0..=100.0, 1.0, |v| format!("{v:.0} %")) {
                p.infill_density = (pct / 100.0).max(0.01);
                dirty = true;
            }
        });
        theme::row(ui, "Pattern", |ui| {
            let cur = infill_pattern(&p.infill_pattern).map_or(p.infill_pattern.clone(), |ip| ip.name.to_string());
            egui::ComboBox::from_id_salt("pattern")
                .truncate()
                .selected_text(&cur)
                .width(ui.available_width() - 4.0)
                .show_ui(ui, |ui| {
                    for ip in INFILL_PATTERNS {
                        let on = infill_pattern(&p.infill_pattern).is_some_and(|c| c.id == ip.id);
                        if ui.selectable_label(on, ip.name).on_hover_text(ip.note).clicked() {
                            p.infill_pattern = ip.id.to_string();
                            dirty = true;
                        }
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, format!("Pattern: {cur}")));
        });
        theme::row(ui, "Build direction", |ui| {
            let mut d = p.build_direction;
            if theme::segmented(
                ui,
                &mut d,
                &[([1.0, 0.0, 0.0], " X "), ([0.0, 1.0, 0.0], " Y "), ([0.0, 0.0, 1.0], " Z ")],
            ) {
                p.build_direction = d;
                dirty = true;
            }
        });
        if let Some(t) = p.wall_thickness {
            theme::row(ui, "Wall override", |ui| {
                ui.label(theme::value_text(format!("{t:.2} mm")));
                if ui
                    .small_button("Use loops")
                    .on_hover_text("This project sets its walls in millimetres. Use wall loops × line width instead.")
                    .clicked()
                {
                    p.wall_thickness = None;
                    dirty = true;
                }
            });
        }
        theme::row(ui, "Shell", |ui| {
            ui.label(theme::value_text(format!(
                "{:.2} · {:.2} · {:.2} mm",
                p.perimeter_thickness(),
                p.top_skin_thickness(),
                p.bottom_skin_thickness()
            )));
            super::widgets::help(ui, "Wall, top skin and bottom skin thickness used by the model.");
        });
        let _ = before;
        dirty
    }
}

/// Small flat toggle chip.
fn chip(ui: &mut egui::Ui, text: &str, on: bool) -> egui::Response {
    let font = FontId::proportional(12.0);
    let w = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), TEXT).size().x + 14.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::click());
    let (fill, stroke, fg) = if on {
        (theme::ACCENT_DIM, theme::ACCENT, Color32::WHITE)
    } else if resp.hovered() {
        (BG_HOVER, theme::BORDER_STRONG, Color32::WHITE)
    } else {
        (Color32::TRANSPARENT, BORDER, TEXT)
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
    p.rect_stroke(rect, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    p.text(rect.center(), egui::Align2::CENTER_CENTER, text, font, fg);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, text));
    resp
}

/// A grade: vendor, name, strength.
fn material_row(ui: &mut egui::Ui, m: &Material, on: bool, show_vendor: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 23.0), Sense::click());
    paint_row(ui, rect, &resp, on);
    let p = ui.painter();
    let fg = if on { Color32::WHITE } else { TEXT };
    let r = p.text(
        // Clear of the list's scrollbar, which floats over the right edge.
        rect.right_center() - Vec2::new(16.0, 0.0),
        egui::Align2::RIGHT_CENTER,
        format!("{:.0} MPa", m.yield_strength),
        FontId::proportional(11.5),
        if on { Color32::WHITE } else { TEXT_DIM },
    );
    let vendor_w = if show_vendor { 84.0 } else { 4.0 };
    let vclip = Rect::from_min_max(rect.min, egui::pos2(rect.left() + vendor_w, rect.bottom()));
    if show_vendor {
        p.with_clip_rect(vclip).text(
            rect.left_center() + Vec2::new(8.0, 0.0),
            egui::Align2::LEFT_CENTER,
            m.vendor,
            FontId::proportional(11.5),
            if on { Color32::WHITE } else { TEXT_DIM },
        );
    }
    let clip =
        Rect::from_min_max(egui::pos2(rect.left() + vendor_w, rect.top()), egui::pos2(r.left() - 8.0, rect.bottom()));
    p.with_clip_rect(clip).text(
        egui::pos2(rect.left() + vendor_w + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        grade_name(m),
        FontId::proportional(12.0),
        fg,
    );
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem, true, on, m.name));
    resp.on_hover_text(format!("{}\n{} · {}", m.name, m.vendor, m.source))
}

fn paint_row(ui: &egui::Ui, rect: Rect, resp: &egui::Response, on: bool) {
    let p = ui.painter();
    if on {
        p.rect_filled(rect, CornerRadius::ZERO, theme::ACCENT_DIM);
        p.rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height())),
            CornerRadius::ZERO,
            theme::ACCENT_HOVER,
        );
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius::ZERO, BG_HOVER);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every library material lands in a named family; printed filaments are never "Other".
    #[test]
    fn every_material_has_a_family() {
        for m in LIBRARY {
            let f = family(m);
            println!("{:<16} {:<12} {:<38} {}", f, m.vendor, m.id, m.name);
            assert!(FAMILIES.contains(&f), "{} → {f}", m.id);
            if m.process == "fdm" {
                assert_ne!(f, "Other", "{}", m.id);
            }
        }
        let fam = |id: &str| family(LIBRARY.iter().find(|m| m.id == id).unwrap());
        assert_eq!(fam("ti-6al-4v"), "Titanium");
        assert_eq!(fam("ppa-cf"), "PPA-CF");
        assert_eq!(fam("pa6-cf"), "PA-CF");
        assert_eq!(fam("brass-c360"), "Brass");
        assert_eq!(fam("ss-304"), "Stainless steel");
        let asa_cf: Vec<_> = LIBRARY.iter().filter(|m| family(m) == "ASA-CF").map(|m| m.id).collect();
        assert!(asa_cf.contains(&"generic-asa-cf") && asa_cf.contains(&"bambu-asa-cf"), "{asa_cf:?}");
    }
}
