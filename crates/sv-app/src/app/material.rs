//! Process-first material picker: choose how the part is made, then pick from the
//! materials made that way (searchable, with the key numbers on every row).

use super::App;
use crate::theme::{self, BG_FIELD, BG_HOVER, BORDER, TEXT, TEXT_DIM, TEXT_FAINT};
use eframe::egui::{self, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Vec2};
use sv_core::materials::{LIBRARY, Material};
use sv_core::study::{MaterialSpec, ProcessKind};

/// Processes in the order shown, with short tab labels.
const PROCESSES: [(ProcessKind, &str); 6] = [
    (ProcessKind::Fdm, "FDM print"),
    (ProcessKind::Sla, "Resin"),
    (ProcessKind::Sls, "SLS / MJF"),
    (ProcessKind::Cnc, "Machined"),
    (ProcessKind::Casting, "Cast"),
    (ProcessKind::Injection, "Moulded"),
];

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

impl App {
    /// Process tabs, process settings, then the material list. Returns true on change.
    pub(super) fn material_picker(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let kind = self.study.process.as_ref().map_or(ProcessKind::Generic, |p| p.kind);
        // Process: a wrapping row of choices.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            for (k, label) in PROCESSES {
                if chip(ui, label, kind == k).clicked() && kind != k {
                    self.study.process.get_or_insert_with(Default::default).kind = k;
                    // Keep the material if it is made this way, else take the first one that is.
                    let cur = self.study.material.name.as_deref().and_then(sv_core::materials::find);
                    if cur.is_none_or(|m| !offered(k, m))
                        && let Some(m) = LIBRARY.iter().find(|m| offered(k, m))
                    {
                        self.study.material = spec_for(m);
                    }
                    changed = true;
                }
            }
        });
        ui.add_space(4.0);
        changed |= self.process_settings(ui);

        // Search + list.
        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.material_query)
                .hint_text("Search materials")
                .desired_width(f32::INFINITY),
        );
        let q = self.material_query.to_lowercase();
        let current = self.study.material.name.clone();
        let list: Vec<&Material> = LIBRARY
            .iter()
            .filter(|m| {
                if q.is_empty() { offered(kind, m) } else { m.name.to_lowercase().contains(&q) || m.id.contains(&q) }
            })
            .collect();
        let frame = egui::Frame::new().fill(BG_FIELD).stroke(Stroke::new(1.0, BORDER)).inner_margin(1);
        frame.show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("materials").max_height(196.0).auto_shrink([false, true]).show(
                ui,
                |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for m in &list {
                        let on = current.as_deref() == Some(m.id);
                        if material_row(ui, m, on).clicked() && !on {
                            self.study.material = spec_for(m);
                            self.material_open = false;
                            if !q.is_empty() {
                                self.study.process.get_or_insert_with(Default::default).kind = process_of(m);
                            }
                            changed = true;
                        }
                    }
                    if list.is_empty() {
                        ui.label(RichText::new("  No match").color(TEXT_FAINT));
                    }
                    let custom = current.is_none();
                    if custom_row(ui, custom).clicked() && !custom {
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
                },
            );
        });

        // The chosen material's numbers (editable for custom).
        if self.study.material.name.is_none() {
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
        } else if let Some(m) = self.study.material.name.as_deref().and_then(sv_core::materials::find) {
            ui.add_space(2.0);
            let z = |v: Option<f64>, f: &dyn Fn(f64) -> String| v.map_or(String::new(), |x| format!("  ·  Z {}", f(x)));
            theme::row(ui, "Stiffness", |ui| {
                ui.label(theme::value_text(format!("{}{}", fmt_modulus(m.youngs), z(m.youngs_z, &fmt_modulus))))
            });
            theme::row(ui, "Strength", |ui| {
                let s = if m.ultimate > m.yield_strength * 1.001 {
                    format!("{:.0} yield / {:.0} MPa", m.yield_strength, m.ultimate)
                } else {
                    format!("{:.0} MPa", m.yield_strength)
                };
                ui.label(theme::value_text(format!("{s}{}", z(m.strength_z, &|x| format!("{x:.0} MPa")))))
            });
            theme::row(ui, "Density", |ui| ui.label(theme::value_text(format!("{:.0} kg/m³", m.density * 1e12))));
            ui.label(RichText::new(m.source).size(11.0).color(TEXT_FAINT));
        }
        if changed {
            self.dirty = true;
            self.cap_screw_tightening();
            self.update_highlight();
        }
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

    /// Settings of the chosen process (FDM infill and walls, casting quality).
    fn process_settings(&mut self, ui: &mut egui::Ui) -> bool {
        let p = self.study.process.get_or_insert_with(Default::default);
        let mut dirty = false;
        match p.kind {
            ProcessKind::Fdm => {
                theme::row(ui, "Layers stack", |ui| {
                    let mut d = p.build_direction;
                    if theme::segmented(
                        ui,
                        &mut d,
                        &[([1.0, 0.0, 0.0], "along X"), ([0.0, 1.0, 0.0], "along Y"), ([0.0, 0.0, 1.0], "along Z")],
                    ) {
                        p.build_direction = d;
                        dirty = true;
                    }
                });
                theme::row(ui, "Infill", |ui| {
                    let mut pct = p.infill_density * 100.0;
                    if ui.add(egui::Slider::new(&mut pct, 5.0..=100.0).step_by(5.0).suffix(" %")).changed() {
                        p.infill_density = pct / 100.0;
                        dirty = true;
                    }
                });
                theme::row(ui, "Walls", |ui| {
                    dirty |= ui
                        .add(egui::DragValue::new(&mut p.wall_thickness).range(0.0..=50.0).speed(0.05).suffix(" mm"))
                        .changed();
                });
            }
            ProcessKind::Casting => {
                theme::row(ui, "Quality", |ui| {
                    dirty |= ui
                        .add(egui::Slider::new(&mut p.casting_quality, 0.3..=1.0).step_by(0.05))
                        .on_hover_text("Strength knock-down for porosity and defects (1 = sound casting)")
                        .changed();
                });
            }
            _ => {}
        }
        dirty
    }
}

/// Small flat toggle chip.
fn chip(ui: &mut egui::Ui, text: &str, on: bool) -> egui::Response {
    let font = FontId::proportional(12.5);
    let w = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), TEXT).size().x + 16.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::click());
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

fn material_row(ui: &mut egui::Ui, m: &Material, on: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::click());
    paint_row(ui, rect, &resp, on);
    let p = ui.painter();
    let name = m.name.split(" (").next().unwrap_or(m.name);
    // Strength only on the row (the panel below shows the rest); the name gets the room.
    let detail = format!("{:.0} MPa", m.yield_strength);
    let r = p.text(
        rect.right_center() - Vec2::new(8.0, 0.0),
        egui::Align2::RIGHT_CENTER,
        &detail,
        FontId::monospace(11.5),
        if on { Color32::WHITE } else { TEXT_DIM },
    );
    let clip = Rect::from_min_max(rect.min, egui::pos2(r.left() - 10.0, rect.bottom()));
    ui.painter().with_clip_rect(clip).text(
        rect.left_center() + Vec2::new(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        name,
        FontId::proportional(13.0),
        if on { Color32::WHITE } else { TEXT },
    );
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem, true, on, m.name));
    resp.on_hover_text(format!("{}\n{}", m.name, m.source))
}

fn custom_row(ui: &mut egui::Ui, on: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::click());
    paint_row(ui, rect, &resp, on);
    ui.painter().text(
        rect.left_center() + Vec2::new(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        "Custom material…",
        FontId::proportional(13.0),
        if on { Color32::WHITE } else { theme::ACCENT_HOVER },
    );
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem, true, on, "Custom material"));
    resp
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
