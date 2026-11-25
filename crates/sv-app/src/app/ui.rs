//! Layout and drawing: top bar, model browser, inspector, status bar, viewport.

use super::*;
use crate::theme::{self, ACCENT_HOVER, BG_BAR, BORDER, DANGER, OK, PICK, TEXT, TEXT_DIM, TEXT_FAINT, WARN};
use eframe::egui::{Align2, CornerRadius, FontId, Margin, RichText};

const C_CONSTRAINT: Color32 = Color32::from_rgb(0x4C, 0x9A, 0xE6);
const C_LOAD: Color32 = Color32::from_rgb(0xE6, 0x8A, 0x3C);
const C_GRAVITY: Color32 = Color32::from_rgb(0xB0, 0x86, 0xE0);

fn constraint_name(c: &mut Constraint) -> &mut Option<String> {
    match c {
        Constraint::Fixed { name, .. } | Constraint::Displacement { name, .. } | Constraint::Frictionless { name, .. } => name,
    }
}

fn load_name(l: &mut Load) -> &mut Option<String> {
    match l {
        Load::Force { name, .. } | Load::Traction { name, .. } | Load::Pressure { name, .. } | Load::Gravity { name, .. } => name,
    }
}

fn safety_color(v: f64) -> Color32 {
    if v < 1.0 {
        DANGER
    } else if v < 2.0 {
        WARN
    } else {
        OK
    }
}

impl App {
    // ---------- top bar ----------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // Wordmark: accent square + name.
            let (mark, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
            ui.painter().rect_filled(mark, CornerRadius::ZERO, theme::ACCENT);
            ui.painter().rect_filled(mark.shrink(4.0), CornerRadius::ZERO, BG_BAR);
            ui.add_space(6.0);
            ui.label(RichText::new("StrainVue").strong().size(13.5).color(Color32::WHITE));
            ui.add_space(14.0);

            if theme::tool_button(ui, "Open", false).on_hover_text("Open a study (.svs.toml) or a part (STEP, IGES, BREP, STL, MSH)").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("Studies and parts", &["toml", "step", "stp", "iges", "igs", "brep", "stl", "msh"])
                    .pick_file()
                {
                    self.open_path(&p, &ctx);
                }
            if theme::tool_button(ui, "Save", false).on_hover_text("Save the study").clicked() {
                self.save(false);
            }
            if theme::tool_button(ui, "Save As", false).clicked() {
                self.save(true);
            }
            ui.add_space(6.0);
            ui.painter().vline(ui.cursor().left(), ui.max_rect().y_range().shrink(9.0), Stroke::new(1.0, BORDER));
            ui.add_space(6.0);
            let has_results = self.results.is_some() || self.modal.is_some();
            if ui.add_enabled_ui(has_results, |ui| theme::tool_button(ui, "Export VTU", false)).inner.on_hover_text("Results for ParaView").clicked() {
                self.export_vtu();
            }
            if ui.add_enabled_ui(self.model.is_some(), |ui| theme::tool_button(ui, "Export Image", false)).inner.clicked() {
                self.export_png();
            }
            if theme::tool_button(ui, "Demo", false).on_hover_text("Load the demo cantilever").clicked() {
                self.study = demo_study();
                self.study_path = None;
                self.selected = None;
                self.rebuild_model(&ctx);
            }

            // Centre: workspace switch.
            let centre = ui.max_rect().center().x;
            let seg_w = 150.0;
            let here = ui.cursor().left();
            if centre - seg_w / 2.0 > here {
                ui.add_space(centre - seg_w / 2.0 - here);
            }
            let has = self.results.is_some() || self.modal.is_some();
            let mut mode = self.show_results && has;
            ui.add_enabled_ui(has || !mode, |ui| {
                if theme::segmented(ui, &mut mode, &[(false, "Setup"), (true, "Results")]) {
                    if mode && !has {
                        mode = false;
                    }
                    self.show_results = mode;
                    if mode {
                        self.picking = false;
                        self.selected = None;
                        self.update_highlight();
                    }
                }
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                let label = if self.study.study.analysis == Analysis::Modal { "Solve Modes" } else { "Solve" };
                let can = self.model.is_some() && !self.busy();
                if theme::primary_button(ui, label, can).on_hover_text("Run the analysis (Ctrl+Enter)").clicked() {
                    self.solve(&ctx);
                }
                ui.add_space(10.0);
                let analysis = match self.study.study.analysis {
                    Analysis::Modal => "Modal",
                    _ => "Static stress",
                };
                ui.label(RichText::new(analysis).color(TEXT_DIM).size(12.0));
            });
        });
    }

    // ---------- model browser (left) ----------

    fn browser(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&self.study.study.name).strong().size(13.0).color(Color32::WHITE));
            if self.dirty {
                ui.label(RichText::new("modified").size(10.5).color(TEXT_FAINT));
            }
        });

        theme::section(ui, "Analysis");
        let mut analysis = self.study.study.analysis;
        if theme::segmented(ui, &mut analysis, &[(Analysis::Static, "Static stress"), (Analysis::Modal, "Modal")]) {
            self.study.study.analysis = analysis;
            self.dirty = true;
        }
        if self.study.study.analysis == Analysis::Modal {
            theme::row(ui, "Modes", |ui| {
                self.dirty |= ui.add(egui::DragValue::new(&mut self.study.modal.modes).range(1..=30)).changed();
            });
        }

        theme::section(ui, "Geometry");
        let desc = match &self.study.geometry {
            Geometry::Box { size, .. } => format!("Box {} × {} × {} mm", size[0], size[1], size[2]),
            Geometry::Tube { inner_radius, outer_radius, length, .. } => format!("Tube Ø{}–{} × {} mm", 2.0 * inner_radius, 2.0 * outer_radius, length),
            Geometry::File { path } => path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        };
        theme::row(ui, "Source", |ui| ui.label(RichText::new(desc).color(TEXT)));
        let mut remesh = false;
        if let Geometry::File { .. } = self.study.geometry {
            theme::row(ui, "Element size", |ui| {
                remesh |= ui
                    .add(egui::DragValue::new(&mut self.study.mesh.size).range(0.0..=1e6).speed(0.05).custom_formatter(|v, _| if v == 0.0 { "auto".into() } else { format!("{v:.2} mm") }))
                    .lost_focus();
            });
        }
        if let Geometry::Box { cells, .. } = &mut self.study.geometry {
            theme::row(ui, "Cells", |ui| {
                for c in cells.iter_mut() {
                    remesh |= ui.add(egui::DragValue::new(c).range(1..=400)).lost_focus();
                }
            });
        }
        if let Some(m) = &self.model {
            theme::row(ui, "Mesh", |ui| ui.label(theme::value_text(format!("{} TET10 · {} faces", m.mesh.tets.len(), m.surface.region_names.len()))));
        }
        ui.horizontal(|ui| {
            ui.add_space(108.0);
            if ui.add_enabled(!self.busy(), egui::Button::new("Remesh")).clicked() || remesh {
                self.dirty = true;
                self.rebuild_model(&ctx);
            }
        });

        theme::section(ui, "Material");
        let current = self.study.material.name.clone().unwrap_or_else(|| "custom".into());
        let current_name = sv_core::materials::find(&current).map_or("Custom".to_string(), |m| m.name.to_string());
        egui::ComboBox::from_id_salt("material").selected_text(current_name).width(ui.available_width() - 4.0).show_ui(ui, |ui| {
            let mut last_cat = "";
            for m in sv_core::materials::LIBRARY {
                if m.category != last_cat {
                    last_cat = m.category;
                    ui.label(RichText::new(m.category.to_uppercase()).size(10.0).color(TEXT_FAINT));
                }
                if ui.selectable_label(current == m.id, m.name).clicked() {
                    self.study.material = MaterialSpec { name: Some(m.id.into()), youngs: None, poisson: None, yield_strength: None, ultimate: None, density: None, youngs_z: None, strength_z: None, conductivity: None, expansion: None };
                    let kind = match m.process {
                        "fdm" => ProcessKind::Fdm,
                        "sla" => ProcessKind::Sla,
                        "sls" => ProcessKind::Sls,
                        "casting" => ProcessKind::Casting,
                        _ => ProcessKind::Cnc,
                    };
                    self.study.process.get_or_insert_with(Default::default).kind = kind;
                    self.dirty = true;
                }
            }
            ui.separator();
            if ui.selectable_label(current == "custom", "Custom…").clicked() {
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
                self.dirty = true;
            }
        });
        if self.study.material.name.is_none() {
            let m = &mut self.study.material;
            let mut dirty = false;
            for (label, v, suffix, speed) in [
                ("Young's modulus", &mut m.youngs, " MPa", 100.0),
                ("Poisson's ratio", &mut m.poisson, "", 0.001),
                ("Yield strength", &mut m.yield_strength, " MPa", 1.0),
                ("Density", &mut m.density, " t/mm³", 1e-10),
            ] {
                theme::row(ui, label, |ui| {
                    let mut x = v.unwrap_or(0.0);
                    if ui.add(egui::DragValue::new(&mut x).speed(speed).suffix(suffix)).changed() {
                        *v = Some(x);
                        dirty = true;
                    }
                });
            }
            self.dirty |= dirty;
        } else if let Ok(m) = sv_core::resolve_material(&self.study.material) {
            theme::row(ui, "Stiffness", |ui| {
                let z = m.youngs_z.map_or(String::new(), |z| format!(" / {z:.0} Z"));
                ui.label(theme::value_text(format!("E {:.0}{z} MPa", m.youngs)))
            });
            theme::row(ui, "Strength", |ui| {
                let s = m.yield_strength.map_or("—".to_string(), |v| format!("{v:.0}"));
                let z = m.strength_z.map_or(String::new(), |z| format!(" / {z:.0} Z"));
                ui.label(theme::value_text(format!("{s}{z} MPa")))
            });
        }

        theme::section(ui, "Manufacturing");
        let p = self.study.process.get_or_insert_with(Default::default);
        let mut dirty = false;
        egui::ComboBox::from_id_salt("process").selected_text(p.kind.label()).width(ui.available_width() - 4.0).show_ui(ui, |ui| {
            for k in ProcessKind::ALL {
                dirty |= ui.selectable_value(&mut p.kind, k, k.label()).changed();
            }
        });
        match p.kind {
            ProcessKind::Fdm => {
                theme::row(ui, "Build direction", |ui| {
                    let mut d = p.build_direction;
                    if theme::segmented(ui, &mut d, &[([1.0, 0.0, 0.0], "X"), ([0.0, 1.0, 0.0], "Y"), ([0.0, 0.0, 1.0], "Z")]) {
                        p.build_direction = d;
                        dirty = true;
                    }
                });
                theme::row(ui, "Infill", |ui| {
                    let mut pct = p.infill_density * 100.0;
                    if ui.add(egui::DragValue::new(&mut pct).range(5.0..=100.0).speed(0.5).suffix(" %")).changed() {
                        p.infill_density = pct / 100.0;
                        dirty = true;
                    }
                });
                theme::row(ui, "Wall thickness", |ui| {
                    dirty |= ui.add(egui::DragValue::new(&mut p.wall_thickness).range(0.0..=50.0).speed(0.05).suffix(" mm")).changed();
                });
            }
            ProcessKind::Casting => {
                theme::row(ui, "Casting quality", |ui| {
                    dirty |= ui.add(egui::DragValue::new(&mut p.casting_quality).range(0.3..=1.0).speed(0.01)).changed();
                });
            }
            _ => {}
        }
        self.dirty |= dirty;

        theme::section(ui, "Constraints");
        let mut clicked = None;
        for i in 0..self.study.constraints.len() {
            let item = Item::Constraint(i);
            let info = self.selection_info(item);
            let c = &mut self.study.constraints[i];
            let kind = match c {
                Constraint::Fixed { .. } => "Fixed",
                Constraint::Displacement { .. } => "Displacement",
                Constraint::Frictionless { .. } => "Frictionless",
            };
            let title = constraint_name(c).clone().unwrap_or_else(|| kind.to_string());
            if theme::list_row(ui, self.selected == Some(item), &title, &info, C_CONSTRAINT).clicked() {
                clicked = Some(item);
            }
        }
        if theme::link_button(ui, "+ Add constraint").clicked() {
            self.study.constraints.push(Constraint::Fixed { name: None, on: Selector::Groups(vec![]) });
            clicked = Some(Item::Constraint(self.study.constraints.len() - 1));
            self.dirty = true;
        }

        theme::section(ui, "Loads");
        for i in 0..self.study.loads.len() {
            let item = Item::Load(i);
            let info = self.selection_info(item);
            let l = &mut self.study.loads[i];
            let (kind, color) = match l {
                Load::Force { .. } => ("Force", C_LOAD),
                Load::Traction { .. } => ("Traction", C_LOAD),
                Load::Pressure { .. } => ("Pressure", C_LOAD),
                Load::Gravity { .. } => ("Gravity", C_GRAVITY),
            };
            let title = load_name(l).clone().unwrap_or_else(|| kind.to_string());
            if theme::list_row(ui, self.selected == Some(item), &title, &info, color).clicked() {
                clicked = Some(item);
            }
        }
        if theme::link_button(ui, "+ Add load").clicked() {
            self.study.loads.push(Load::Force { name: None, on: Selector::Groups(vec![]), vector: [0.0, 0.0, -100.0] });
            clicked = Some(Item::Load(self.study.loads.len() - 1));
            self.dirty = true;
        }
        if let Some(item) = clicked {
            self.selected = Some(item);
            self.show_results = false;
            // New, empty items start in face-picking mode.
            self.picking = self.selector_of(item).is_some_and(|s| matches!(s, Selector::Groups(g) if g.is_empty()));
            self.update_highlight();
        }
        ui.add_space(12.0);
    }

    pub(super) fn selection_info(&self, item: Item) -> String {
        let Some(sel) = self.selector_of(item) else { return "whole part".into() };
        let n = self.model.as_ref().and_then(|m| select_faces(&m.mesh, &m.surface.faces, sel).ok()).map(|f| f.len());
        match (sel, n) {
            (Selector::Groups(g), _) if g.is_empty() => "no faces".into(),
            (Selector::Groups(g), _) => format!("{} face{}", g.len(), if g.len() == 1 { "" } else { "s" }),
            (Selector::Group(_), _) => "1 face".into(),
            (Selector::Plane { axis, value }, _) => format!("plane {:?} = {value}", axis).to_lowercase(),
            (Selector::Cylinder { radius, .. }, _) => format!("cylinder r {radius}"),
            (_, Some(n)) => format!("{n} mesh faces"),
            _ => "—".into(),
        }
    }

    // ---------- inspector (right) ----------

    fn inspector(&mut self, ui: &mut egui::Ui) {
        if self.show_results && self.modal.is_some() {
            self.modal_inspector(ui);
        } else if self.show_results && self.results.is_some() {
            self.results_inspector(ui);
        } else if let Some(item) = self.selected {
            self.item_editor(ui, item);
        } else {
            ui.add_space(8.0);
            ui.label(RichText::new("Properties").strong().size(13.0).color(Color32::WHITE));
            ui.add_space(6.0);
            ui.label(RichText::new("Select a constraint or load in the browser to edit it, or add one.").color(TEXT_DIM));
            if let Some(p) = &self.probe {
                theme::section(ui, "Probe");
                ui.label(theme::value_text(p.clone()));
            }
        }
    }

    fn item_editor(&mut self, ui: &mut egui::Ui, item: Item) {
        ui.add_space(8.0);
        let mut delete = false;
        match item {
            Item::Constraint(i) if i < self.study.constraints.len() => {
                ui.label(RichText::new("Constraint").strong().size(13.0).color(Color32::WHITE));
                theme::section(ui, "Definition");
                let c = &mut self.study.constraints[i];
                theme::row(ui, "Name", |ui| {
                    let name = constraint_name(c);
                    let mut text = name.clone().unwrap_or_default();
                    if ui.add(egui::TextEdit::singleline(&mut text).hint_text("unnamed").desired_width(f32::INFINITY)).changed() {
                        *name = (!text.is_empty()).then_some(text);
                        self.dirty = true;
                    }
                });
                let on = match c {
                    Constraint::Fixed { on, .. } | Constraint::Displacement { on, .. } | Constraint::Frictionless { on, .. } => on.clone(),
                };
                let nm = constraint_name(c).clone();
                let mut kind = match c {
                    Constraint::Fixed { .. } => 0,
                    Constraint::Frictionless { .. } => 1,
                    Constraint::Displacement { .. } => 2,
                };
                theme::row(ui, "Type", |ui| {
                    if theme::segmented(ui, &mut kind, &[(0, "Fixed"), (1, "Frictionless"), (2, "Displacement")]) {
                        *c = match kind {
                            0 => Constraint::Fixed { name: nm.clone(), on: on.clone() },
                            1 => Constraint::Frictionless { name: nm.clone(), on: on.clone() },
                            _ => Constraint::Displacement { name: nm.clone(), on: on.clone(), ux: Some(0.0), uy: None, uz: None },
                        };
                        self.dirty = true;
                    }
                });
                if let Constraint::Displacement { ux, uy, uz, .. } = c {
                    for (label, v) in [("ux", ux), ("uy", uy), ("uz", uz)] {
                        theme::row(ui, label, |ui| {
                            let mut on = v.is_some();
                            if ui.checkbox(&mut on, "").changed() {
                                *v = on.then_some(0.0);
                                self.dirty = true;
                            }
                            if let Some(x) = v {
                                self.dirty |= ui.add(egui::DragValue::new(x).speed(0.01).suffix(" mm")).changed();
                            } else {
                                ui.label(RichText::new("free").color(TEXT_FAINT));
                            }
                        });
                    }
                }
                let hint = match c {
                    Constraint::Fixed { .. } => "All displacements zero on the selected faces.",
                    Constraint::Frictionless { .. } => "No motion normal to the selected planar faces; free to slide. Use for symmetry planes.",
                    Constraint::Displacement { .. } => "Prescribed displacement components; unchecked components are free.",
                };
                ui.label(RichText::new(hint).size(11.5).color(TEXT_DIM));
            }
            Item::Load(i) if i < self.study.loads.len() => {
                ui.label(RichText::new("Load").strong().size(13.0).color(Color32::WHITE));
                theme::section(ui, "Definition");
                let l = &mut self.study.loads[i];
                theme::row(ui, "Name", |ui| {
                    let name = load_name(l);
                    let mut text = name.clone().unwrap_or_default();
                    if ui.add(egui::TextEdit::singleline(&mut text).hint_text("unnamed").desired_width(f32::INFINITY)).changed() {
                        *name = (!text.is_empty()).then_some(text);
                        self.dirty = true;
                    }
                });
                let on = match l {
                    Load::Force { on, .. } | Load::Traction { on, .. } | Load::Pressure { on, .. } => on.clone(),
                    Load::Gravity { .. } => Selector::Groups(vec![]),
                };
                let nm = load_name(l).clone();
                let mut kind = match l {
                    Load::Force { .. } | Load::Traction { .. } => 0,
                    Load::Pressure { .. } => 1,
                    Load::Gravity { .. } => 2,
                };
                theme::row(ui, "Type", |ui| {
                    if theme::segmented(ui, &mut kind, &[(0, "Force"), (1, "Pressure"), (2, "Gravity")]) {
                        *l = match kind {
                            0 => Load::Force { name: nm.clone(), on: on.clone(), vector: [0.0, 0.0, -100.0] },
                            1 => Load::Pressure { name: nm.clone(), on: on.clone(), value: 1.0 },
                            _ => Load::Gravity { name: nm.clone(), vector: [0.0, 0.0, -9810.0] },
                        };
                        self.dirty = true;
                    }
                });
                let unit = match l {
                    Load::Force { .. } => " N",
                    Load::Traction { .. } => " MPa",
                    _ => " mm/s²",
                };
                match l {
                    Load::Force { vector, .. } | Load::Traction { vector, .. } | Load::Gravity { vector, .. } => {
                        for (k, axis) in ["X", "Y", "Z"].iter().enumerate() {
                            theme::row(ui, axis, |ui| {
                                self.dirty |= ui.add(egui::DragValue::new(&mut vector[k]).speed(1.0).suffix(unit)).changed();
                            });
                        }
                        let mag = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]).sqrt();
                        theme::row(ui, "Magnitude", |ui| ui.label(theme::value_text(format!("{mag:.3}{unit}"))));
                    }
                    Load::Pressure { value, .. } => {
                        theme::row(ui, "Pressure", |ui| {
                            self.dirty |= ui.add(egui::DragValue::new(value).speed(0.1).suffix(" MPa")).changed();
                        });
                        ui.label(RichText::new("Positive pushes into the surface.").size(11.5).color(TEXT_DIM));
                    }
                }
            }
            _ => {
                self.selected = None;
                return;
            }
        }

        if let Some(sel) = self.selector_of(item).cloned() {
            theme::section(ui, "Faces");
            let info = self.selection_info(item);
            theme::row(ui, "Selection", |ui| ui.label(theme::value_text(info)));
            ui.horizontal(|ui| {
                ui.add_space(108.0);
                let label = if self.picking { "Done" } else { "Select faces" };
                let resp = if self.picking { theme::primary_button(ui, label, true) } else { ui.button(label) };
                if resp.clicked() {
                    self.picking = !self.picking;
                }
                if matches!(sel, Selector::Groups(ref g) if !g.is_empty()) && ui.button("Clear").clicked() {
                    if let Some(s) = self.selector_of_mut(item) {
                        *s = Selector::Groups(vec![]);
                    }
                    self.dirty = true;
                    self.update_highlight();
                }
            });
            if let Selector::Groups(g) = &sel {
                for name in g {
                    ui.horizontal(|ui| {
                        ui.add_space(108.0);
                        ui.label(RichText::new(name).monospace().size(11.0).color(TEXT_DIM));
                    });
                }
            }
        }

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(RichText::new("Delete").color(DANGER)).fill(Color32::TRANSPARENT)).clicked() {
                delete = true;
            }
        });
        if delete {
            match item {
                Item::Constraint(i) => {
                    self.study.constraints.remove(i);
                }
                Item::Load(i) => {
                    self.study.loads.remove(i);
                }
            }
            self.selected = None;
            self.picking = false;
            self.dirty = true;
            self.update_highlight();
        }
    }

    fn results_inspector(&mut self, ui: &mut egui::Ui) {
        let Some(run) = &self.results else { return };
        let s = &run.summary;
        let r = &s.results;
        let mut changed = false;
        ui.add_space(8.0);
        ui.label(RichText::new("Results").strong().size(13.0).color(Color32::WHITE));
        ui.label(RichText::new(format!("{} · {}", s.analysis, s.process.kind.label())).size(11.5).color(TEXT_DIM));

        theme::section(ui, "Display");
        let available: Vec<Field> = Field::ALL.into_iter().filter(|f| f.values(run).is_some()).collect();
        theme::row(ui, "Field", |ui| {
            egui::ComboBox::from_id_salt("field").selected_text(self.field.label()).width(ui.available_width() - 4.0).show_ui(ui, |ui| {
                for f in available {
                    changed |= ui.selectable_value(&mut self.field, f, f.label()).changed();
                }
            });
        });
        theme::row(ui, "Contours", |ui| {
            let mut banded = self.bands > 0;
            if theme::segmented(ui, &mut banded, &[(true, "Banded"), (false, "Smooth")]) {
                self.bands = if banded { 12 } else { 0 };
                changed = true;
            }
        });
        if self.bands > 0 {
            theme::row(ui, "Bands", |ui| changed |= ui.add(egui::DragValue::new(&mut self.bands).range(2..=24)).changed());
        }
        theme::row(ui, "Deformation", |ui| {
            ui.add(egui::DragValue::new(&mut self.deform_mult).range(0.0..=20.0).speed(0.05).suffix(" × auto"));
        });
        theme::row(ui, "Animate", |ui| ui.checkbox(&mut self.animate, ""));

        theme::section(ui, "Load scale");
        theme::row(ui, "Multiplier", |ui| {
            changed |= ui.add(egui::DragValue::new(&mut self.load_scale).range(0.01..=100.0).speed(0.01).suffix(" ×")).changed();
        });
        if let Some(cap) = r.load_capacity_factor {
            theme::row(ui, "First failure", |ui| {
                ui.label(theme::value_text(format!("{cap:.2} × loads")));
                if ui.small_button("Apply").clicked() {
                    self.load_scale = cap;
                    changed = true;
                }
            });
        }

        theme::section(ui, "Summary");
        let k = self.load_scale;
        let loc = |p: [f64; 3]| format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]);
        theme::row(ui, "Max von Mises", |ui| ui.label(theme::value_text(format!("{:.3} MPa", k * r.max_von_mises.value)))).on_hover_text(loc(r.max_von_mises.location));
        theme::row(ui, "Max displacement", |ui| ui.label(theme::value_text(format!("{:.4} mm", k * r.max_displacement.value)))).on_hover_text(loc(r.max_displacement.location));
        if let Some(sf) = &r.min_safety_factor {
            let v = sf.value / k;
            theme::row(ui, "Safety factor", |ui| ui.label(RichText::new(format!("{v:.2}")).monospace().strong().color(safety_color(v))));
        }
        if let Some(il) = &r.min_interlayer_safety {
            let v = il.value / k;
            theme::row(ui, "Interlayer safety", |ui| ui.label(RichText::new(format!("{v:.2}")).monospace().strong().color(safety_color(v))));
        }
        theme::row(ui, "Error estimate", |ui| ui.label(theme::value_text(format!("{:.2} %", 100.0 * r.error_estimate))));
        theme::row(ui, "Equilibrium", |ui| ui.label(theme::value_text(format!("{:.1e}", r.equilibrium_error))));

        theme::section(ui, "Reactions");
        for f in &r.reactions {
            theme::row(ui, &f.name, |ui| ui.label(theme::value_text(format!("{:.1}  {:.1}  {:.1} N", f.force[0], f.force[1], f.force[2]))));
        }

        theme::section(ui, "Solver");
        theme::row(ui, "Mesh", |ui| ui.label(theme::value_text(format!("{} DOF", s.mesh.dofs))));
        theme::row(ui, "Iterations", |ui| ui.label(theme::value_text(format!("{} · {:.2} s", s.solver.iterations, s.timings.total_s()))));
        ui.label(RichText::new(&s.solver.method).size(11.0).color(TEXT_DIM));

        if !s.warnings.is_empty() || !s.process.notes.is_empty() {
            theme::section(ui, "Notes");
            for w in &s.warnings {
                ui.label(RichText::new(w).size(11.5).color(WARN));
            }
            for n in &s.process.notes {
                ui.label(RichText::new(n).size(11.5).color(TEXT_DIM));
            }
        }
        if let Some(p) = &self.probe {
            theme::section(ui, "Probe");
            ui.label(theme::value_text(p.clone()));
        }
        if changed {
            self.upload_results();
        }
    }

    fn modal_inspector(&mut self, ui: &mut egui::Ui) {
        let Some(run) = &self.modal else { return };
        let s = &run.summary;
        let mut pick = None;
        ui.add_space(8.0);
        ui.label(RichText::new("Vibration modes").strong().size(13.0).color(Color32::WHITE));
        ui.label(RichText::new(format!("{:.4} kg · {} DOF", s.total_mass_kg, s.mesh.dofs)).size(11.5).color(TEXT_DIM));
        theme::section(ui, "Natural frequencies");
        for (i, f) in s.frequencies_hz.iter().enumerate() {
            if theme::list_row(ui, self.mode_index == i, &format!("Mode {}", i + 1), &format!("{f:.2} Hz"), theme::ACCENT).clicked() {
                pick = Some(i);
            }
        }
        theme::section(ui, "Display");
        theme::row(ui, "Amplitude", |ui| {
            ui.add(egui::DragValue::new(&mut self.deform_mult).range(0.0..=20.0).speed(0.05).suffix(" × auto"));
        });
        theme::row(ui, "Animate", |ui| ui.checkbox(&mut self.animate, ""));
        theme::section(ui, "Solver");
        theme::row(ui, "LOBPCG", |ui| ui.label(theme::value_text(format!("{} it · {:.2} s", s.solver.iterations, s.solver.assembly_s + s.solver.preconditioner_s + s.solver.solve_s))));
        for w in &s.warnings {
            ui.label(RichText::new(w).size(11.5).color(WARN));
        }
        if let Some(i) = pick {
            self.mode_index = i;
            self.upload_mode();
        }
    }

    // ---------- status bar ----------

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            if let Some((_, label)) = &self.job {
                ui.spinner();
                ui.label(RichText::new(*label).size(11.5).color(TEXT));
            } else {
                let (dot, color) = if self.error.is_some() { ("●", DANGER) } else { ("●", OK) };
                ui.label(RichText::new(dot).size(9.0).color(color));
                ui.label(RichText::new(&self.status).size(11.5).color(TEXT_DIM));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{} threads", rayon_threads())).size(11.0).color(TEXT_FAINT));
                if let Some(m) = &self.model {
                    ui.label(RichText::new(format!("{} nodes · {} elements", m.mesh.nodes.len(), m.mesh.tets.len())).size(11.0).color(TEXT_FAINT));
                }
                ui.label(RichText::new("mm · N · MPa").size(11.0).color(TEXT_FAINT));
            });
        });
    }

    // ---------- viewport ----------

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        let size = ((rect.width() * ppp).round().max(1.0) as u32, (rect.height() * ppp).round().max(1.0) as u32);
        let h = rect.height().max(1.0) as f64;

        // Camera: left-drag orbit (unlimited), right/middle/shift-drag pan, wheel/pinch zoom.
        if response.dragged_by(egui::PointerButton::Primary) && !ui.input(|i| i.modifiers.shift) {
            let d = response.drag_delta();
            self.camera.orbit(d.x as f64 / h * std::f64::consts::PI, d.y as f64 / h * std::f64::consts::PI);
        }
        if response.dragged_by(egui::PointerButton::Secondary)
            || response.dragged_by(egui::PointerButton::Middle)
            || (response.dragged_by(egui::PointerButton::Primary) && ui.input(|i| i.modifiers.shift))
        {
            let d = response.drag_delta();
            self.camera.pan(d.x as f64 / h, d.y as f64 / h);
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y + 100.0 * (i.zoom_delta() - 1.0));
            if scroll != 0.0 {
                self.camera.zoom((-scroll as f64 * 0.002).exp());
            }
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) && self.picking {
            self.picking = false;
        }
        if response.hovered() && ui.input(|i| i.key_pressed(egui::Key::F)) {
            self.fit_view(None);
        }

        // Picking.
        if response.clicked()
            && let (Some(pos), Some(model)) = (response.interact_pointer_pos(), &self.model) {
                let ndc = [2.0 * ((pos.x - rect.left()) / rect.width()) as f64 - 1.0, 1.0 - 2.0 * ((pos.y - rect.top()) / rect.height()) as f64];
                let aspect = rect.width() as f64 / rect.height() as f64;
                let (o, d) = self.camera.ray(ndc, aspect, self.renderer.radius());
                if let Some((tri, _, u, v)) = model.surface.pick(o, d) {
                    let region = model.surface.region_names[model.surface.triangle_region[tri] as usize].clone();
                    if self.picking && self.selected.is_some() {
                        self.toggle_region(region);
                    } else {
                        let t = model.surface.triangles[tri];
                        let w = [1.0 - u - v, u, v];
                        let corner = (0..3).max_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap();
                        let node = model.surface.node[t[corner] as usize] as usize;
                        let p = model.mesh.nodes[node];
                        let mut text = format!("{region}\nnode {node}\nx {:.3}  y {:.3}  z {:.3}", p[0], p[1], p[2]);
                        if let (Some(vals), true) = (&self.field_values, self.show_results) {
                            let label = if self.modal.is_some() { "relative amplitude".to_string() } else { self.field.label().to_string() };
                            text += &format!("\n{label}: {:.5} {}", vals[node], if self.modal.is_some() { "" } else { self.field.unit() });
                        }
                        self.probe = Some(text);
                    }
                }
            }

        // Animation.
        let auto = self.auto_deform();
        let mut deform = if self.show_results { auto * self.deform_mult } else { 0.0 };
        if self.animate && self.show_results {
            self.anim_phase = (self.anim_phase + ui.input(|i| i.stable_dt) as f64 / 1.6).fract();
            let phase = std::f64::consts::TAU * self.anim_phase;
            deform *= if self.modal.is_some() { phase.sin() } else { 0.5 - 0.5 * phase.cos() } as f32;
            ui.ctx().request_repaint();
        }

        self.update_cap();
        let (lo, hi) = self.field_range();
        let (top, bottom) = if self.show_grid { (theme::linear(theme::VIEW_TOP), theme::linear(theme::VIEW_BOTTOM)) } else { (theme::linear(theme::VIEW_FLAT), theme::linear(theme::VIEW_FLAT)) };
        let params = ViewParams {
            camera: self.camera,
            deform_scale: deform,
            color: if self.show_results && self.field_values.is_some() {
                ColorMode::Contour { min: lo as f32, max: hi as f32, bands: self.bands }
            } else {
                ColorMode::Plain
            },
            clip: self.clip_plane(),
            show_edges: self.show_edges,
            background: top,
            background_bottom: bottom,
            show_grid: self.show_grid,
        };
        if self.model.is_some() {
            let view = self.renderer.render(size, &params).clone();
            let device = &self.render_state.device;
            let mut egui_renderer = self.render_state.renderer.write();
            match self.texture {
                Some((_, s)) if s == size => {}
                Some((id, _)) => {
                    egui_renderer.update_egui_texture_from_wgpu_texture(device, &view, wgpu::FilterMode::Linear, id);
                    self.texture = Some((id, size));
                }
                None => {
                    let id = egui_renderer.register_native_texture(device, &view, wgpu::FilterMode::Linear);
                    self.texture = Some((id, size));
                }
            }
            drop(egui_renderer);
            if let Some((id, _)) = self.texture {
                ui.painter().image(id, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            self.triad(ui, rect);
        } else {
            ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(0x26, 0x28, 0x2C));
            let msg = if self.busy() { "Meshing…" } else { "Open a part or study to begin" };
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(14.0), TEXT_DIM);
        }

        if self.show_results && self.field_values.is_some() {
            self.legend(ui, rect, lo, hi);
        }
        self.view_tools(ui, rect);
        if self.picking && self.selected.is_some() {
            self.picking_banner(ui, rect);
        }
        if let Some(e) = self.error.clone() {
            self.error_banner(ui, rect, &e);
        }
        let hint = if self.picking { "Click faces to add or remove · Esc to finish" } else { "Drag to orbit · Right-drag to pan · Scroll to zoom · F to fit · Click to probe" };
        ui.painter().text(rect.center_bottom() + Vec2::new(0.0, -10.0), Align2::CENTER_BOTTOM, hint, FontId::proportional(11.0), Color32::from_white_alpha(110));
    }

    fn fit_view(&mut self, dir: Option<(f64, f64)>) {
        if let Some(m) = &self.model {
            let rot = self.camera.rotation;
            self.camera = Camera::fit(m.surface.center(), m.surface.radius());
            match dir {
                Some((yaw, pitch)) => self.camera.set_view(yaw, pitch),
                None => self.camera.rotation = rot,
            }
        }
    }

    /// Floating view tools (top right of the viewport).
    fn view_tools(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let area = egui::Area::new(egui::Id::unique("view_tools")).fixed_pos(rect.right_top() + Vec2::new(-10.0, 10.0)).pivot(Align2::RIGHT_TOP).order(egui::Order::Foreground);
        area.show(ui.ctx(), |ui| {
            theme::overlay_frame().inner_margin(Margin::same(3)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    if theme::tool_button(ui, "Fit", false).on_hover_text("Fit the part in view (F)").clicked() {
                        self.fit_view(None);
                    }
                    for (label, yaw, pitch) in [("Iso", -135.0, 30.0), ("Front", -90.0, 0.0), ("Top", -90.0, 90.0), ("Right", 0.0, 0.0)] {
                        if theme::tool_button(ui, label, false).clicked() {
                            self.fit_view(Some((yaw, pitch)));
                        }
                    }
                    let (sep, _) = ui.allocate_exact_size(Vec2::new(9.0, 24.0), Sense::hover());
                    ui.painter().vline(sep.center().x, sep.y_range().shrink(4.0), Stroke::new(1.0, theme::BORDER_STRONG));
                    if theme::toggle_button(ui, "Grid", self.show_grid).on_hover_text("Ground grid and studio backdrop (off = free space)").clicked() {
                        self.show_grid = !self.show_grid;
                    }
                    if theme::toggle_button(ui, "Edges", self.show_edges).on_hover_text("Feature edges").clicked() {
                        self.show_edges = !self.show_edges;
                    }
                    if theme::toggle_button(ui, "Section", self.clip_on).on_hover_text("Section cut showing interior stresses").clicked() {
                        self.clip_on = !self.clip_on;
                    }
                });
                if self.clip_on {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        let mut axis = self.clip_axis;
                        if theme::segmented(ui, &mut axis, &[(ClipAxis::X, "X"), (ClipAxis::Y, "Y"), (ClipAxis::Z, "Z")]) {
                            self.clip_axis = axis;
                        }
                        ui.add(egui::Slider::new(&mut self.clip_frac, 0.0..=1.0).show_value(false));
                        if theme::toggle_button(ui, "Flip", self.clip_flip).clicked() {
                            self.clip_flip = !self.clip_flip;
                        }
                    });
                }
            });
        });
    }

    fn picking_banner(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let name = self.selected.map(|i| match i {
            Item::Constraint(k) => self.study.constraints.get(k).and_then(|c| match c {
                Constraint::Fixed { name, .. } | Constraint::Displacement { name, .. } | Constraint::Frictionless { name, .. } => name.clone(),
            }),
            Item::Load(k) => self.study.loads.get(k).and_then(|l| match l {
                Load::Force { name, .. } | Load::Traction { name, .. } | Load::Pressure { name, .. } | Load::Gravity { name, .. } => name.clone(),
            }),
        });
        let what = name.flatten().unwrap_or_else(|| "selection".into());
        egui::Area::new(egui::Id::unique("picking")).fixed_pos(rect.center_top() + Vec2::new(0.0, 10.0)).pivot(Align2::CENTER_TOP).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            egui::Frame::new().fill(Color32::from_rgb(0x3A, 0x2A, 0x14)).stroke(Stroke::new(1.0, PICK)).corner_radius(CornerRadius::same(theme::RADIUS)).inner_margin(Margin::symmetric(10, 5)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Selecting faces for {what}")).color(Color32::WHITE));
                    if theme::tool_button(ui, "Done", false).clicked() {
                        self.picking = false;
                    }
                });
            });
        });
    }

    fn error_banner(&mut self, ui: &mut egui::Ui, rect: Rect, e: &str) {
        egui::Area::new(egui::Id::unique("error")).fixed_pos(rect.center_top() + Vec2::new(0.0, 48.0)).pivot(Align2::CENTER_TOP).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            egui::Frame::new().fill(Color32::from_rgb(0x3A, 0x1C, 0x1A)).stroke(Stroke::new(1.0, DANGER)).corner_radius(CornerRadius::same(theme::RADIUS)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_max_width(rect.width() * 0.6);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(e).color(Color32::WHITE));
                    if theme::tool_button(ui, "Dismiss", false).clicked() {
                        self.error = None;
                    }
                });
            });
        });
    }

    /// Orientation triad, bottom left: world axes projected with the camera rotation.
    fn triad(&self, ui: &egui::Ui, rect: Rect) {
        let origin = rect.left_bottom() + Vec2::new(44.0, -44.0);
        let p = ui.painter();
        let inv = self.camera.rotation.inverse();
        let axes = [(glam::DVec3::X, "X", Color32::from_rgb(0xE5, 0x55, 0x4F)), (glam::DVec3::Y, "Y", Color32::from_rgb(0x5C, 0xC0, 0x6A)), (glam::DVec3::Z, "Z", Color32::from_rgb(0x4C, 0x8D, 0xEB))];
        // Draw back-to-front.
        let mut order: Vec<(f64, usize)> = axes.iter().enumerate().map(|(i, (a, _, _))| ((inv * *a).z, i)).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        p.circle_filled(origin, 30.0, Color32::from_black_alpha(60));
        for (_, i) in order {
            let (a, label, color) = &axes[i];
            let v = inv * *a;
            let tip = origin + Vec2::new(v.x as f32, -v.y as f32) * 24.0;
            p.line_segment([origin, tip], Stroke::new(2.0, *color));
            p.text(origin + Vec2::new(v.x as f32, -v.y as f32) * 31.0, Align2::CENTER_CENTER, *label, FontId::proportional(10.5), *color);
        }
    }

    fn legend(&self, ui: &egui::Ui, rect: Rect, lo: f64, hi: f64) {
        let title = if self.modal.is_some() { format!("Mode {} · relative amplitude", self.mode_index + 1) } else { format!("{} [{}]", self.field.label(), self.field.unit()) };
        let bar_h = (rect.height() * 0.42).clamp(150.0, 320.0);
        let steps = if self.bands == 0 { 64 } else { self.bands as usize };
        let ticks = if self.bands == 0 { 6 } else { self.bands.min(12) as usize };
        let k = if self.modal.is_some() { 1.0 } else { self.load_scale };
        egui::Area::new(egui::Id::unique("legend")).fixed_pos(rect.left_top() + Vec2::new(10.0, 10.0)).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            theme::overlay_frame().inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.label(RichText::new(title).size(11.5).color(TEXT));
                ui.add_space(4.0);
                let (r, _) = ui.allocate_exact_size(Vec2::new(96.0, bar_h), Sense::hover());
                let bar = Rect::from_min_size(r.min + Vec2::new(0.0, 6.0), Vec2::new(14.0, bar_h - 12.0));
                let p = ui.painter();
                for i in 0..steps {
                    let t0 = i as f32 / steps as f32;
                    let t1 = (i + 1) as f32 / steps as f32;
                    let c = turbo(if self.bands == 0 { t0 } else { (t0 + t1) * 0.5 });
                    let band = Rect::from_min_max(Pos2::new(bar.left(), bar.bottom() - t1 * bar.height()), Pos2::new(bar.right(), bar.bottom() - t0 * bar.height()));
                    p.rect_filled(band, 0.0, c);
                }
                for i in 0..=ticks {
                    let t = i as f64 / ticks as f64;
                    let v = k * (lo + t * (hi - lo));
                    let y = bar.bottom() - t as f32 * bar.height();
                    p.hline(bar.right()..=bar.right() + 4.0, y, Stroke::new(1.0, TEXT_DIM));
                    p.text(Pos2::new(bar.right() + 8.0, y), Align2::LEFT_CENTER, fmt_value(v), FontId::monospace(10.5), TEXT);
                }
            });
        });
    }
}

fn rayon_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

fn fmt_value(v: f64) -> String {
    let a = v.abs();
    if a != 0.0 && !(1e-3..1e5).contains(&a) { format!("{v:.3e}") } else { format!("{v:.4}") }
}

/// Same polynomial turbo map as the shader (published coefficients, kept verbatim).
#[allow(clippy::excessive_precision)]
fn turbo(x: f32) -> Color32 {
    let x = x.clamp(0.0, 1.0);
    let v4 = [1.0, x, x * x, x * x * x];
    let v2 = [v4[2] * v4[2], v4[3] * v4[2]];
    let d4 = |c: [f32; 4]| c.iter().zip(v4).map(|(a, b)| a * b).sum::<f32>();
    let d2 = |c: [f32; 2]| c[0] * v2[0] + c[1] * v2[1];
    let r = d4([0.13572138, 4.6153926, -42.66032258, 132.13108234]) + d2([-152.94239396, 59.28637943]);
    let g = d4([0.09140261, 2.19418839, 4.84296658, -14.18503333]) + d2([4.27729857, 2.82956604]);
    let b = d4([0.1066733, 12.64194608, -60.58204836, 110.36276771]) + d2([-89.90310912, 27.34824973]);
    let q = |c: f32| (c.clamp(0.0, 1.0) * 255.0) as u8;
    Color32::from_rgb(q(r), q(g), q(b))
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_job();
        let dropped: Vec<PathBuf> = ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if let Some(p) = dropped.first() {
            let ctx = ui.ctx().clone();
            self.open_path(p, &ctx);
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter)) && self.model.is_some() && !self.busy() {
            let ctx = ui.ctx().clone();
            self.solve(&ctx);
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.save(false);
        }
        let bar = |fill| egui::Frame::new().fill(fill).inner_margin(Margin::symmetric(10, 0));
        egui::Panel::top("top_bar").exact_size(40.0).frame(bar(BG_BAR).stroke(Stroke::new(1.0, BORDER))).show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status_bar").exact_size(24.0).frame(bar(BG_BAR)).show(ui, |ui| self.status_bar(ui));
        let side = egui::Frame::new().fill(theme::BG_APP).inner_margin(Margin::symmetric(12, 0)).stroke(Stroke::new(1.0, BORDER));
        egui::Panel::left("browser").resizable(true).default_size(290.0).size_range(240.0..=420.0).frame(side).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.browser(ui));
        });
        egui::Panel::right("inspector").resizable(true).default_size(300.0).size_range(250.0..=440.0).frame(side).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.inspector(ui));
        });
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        let _ = ACCENT_HOVER;
    }
}
