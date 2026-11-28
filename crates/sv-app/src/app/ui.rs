//! Layout and drawing: top bar, model browser, inspector, status bar, viewport.

use super::*;
use crate::theme::{self, ACCENT_HOVER, BG_BAR, BORDER, DANGER, OK, PICK, TEXT, TEXT_DIM, TEXT_FAINT, WARN};
use eframe::egui::{Align2, CornerRadius, FontId, Margin, RichText};
use sv_core::study::ThermalBcSpec as TB;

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
    /// Settings of a heat boundary condition.
    pub(super) fn item_editor(&mut self, ui: &mut egui::Ui, item: Item) {
        let Item::Thermal(i) = item else { return };
        let mut changed = false;
        match &mut self.study.thermal_bcs[i] {
            TB::Temperature { value, .. } => {
                theme::row(ui, "Temperature", |ui| {
                    changed |= widgets::number(ui, value, 60.0, |d| d.speed(0.5).suffix(" °C"))
                });
            }
            TB::Heat { power, .. } => {
                theme::row(ui, "Heat in", |ui| {
                    changed |= widgets::number(ui, power, 5.0, |d| d.speed(0.1).suffix(" W"))
                });
            }
            TB::Convection { h, ambient, .. } => {
                theme::row(ui, "Air film h", |ui| {
                    changed |= widgets::number(ui, h, 10.0, |d| d.speed(0.5).range(0.0..=1e5).suffix(" W/m²K"))
                });
                theme::row(ui, "Air at", |ui| {
                    changed |= widgets::number(ui, ambient, 25.0, |d| d.speed(0.5).suffix(" °C"))
                });
            }
        }
        if changed {
            self.dirty = true;
            self.on_study_changed();
        }
    }

    // ---------- top bar ----------

    /// Restore the model's own displacement/scalars after leaving the load test display.
    pub(super) fn restore_setup_display(&mut self) {
        if let Some(m) = &self.model {
            let n = m.surface.node.len();
            self.renderer.set_displacement(None);
            self.renderer.set_scalar(&vec![0.0; n]);
        }
        if self.display == Display::Results {
            if self.modal.is_some() {
                self.upload_mode();
            } else {
                self.upload_results();
            }
        }
        self.ramp.uploaded = None;
    }

    // ---------- model browser (left) ----------

    // ---------- inspector (right) ----------

    pub(super) fn results_inspector(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        if self.thermal.is_some() {
            self.thermal_section(ui);
        }
        if self.buckling.is_some() {
            changed |= self.buckling_section(ui);
        }
        if self.modal.is_some() {
            return self.modal_inspector(ui);
        }
        let Some(run) = &self.results else { return };
        let s = &run.summary;
        let r = &s.results;
        // The answer first: does it hold?
        if self.thermal.is_none() {
            let study = self.study.clone();
            match r.load_capacity_factor {
                Some(f) if !f.is_finite() || f > 1e6 => breaking::verdict(
                    ui,
                    WARN,
                    "NOTHING CARRIES LOAD",
                    "The part feels no load",
                    "The loads go straight into the supports (a load on a held face) or there is no load. Move the load to a free face.",
                ),
                Some(f) => {
                    let f = f / self.load_scale;
                    let (word, color) = if f >= 2.0 {
                        ("HOLDS", OK)
                    } else if f >= 1.0 {
                        ("HOLDS, LOW MARGIN", WARN)
                    } else {
                        ("FAILS", DANGER)
                    };
                    let why = if f >= 1.0 {
                        format!("First damage at {} these loads.", breaking::fmt_factor(&study, f))
                    } else {
                        format!("Overloaded: it only takes {} these loads.", breaking::fmt_factor(&study, f))
                    };
                    breaking::verdict(
                        ui,
                        color,
                        word,
                        &format!("Uses {:.0} % of its strength", 100.0 / f.max(1e-9)),
                        &why,
                    );
                }
                None => breaking::verdict(ui, TEXT_DIM, "NO STRENGTH DATA", "Set a material with a strength", ""),
            }
            for w in &s.warnings {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("⚠ {w}")).size(12.0).color(WARN));
            }
            ui.add_space(6.0);
            let can = self.study.study.analysis == Analysis::Static && !self.ramp.running();
            if theme::primary_button(ui, "Run the breaking test", can)
                .on_hover_text("Raise the loads together until it breaks, live")
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.start_breaking_test(&ctx);
                return;
            }
        }
        let Some(run) = &self.results else { return };
        let s = run.summary.clone();
        let r = &s.results;
        let k = self.load_scale;
        let mut available: Vec<Field> = Field::ALL.into_iter().filter(|f| f.values(run).is_some()).collect();
        if self.thermal.is_some() {
            available.insert(0, Field::Temperature);
        }
        theme::section(ui, "Show");
        let everyday =
            [(Field::StrengthUsed, "Strength used"), (Field::VonMises, "Stress"), (Field::Displacement, "Deflection")];
        let mut f = self.field;
        if self.thermal.is_some() {
            if theme::segmented(ui, &mut f, &[(Field::Temperature, "Temperature"), (Field::VonMises, "Stress")]) {
                self.field = f;
                self.buckling_view = None;
                changed = true;
            }
        } else if theme::segmented(ui, &mut f, &everyday) {
            self.field = f;
            self.buckling_view = None;
            changed = true;
        }
        theme::row(ui, "Exaggerate", |ui| {
            let mut m = self.deform_mult as f64;
            if widgets::slider(ui, &mut m, 1.0, 0.0..=5.0, 0.1, |v| format!("{v:.1}×")) {
                self.deform_mult = m as f32;
            }
        });
        theme::row(ui, "Animate", |ui| ui.checkbox(&mut self.animate, ""));

        theme::section(ui, "Numbers");
        theme::row(ui, "Max stress", |ui| ui.label(theme::value_text(format!("{:.1} MPa", k * r.max_von_mises.value))))
            .on_hover_text("Highest von Mises stress");
        theme::row(ui, "Max deflection", |ui| {
            ui.label(theme::value_text(format!("{:.3} mm", k * r.max_displacement.value)))
        });
        if let Some(sf) = &r.min_safety_factor {
            let v = sf.value / k;
            theme::row(ui, "Safety factor", |ui| {
                ui.label(RichText::new(format!("{v:.2}")).family(theme::semibold()).color(safety_color(v)))
            });
        }
        if let Some(il) = &r.min_interlayer_safety {
            let v = il.value / k;
            theme::row(ui, "Layer safety", |ui| {
                ui.label(RichText::new(format!("{v:.2}")).family(theme::semibold()).color(safety_color(v)))
            })
            .on_hover_text("Safety against the printed layers separating");
        }
        if let Some(p) = &self.probe {
            theme::section(ui, "Probe");
            ui.label(theme::value_text(p.clone()));
        }

        widgets::disclosure(ui, "results_display", "Display options", |ui| {
            theme::row(ui, "Field", |ui| {
                egui::ComboBox::from_id_salt("field")
                    .truncate()
                    .selected_text(self.field.label())
                    .width(ui.available_width() - 4.0)
                    .show_ui(ui, |ui| {
                        for f in available {
                            if ui.selectable_value(&mut self.field, f, f.label()).changed() {
                                self.buckling_view = None;
                                changed = true;
                            }
                        }
                    })
                    .response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Field"));
            });
            theme::row(ui, "Contours", |ui| {
                let mut banded = self.bands > 0;
                if theme::segmented(ui, &mut banded, &[(true, "Banded"), (false, "Smooth")]) {
                    self.bands = if banded { 12 } else { 0 };
                    changed = true;
                }
            });
            if self.bands > 0 {
                theme::row(ui, "Bands", |ui| changed |= widgets::number(ui, &mut self.bands, 12, |d| d.range(2..=24)));
            }
        });
        if self.thermal.is_none() {
            widgets::disclosure(ui, "results_scale", "Load scale", |ui| {
                theme::row(ui, "Loads ×", |ui| {
                    changed |= widgets::number(ui, &mut self.load_scale, 1.0, |d| {
                        d.range(0.01..=100.0).speed(0.01).suffix(" ×")
                    });
                    widgets::help(
                        ui,
                        "The analysis is linear: results scale exactly with the loads, no new solve needed.",
                    );
                    if self.load_scale != 1.0 && ui.small_button("Reset").clicked() {
                        self.load_scale = 1.0;
                        changed = true;
                    }
                });
                if let Some(cap) = r.load_capacity_factor
                    && cap.is_finite()
                {
                    theme::row(ui, "First damage", |ui| {
                        ui.label(theme::value_text(format!("{cap:.2} ×")));
                        if ui.small_button("Show").clicked() {
                            self.load_scale = cap;
                            changed = true;
                        }
                    });
                }
            });
        }
        let names = self.reaction_names();
        widgets::disclosure(ui, "results_details", "Details", |ui| {
            theme::row(ui, "Analysis", |ui| {
                ui.label(RichText::new(format!("{} · {}", s.analysis, s.process.kind.label())).size(12.0).color(TEXT))
            });
            theme::row(ui, "Error estimate", |ui| {
                ui.label(theme::value_text(format!("{:.2} %", 100.0 * r.error_estimate)))
            })
            .on_hover_text("Zienkiewicz–Zhu estimate of the stress error: refine the mesh if it is high");
            theme::row(ui, "Equilibrium", |ui| ui.label(theme::value_text(format!("{:.1e}", r.equilibrium_error))))
                .on_hover_text("How well reactions balance the loads (0 is perfect)");
            ui.label(RichText::new("Reaction forces (N)").size(12.0).color(TEXT_DIM));
            for (i, f) in r.reactions.iter().enumerate() {
                let name = names.get(i).cloned().unwrap_or_else(|| f.name.clone());
                theme::row(ui, &name, |ui| {
                    ui.label(theme::value_text(format!("{:.1}  {:.1}  {:.1}", f.force[0], f.force[1], f.force[2])))
                });
            }
            theme::row(ui, "Mesh", |ui| ui.label(theme::value_text(format!("{} DOF", s.mesh.dofs))));
            theme::row(ui, "Solve", |ui| {
                ui.label(theme::value_text(format!("{} it · {:.2} s", s.solver.iterations, s.timings.total_s())))
            });
            ui.label(RichText::new(&s.solver.method).size(11.0).color(TEXT_DIM));
            for n in &s.process.notes {
                ui.label(RichText::new(n).size(11.5).color(TEXT_DIM));
            }
        });
        if changed {
            self.upload_results();
        }
    }

    /// Printed infill to draw on the section cut (FDM parts with infill below 100 %).
    pub(super) fn section_infill(&self) -> Option<sv_render::Infill> {
        self.infill_key()?;
        let p = self.study.process.as_ref()?;
        let d = p.build_direction;
        let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-12);
        Some(sv_render::Infill {
            pattern: sv_render::InfillPattern::from_name(&p.infill_pattern),
            spacing: sv_core::process::infill_cell(&p.infill_pattern, p.infill_density, p.line_width),
            line_width: p.line_width,
            axis: d.map(|v| v / l),
            layer_height: p.layer_height,
        })
    }

    /// Display names of the supports, in the order the solver reports their reactions.
    fn reaction_names(&self) -> Vec<String> {
        (0..self.study.constraints.len()).map(|i| self.item_summary(Item::Constraint(i)).0).collect()
    }

    fn thermal_section(&mut self, ui: &mut egui::Ui) {
        let Some((t, _)) = &self.thermal else { return };
        breaking::verdict(
            ui,
            super::menu::analysis_color(Analysis::Thermal),
            "HOTTEST POINT",
            &format!("{:.1} °C", t.max_temperature.value),
            "Once everything has warmed up and settled (steady state). Coolest point below; the colours show where the heat flows.",
        );
        ui.label(
            RichText::new(format!("steady state · {} iterations · {:.2} s", t.iterations, t.solve_s))
                .size(11.5)
                .color(TEXT_DIM),
        );
        theme::section(ui, "Temperatures");
        theme::row(ui, "Hottest", |ui| {
            ui.label(
                RichText::new(format!("{:.2} °C", t.max_temperature.value))
                    .family(theme::semibold())
                    .color(Color32::from_rgb(0xF0, 0x7A, 0x4A)),
            )
        });
        theme::row(ui, "Coolest", |ui| {
            ui.label(
                RichText::new(format!("{:.2} °C", t.min_temperature.value)).color(Color32::from_rgb(0x6A, 0xA8, 0xF0)),
            )
        });
        theme::section(ui, "Heat flow");
        for h in &t.heat_flows {
            theme::row(ui, &h.name, |ui| ui.label(theme::value_text(format!("{:+.3} W", h.watts))));
        }
        theme::row(ui, "Balance error", |ui| ui.label(theme::value_text(format!("{:.1e}", t.heat_balance_error))));
        for w in &t.warnings {
            ui.label(RichText::new(w).size(11.5).color(WARN));
        }
        if self.results.is_some() && self.field != Field::Temperature && ui.button("Show temperature").clicked() {
            self.field = Field::Temperature;
            self.upload_results();
        }
    }

    /// Buckling factors with buttons to view each mode; returns true if the display changed.
    fn buckling_section(&mut self, ui: &mut egui::Ui) -> bool {
        let Some((factors, _)) = self.buckling.clone() else {
            return false;
        };
        let mut changed = false;
        let study = self.study.clone();
        match factors.first() {
            Some(&f) => {
                let (word, color) = if f < 1.0 {
                    ("BUCKLES UNDER THESE LOADS", DANGER)
                } else if f < 3.0 {
                    ("BUCKLES WITH LITTLE MARGIN", WARN)
                } else {
                    ("STAYS STRAIGHT", OK)
                };
                breaking::verdict(
                    ui,
                    color,
                    word,
                    &format!("Buckles at {}", breaking::fmt_factor(&study, f)),
                    "Pushed hard enough, a slender part suddenly bows sideways, often long before the material itself breaks. This is the load at which that happens: aim for 3× your loads or more.",
                );
            }
            None => breaking::verdict(
                ui,
                OK,
                "NO BUCKLING",
                "Nothing is pushed hard enough to buckle",
                "Buckling needs compression: a load pushing along a slender part. These loads only bend or pull it.",
            ),
        }
        theme::section(ui, "Ways it can buckle");
        if factors.is_empty() {
            ui.label(RichText::new("No buckling under these loads (nothing is compressed enough).").color(TEXT_DIM));
        }
        for (i, f) in factors.iter().enumerate() {
            let color = if *f < 1.0 {
                DANGER
            } else if *f < 3.0 {
                WARN
            } else {
                OK
            };
            if theme::list_row(
                ui,
                self.buckling_view == Some(i),
                &format!("Mode {}", i + 1),
                &breaking::fmt_factor(&study, *f),
                color,
            )
            .clicked()
            {
                self.buckling_view = Some(i);
                changed = true;
            }
        }
        if self.buckling_view.is_some() && ui.button("Show static stresses").clicked() {
            self.buckling_view = None;
            changed = true;
        }
        changed
    }

    fn modal_inspector(&mut self, ui: &mut egui::Ui) {
        let Some(run) = &self.modal else { return };
        let s = &run.summary;
        let mut pick = None;
        if let Some(f0) = s.frequencies_hz.first() {
            breaking::verdict(
                ui,
                super::menu::analysis_color(Analysis::Modal),
                "LOWEST NATURAL FREQUENCY",
                &format!("{f0:.0} Hz  ·  {:.0} rpm", f0 * 60.0),
                "Every part rings at certain frequencies. A motor, fan or pump running near one makes it shake hard and can crack it: keep running speeds well below the lowest. Click a mode to see how it moves.",
            );
        }
        ui.label(RichText::new(format!("{:.1} g · {} DOF", 1000.0 * s.total_mass_kg, s.mesh.dofs)).size(11.5).color(TEXT_DIM));
        theme::section(ui, "Natural frequencies");
        for (i, f) in s.frequencies_hz.iter().enumerate() {
            if theme::list_row(
                ui,
                self.mode_index == i,
                &format!("Mode {}", i + 1),
                &format!("{f:.2} Hz"),
                theme::ACCENT,
            )
            .clicked()
            {
                pick = Some(i);
            }
        }
        theme::section(ui, "Display");
        theme::row(ui, "Amplitude", |ui| {
            widgets::number(ui, &mut self.deform_mult, 1.0, |d| d.range(0.0..=20.0).speed(0.05).suffix(" × auto"));
        });
        theme::row(ui, "Animate", |ui| ui.checkbox(&mut self.animate, ""));
        theme::section(ui, "Solver");
        theme::row(ui, "LOBPCG", |ui| {
            ui.label(theme::value_text(format!(
                "{} it · {:.2} s",
                s.solver.iterations,
                s.solver.assembly_s + s.solver.preconditioner_s + s.solver.solve_s
            )))
        });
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
                    ui.label(
                        RichText::new(format!("{} nodes · {} elements", m.mesh.nodes.len(), m.mesh.tets.len()))
                            .size(11.0)
                            .color(TEXT_FAINT),
                    );
                }
                ui.label(RichText::new("mm · N · MPa").size(11.0).color(TEXT_FAINT));
            });
        });
    }

    // ---------- viewport ----------

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        self.view_rect = Some(rect);
        self.camera.ortho = self.ortho;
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
            self.update_highlight();
        }

        let setup = self.display == Display::Setup;
        // Hover: show what a click would act on.
        let picks_faces = setup
            && match self.tool {
                Tool::Setup => true,
                Tool::Place => self.lay_flat,
                Tool::Material | Tool::Measure | Tool::Check | Tool::Break => false,
            };
        let hover = if response.hovered() && !response.dragged() && picks_faces {
            ui.input(|i| i.pointer.hover_pos()).and_then(|pos| self.pick_region(rect, pos).map(|r| r.0))
        } else {
            None
        };
        if hover != self.hover {
            self.hover = hover;
        }
        // Measure: faces, edges, corners and holes under the pointer.
        if self.tool == Tool::Measure && setup {
            self.ensure_measure_geo();
            let mh = if response.hovered() && !response.dragged() {
                ui.input(|i| i.pointer.hover_pos()).and_then(|pos| self.measure_pick_at(rect, pos))
            } else {
                None
            };
            if mh != self.measure_hover {
                self.measure_hover = mh;
            }
            if mh.is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        } else {
            self.measure_hover = None;
        }
        if self.hover.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.picking = false;
            self.lay_flat = false;
            self.face_sel.clear();
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let shift = ui.input(|i| i.modifiers.shift);
            if self.tool == Tool::Measure && setup {
                match self.measure_pick_at(rect, pos) {
                    Some(p) => self.measure_click(p),
                    None => self.measure_picks.clear(),
                }
            } else {
            match self.pick_region(rect, pos) {
                None => {
                    // Empty space: clear the selection.
                    self.face_sel.clear();
                    self.picking = false;
                    if setup && self.tool == Tool::Setup {
                        self.selected = None;
                    }
                    self.probe = None;
                }
                Some((region, _)) if self.tool == Tool::Place => {
                    if self.lay_flat {
                        self.lay_flat_click(&region);
                    }
                }
                Some((region, node)) if setup && self.split_draft.is_some() => self.split_click(&region, node),
                Some((region, _)) if setup => self.setup_click(region, pos, shift),
                Some((region, node)) => {
                    let p = self.model.as_ref().map(|m| m.mesh.nodes[node]).unwrap_or_default();
                    let mut text = format!("{region}\nx {:.3}  y {:.3}  z {:.3}", p[0], p[1], p[2]);
                    if let (Some(vals), true) = (&self.field_values, self.display == Display::Results) {
                        let label = if self.modal.is_some() {
                            "relative amplitude".to_string()
                        } else {
                            self.field.label().to_string()
                        };
                        text += &format!(
                            "\n{label}: {:.5} {}",
                            vals[node],
                            if self.modal.is_some() { "" } else { self.field.unit() }
                        );
                    }
                    self.probe = Some(text);
                }
            }
            }
        }

        // Animation.
        let auto = self.auto_deform();
        let mut deform = if self.show_results { auto * self.deform_mult } else { 0.0 };
        if self.display == Display::Breaking {
            deform = self.ramp.deform_scale;
        }
        if self.animate && self.show_results {
            self.anim_phase = (self.anim_phase + ui.input(|i| i.stable_dt) as f64 / 1.6).fract();
            let phase = std::f64::consts::TAU * self.anim_phase;
            deform *= if self.modal.is_some() { phase.sin() } else { 0.5 - 0.5 * phase.cos() } as f32;
            ui.ctx().request_repaint();
        }
        // Rebuild the annotations whenever anything they show has changed.
        let key = self.scene_fingerprint();
        if key != self.scene_key {
            self.scene_key = key;
            self.update_highlight();
        }
        if self.display == Display::Breaking {
            let dt = ui.input(|i| i.stable_dt) as f64;
            self.ramp_frame(dt);
            if self.ramp.playing || self.ramp.running() || (self.ramp.show - self.ramp.last()).abs() > 1e-9 {
                ui.ctx().request_repaint();
            }
        }
        self.update_cap();
        let (lo, hi) = self.field_range();
        let (top, bottom) = if self.show_grid {
            (theme::linear(theme::VIEW_TOP), theme::linear(theme::VIEW_BOTTOM))
        } else {
            (theme::linear(theme::VIEW_FLAT), theme::linear(theme::VIEW_FLAT))
        };
        let params = ViewParams {
            camera: self.camera,
            deform_scale: deform,
            color: if self.display == Display::Breaking && !self.ramp.steps.is_empty() {
                ColorMode::Contour { min: 0.0, max: 1.0, bands: 10 }
            } else if self.show_results && self.field_values.is_some() {
                ColorMode::Contour { min: lo as f32, max: hi as f32, bands: self.bands }
            } else {
                ColorMode::Plain
            },
            clip: self.clip_plane(),
            show_edges: self.show_edges,
            background: top,
            background_bottom: bottom,
            show_grid: self.show_grid,
            hardware: self.hardware,
            layers: self
                .study
                .process
                .as_ref()
                .filter(|p| p.kind == ProcessKind::Fdm && self.display == Display::Setup)
                .map(|p| {
                    let d = p.build_direction;
                    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-12);
                    (d.map(|v| v / l), p.layer_height.max(0.01))
                }),
            infill: self.section_infill(),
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
            if self.tool != Tool::Measure {
                self.draw_labels(ui, rect);
            }
            if self.tool == Tool::Measure {
                self.measure_overlay(ui, rect);
            }
        } else {
            ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(0x22, 0x24, 0x28));
            if self.busy() {
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "Meshing the part…",
                    FontId::proportional(14.0),
                    TEXT_DIM,
                );
            } else {
                self.import_prompt(ui, rect);
            }
        }

        if self.display == Display::Breaking {
            self.ramp_overlay(ui, rect);
            self.ramp_timeline(ui, rect);
        } else if self.show_results && self.field_values.is_some() {
            self.legend(ui, rect, lo, hi);
        }
        if self.model.is_some() {
            self.view_tools(ui, rect);
        }
        if self.lay_flat && self.tool == Tool::Place {
            self.banner(ui, rect, "Click the face that should sit on the floor", "Cancel", |app| app.lay_flat = false);
        }
        if (picks_faces || (self.tool == Tool::Measure && setup)) && response.hovered() {
            self.hover_tag(ui, rect);
        }
        if let Some(e) = self.error.clone() {
            self.error_banner(ui, rect, &e);
        }
        let hint = match self.tool {
            _ if self.model.is_none() => "",
            _ => "",
        };
        ui.painter().text(
            rect.center_bottom() + Vec2::new(0.0, -10.0),
            Align2::CENTER_BOTTOM,
            hint,
            FontId::proportional(11.0),
            Color32::from_white_alpha(110),
        );
    }

    /// The face region (and nearest node) under a screen position.
    pub(super) fn pick_region(&self, rect: Rect, pos: Pos2) -> Option<(String, usize)> {
        let model = self.model.as_ref()?;
        let ndc = [
            2.0 * ((pos.x - rect.left()) / rect.width()) as f64 - 1.0,
            1.0 - 2.0 * ((pos.y - rect.top()) / rect.height()) as f64,
        ];
        let (o, d) = self.camera.ray(ndc, rect.width() as f64 / rect.height() as f64, self.renderer.radius());
        let (tri, _, u, v) = model.surface.pick(o, d)?;
        let t = model.surface.triangles[tri];
        let w = [1.0 - u - v, u, v];
        let corner = (0..3).max_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap_or(0);
        let node = model.surface.node[t[corner] as usize] as usize;
        Some((model.surface.region_names[model.surface.triangle_region[tri] as usize].clone(), node))
    }


    /// What a click would do, next to the pointer.
    fn hover_tag(&self, ui: &egui::Ui, rect: Rect) {
        if self.tool == Tool::Measure {
            return self.measure_hover_tag(ui, rect);
        }
        let (Some(region), Some(pos)) = (&self.hover, ui.input(|i| i.pointer.hover_pos())) else { return };
        let hole = self.model.as_ref().and_then(|m| m.holes.iter().find(|h| h.groups.contains(region)));
        let what = match hole {
            Some(h) => format!("Hole Ø{:.1}", 2.0 * h.hole.radius),
            None => "Face".to_string(),
        };
        let text = match self.tool {
            _ if self.split_draft.is_some() => {
                if self.split_draft.as_ref().is_some_and(|d| &d.face == region) {
                    "Centre here".to_string()
                } else {
                    what
                }
            }
            Tool::Place | Tool::Material | Tool::Measure => what,
            _ => {
                let groups = hole.map_or_else(|| vec![region.clone()], |h| h.groups.clone());
                let uses = |sel: Option<&Selector>| matches!(sel, Some(Selector::Groups(v)) if v.contains(region));
                let used = (0..self.study.constraints.len())
                    .map(Item::Constraint)
                    .chain((0..self.study.loads.len()).map(Item::Load))
                    .find(|&i| uses(self.selector_of(i)));
                if let Some(item) = self.selected.filter(|&i| self.item_exists(i)) {
                    let mine = matches!(self.selector_of(item), Some(Selector::Groups(v)) if v.contains(region));
                    let name = self.item_summary(item).0;
                    if mine { format!("{what}  − {name}") } else { format!("{what}  + {name}") }
                } else if !self.face_sel.is_empty() {
                    if groups.iter().all(|g| self.face_sel.contains(g)) {
                        format!("{what}  −")
                    } else {
                        format!("{what}  +")
                    }
                } else if let Some(item) = used {
                    format!("{what} · {}", self.item_summary(item).0)
                } else {
                    what
                }
            }
        };
        let painter = ui.painter().with_clip_rect(rect);
        let galley = painter.layout_no_wrap(text, FontId::proportional(12.0), Color32::WHITE);
        let tag = Rect::from_min_size(pos + Vec2::new(16.0, 14.0), galley.size() + Vec2::new(12.0, 6.0));
        let tag = tag.translate(Vec2::new((rect.right() - 4.0 - tag.right()).min(0.0), 0.0));
        painter.rect_filled(tag, CornerRadius::same(3), Color32::from_rgba_unmultiplied(0x10, 0x11, 0x13, 225));
        painter.galley(tag.min + Vec2::new(6.0, 3.0), galley, Color32::WHITE);
    }

    /// A notice across the top of the view with one button.
    pub(super) fn banner(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        text: &str,
        button: &str,
        on_click: impl FnOnce(&mut App),
    ) {
        let mut clicked = false;
        // Bottom centre, just above the hints: clear of the view tools along the top.
        egui::Area::new(egui::Id::unique("view_banner"))
            .fixed_pos(rect.center_bottom() + Vec2::new(0.0, -34.0))
            .pivot(Align2::CENTER_BOTTOM)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x3A, 0x2A, 0x14))
                    .stroke(Stroke::new(1.0, PICK))
                    .corner_radius(CornerRadius::same(theme::RADIUS))
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(text).color(Color32::WHITE));
                            clicked = theme::tool_button(ui, button, false).clicked();
                        });
                    });
            });
        if clicked {
            on_click(self);
        }
    }

    /// A click on the part while setting up.
    pub(super) fn setup_click(&mut self, region: String, pos: Pos2, shift: bool) {
        let hole = self
            .model
            .as_ref()
            .and_then(|m| m.holes.iter().find(|h| h.groups.contains(&region)).map(|h| h.groups.clone()));
        let groups = hole.clone().unwrap_or_else(|| vec![region.clone()]);
        // A support or load is selected: clicks add or remove its faces (a hole as a
        // whole). A face that belongs to another support or load selects that one instead;
        // ⇧-click adds it to the selected one as well (shared faces).
        if let Some(item) = self.selected.filter(|&i| self.item_exists(i)) {
            let owner = (0..self.study.constraints.len())
                .map(Item::Constraint)
                .chain((0..self.study.loads.len()).map(Item::Load))
                .chain((0..self.study.thermal_bcs.len()).map(Item::Thermal))
                .find(|&i| matches!(self.selector_of(i), Some(Selector::Groups(v)) if v.contains(&region)));
            if let Some(other) = owner.filter(|&o| o != item)
                && !shift
            {
                self.selected = Some(other);
                return;
            }
            if let Some(h) = hole {
                // A hole goes in or out as a whole.
                let item = self.selected.unwrap();
                if let Some(Selector::Groups(v)) = self.selector_of_mut(item) {
                    if h.iter().all(|g| v.contains(g)) {
                        v.retain(|g| !h.contains(g));
                    } else {
                        for g in h {
                            if !v.contains(&g) {
                                v.push(g);
                            }
                        }
                    }
                }
                self.dirty = true;
                self.on_study_changed();
            } else {
                self.toggle_region(region);
            }
            return;
        }
        // A selection is being built: clicks add and remove faces (a hole as a whole).
        if !self.face_sel.is_empty() {
            if groups.iter().all(|g| self.face_sel.contains(g)) {
                self.face_sel.retain(|g| !groups.contains(g));
            } else {
                for g in groups {
                    if !self.face_sel.contains(&g) {
                        self.face_sel.push(g);
                    }
                }
            }
            self.selected = None;
            return;
        }
        // A face already used: select what uses it.
        let uses = |sel: Option<&Selector>| matches!(sel, Some(Selector::Groups(v)) if v.contains(&region));
        let used = (0..self.study.constraints.len())
            .map(Item::Constraint)
            .chain((0..self.study.loads.len()).map(Item::Load))
            .chain((0..self.study.thermal_bcs.len()).map(Item::Thermal))
            .find(|&i| uses(self.selector_of(i)));
        if let Some(item) = used
            && self.selected != Some(item)
        {
            self.selected = Some(item);
            self.face_sel.clear();
            return;
        }
        // Otherwise: select the face; choices appear next to it and on the right.
        self.selected = None;
        self.face_sel = groups;
        self.face_sel_pos = Some(pos);
    }

    pub(super) fn set_display(&mut self, d: Display) {
        self.display = d;
        self.show_results = d == Display::Results;
        self.ramp.uploaded = None;
        self.face_sel.clear();
        self.picking = false;
        self.restore_setup_display();
    }

    pub(super) fn fit_view(&mut self, dir: Option<(f64, f64)>) {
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
        let area = egui::Area::new(egui::Id::unique("view_tools"))
            .fixed_pos(rect.right_top() + Vec2::new(-10.0, 10.0))
            .pivot(Align2::RIGHT_TOP)
            .order(egui::Order::Foreground);
        area.show(ui.ctx(), |ui| {
            theme::overlay_frame().inner_margin(Margin::same(3)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    if theme::tool_button(ui, "Fit", false).on_hover_text("Fit the part in view (F)").clicked() {
                        self.fit_view(None);
                    }
                    for (label, key, yaw, pitch) in super::menu::VIEWS {
                        if matches!(label, "Home" | "Front" | "Top" | "Right")
                            && theme::tool_button(ui, label, false)
                                .on_hover_text(format!("{label} view ({key})"))
                                .clicked()
                        {
                            self.fit_view(Some((yaw, pitch)));
                        }
                    }
                    let (sep, _) = ui.allocate_exact_size(Vec2::new(9.0, 24.0), Sense::hover());
                    ui.painter().vline(
                        sep.center().x,
                        sep.y_range().shrink(4.0),
                        Stroke::new(1.0, theme::BORDER_STRONG),
                    );
                    if theme::segmented(ui, &mut self.ortho, &[(false, "Persp"), (true, "Ortho")]) {
                        ui.ctx().request_repaint();
                    }
                    let (sep, _) = ui.allocate_exact_size(Vec2::new(9.0, 24.0), Sense::hover());
                    ui.painter().vline(
                        sep.center().x,
                        sep.y_range().shrink(4.0),
                        Stroke::new(1.0, theme::BORDER_STRONG),
                    );
                    if theme::toggle_button(ui, "Grid", self.show_grid)
                        .on_hover_text("Ground grid and studio backdrop (off = free space)")
                        .clicked()
                    {
                        self.show_grid = !self.show_grid;
                    }
                    if theme::toggle_button(ui, "Edges", self.show_edges).on_hover_text("Feature edges").clicked() {
                        self.show_edges = !self.show_edges;
                    }
                    if theme::toggle_button(ui, "Section", self.clip_on)
                        .on_hover_text("Section cut showing interior stresses")
                        .clicked()
                    {
                        self.clip_on = !self.clip_on;
                    }
                    let (label, next) = match self.hardware {
                        sv_render::HardwareMode::Solid => ("Bolts: Solid", sv_render::HardwareMode::Transparent),
                        sv_render::HardwareMode::Transparent => ("Bolts: Clear", sv_render::HardwareMode::Hidden),
                        sv_render::HardwareMode::Hidden => ("Bolts: Off", sv_render::HardwareMode::Solid),
                    };
                    let on = self.hardware != sv_render::HardwareMode::Hidden;
                    let tip = match self.hardware {
                        sv_render::HardwareMode::Solid => "Bolts: solid (click for see-through)",
                        sv_render::HardwareMode::Transparent => "Bolts: see-through (click to hide)",
                        sv_render::HardwareMode::Hidden => "Bolts: hidden (click to show)",
                    };
                    if theme::toggle_button(ui, label, on).on_hover_text(tip).clicked() {
                        self.hardware = next;
                    }
                });
                if self.clip_on {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        let mut axis = self.clip_axis;
                        if theme::segmented(
                            ui,
                            &mut axis,
                            &[(ClipAxis::X, "X"), (ClipAxis::Y, "Y"), (ClipAxis::Z, "Z")],
                        ) {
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

    fn error_banner(&mut self, ui: &mut egui::Ui, rect: Rect, e: &str) {
        egui::Area::new(egui::Id::unique("error"))
            .fixed_pos(rect.center_top() + Vec2::new(0.0, 48.0))
            .pivot(Align2::CENTER_TOP)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x3A, 0x1C, 0x1A))
                    .stroke(Stroke::new(1.0, DANGER))
                    .corner_radius(CornerRadius::same(theme::RADIUS))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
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
    /// Project a model point to the screen.
    pub(super) fn to_screen(&self, rect: Rect, p: [f64; 3]) -> Option<Pos2> {
        let aspect = rect.width() as f64 / rect.height() as f64;
        let vp = self.camera.proj(aspect, self.renderer.radius()) * self.camera.view();
        let c = vp * glam::DVec4::new(p[0], p[1], p[2], 1.0);
        (c.w > 0.0).then(|| {
            Pos2::new(
                rect.left() + ((c.x / c.w + 1.0) * 0.5) as f32 * rect.width(),
                rect.top() + ((1.0 - c.y / c.w) * 0.5) as f32 * rect.height(),
            )
        })
    }

    /// Name tags on the supports and loads, with a leader to the spot.
    fn draw_labels(&self, ui: &egui::Ui, rect: Rect) {
        let painter = ui.painter().with_clip_rect(rect);
        for (text, color, points) in &self.labels {
            let spots: Vec<Pos2> = points.iter().filter_map(|p| self.to_screen(rect, *p)).collect();
            if spots.is_empty() {
                continue;
            }
            let font = FontId::proportional(12.0);
            let galley = painter.layout_no_wrap(text.clone(), font, Color32::WHITE);
            // One tag: beside a single spot, or above the middle of several, with a leader to
            // each so it reads as one item acting in several places.
            let tag = if spots.len() == 1 {
                Rect::from_min_size(spots[0] + Vec2::new(14.0, -32.0), galley.size() + Vec2::new(14.0, 8.0))
            } else {
                let mid = spots.iter().fold(Vec2::ZERO, |a, p| a + p.to_vec2()) / spots.len() as f32;
                let top = spots.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
                let size = galley.size() + Vec2::new(14.0, 8.0);
                Rect::from_center_size(Pos2::new(mid.x, top - 40.0), size)
            };
            for sp in &spots {
                let to = if spots.len() == 1 {
                    Pos2::new(tag.left(), tag.bottom())
                } else {
                    Pos2::new(tag.center().x.clamp(tag.left() + 6.0, tag.right() - 6.0), tag.bottom())
                };
                painter.line_segment([*sp, to], Stroke::new(1.5, *color));
                painter.circle_filled(*sp, 3.5, *color);
                painter.circle_stroke(*sp, 3.5, Stroke::new(1.0, Color32::from_black_alpha(160)));
            }
            painter.rect_filled(tag, CornerRadius::same(3), Color32::from_rgba_unmultiplied(0x16, 0x17, 0x1A, 230));
            painter.rect_filled(Rect::from_min_size(tag.min, Vec2::new(3.0, tag.height())), CornerRadius::ZERO, *color);
            painter.galley(tag.min + Vec2::new(8.0, 4.0), galley, Color32::WHITE);
        }
    }

    fn triad(&self, ui: &egui::Ui, rect: Rect) {
        let origin = rect.left_bottom() + Vec2::new(44.0, -44.0);
        let p = ui.painter();
        let inv = self.camera.rotation.inverse();
        let axes = [
            (glam::DVec3::X, "X", Color32::from_rgb(0xE5, 0x55, 0x4F)),
            (glam::DVec3::Y, "Y", Color32::from_rgb(0x5C, 0xC0, 0x6A)),
            (glam::DVec3::Z, "Z", Color32::from_rgb(0x4C, 0x8D, 0xEB)),
        ];
        // Draw back-to-front.
        let mut order: Vec<(f64, usize)> = axes.iter().enumerate().map(|(i, (a, _, _))| ((inv * *a).z, i)).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        p.circle_filled(origin, 30.0, Color32::from_black_alpha(60));
        for (_, i) in order {
            let (a, label, color) = &axes[i];
            let v = inv * *a;
            let tip = origin + Vec2::new(v.x as f32, -v.y as f32) * 24.0;
            p.line_segment([origin, tip], Stroke::new(2.0, *color));
            p.text(
                origin + Vec2::new(v.x as f32, -v.y as f32) * 31.0,
                Align2::CENTER_CENTER,
                *label,
                FontId::proportional(10.5),
                *color,
            );
        }
    }

    fn legend(&self, ui: &egui::Ui, rect: Rect, lo: f64, hi: f64) {
        let title = if self.modal.is_some() {
            format!("Mode {} · relative amplitude", self.mode_index + 1)
        } else {
            if self.field.unit().is_empty() {
                self.field.label().to_string()
            } else {
                format!("{} [{}]", self.field.label(), self.field.unit())
            }
        };
        let bar_h = (rect.height() * 0.42).clamp(150.0, 320.0);
        let steps = if self.bands == 0 { 64 } else { self.bands as usize };
        let ticks = if self.bands == 0 { 6 } else { self.bands.min(12) as usize };
        egui::Area::new(egui::Id::unique("legend"))
            .fixed_pos(rect.left_top() + Vec2::new(10.0, 50.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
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
                        let band = Rect::from_min_max(
                            Pos2::new(bar.left(), bar.bottom() - t1 * bar.height()),
                            Pos2::new(bar.right(), bar.bottom() - t0 * bar.height()),
                        );
                        p.rect_filled(band, 0.0, c);
                    }
                    for i in 0..=ticks {
                        let t = i as f64 / ticks as f64;
                        // Values are already scaled by the load multiplier.
                        let v = lo + t * (hi - lo);
                        let v = if v.abs() < 1e-9 * lo.abs().max(hi.abs()) { 0.0 } else { v };
                        let y = bar.bottom() - t as f32 * bar.height();
                        p.hline(bar.right()..=bar.right() + 4.0, y, Stroke::new(1.0, TEXT_DIM));
                        p.text(
                            Pos2::new(bar.right() + 8.0, y),
                            Align2::LEFT_CENTER,
                            format!("{}{}", fmt_value(v), if self.strength_view() { " %" } else { "" }),
                            FontId::monospace(11.0),
                            TEXT,
                        );
                    }
                });
            });
    }
}

/// Workspace tab: text with an accent underline when active.
pub(super) fn turbo_pub(x: f32) -> Color32 {
    turbo(x)
}

/// Example studies and parts shipped next to the app or in the source tree.
/// "~/…/examples" style path for list rows: home folder shortened, long paths cut from the left.
pub(super) fn short_dir(dir: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let d =
        if !home.is_empty() && dir.starts_with(&home) { format!("~{}", &dir[home.len()..]) } else { dir.to_string() };
    let n = d.chars().count();
    if n > 34 { format!("…{}", d.chars().skip(n - 33).collect::<String>()) } else { d }
}

/// The example studies, built in so every build has them.
const EXAMPLES: [(&str, &[u8]); 10] = [
    ("beam.svs.toml", include_bytes!("../../../../examples/beam.svs.toml")),
    ("bracket-joint-loadtest.svs.toml", include_bytes!("../../../../examples/bracket-joint-loadtest.svs.toml")),
    ("bracket-loadtest.svs.toml", include_bytes!("../../../../examples/bracket-loadtest.svs.toml")),
    ("bracket-modal.svs.toml", include_bytes!("../../../../examples/bracket-modal.svs.toml")),
    ("bracket-preload.svs.toml", include_bytes!("../../../../examples/bracket-preload.svs.toml")),
    ("bracket-thermal.svs.toml", include_bytes!("../../../../examples/bracket-thermal.svs.toml")),
    ("bracket.step", include_bytes!("../../../../examples/bracket.step")),
    ("bracket.svs.toml", include_bytes!("../../../../examples/bracket.svs.toml")),
    ("printed-bracket.svs.toml", include_bytes!("../../../../examples/printed-bracket.svs.toml")),
    ("strut-buckling.svs.toml", include_bytes!("../../../../examples/strut-buckling.svs.toml")),
];

/// Write the built-in examples to the cache folder (once per version).
fn unpack_examples() -> Option<PathBuf> {
    let dir = sv_geom::cache_dir()?.join(format!("examples-{}", env!("CARGO_PKG_VERSION"))).join("examples");
    for (name, data) in EXAMPLES {
        let p = dir.join(name);
        if std::fs::metadata(&p).map(|m| m.len()).ok() != Some(data.len() as u64) {
            std::fs::create_dir_all(&dir).ok()?;
            std::fs::write(&p, data).ok()?;
        }
    }
    Some(dir)
}

pub(super) fn find_examples() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("examples")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(d) = exe.parent()
    {
        dirs.push(d.join("../Resources/examples"));
        dirs.push(d.join("../../examples"));
        dirs.push(d.join("examples"));
    }
    // Running from the source tree (cargo run / cargo test).
    dirs.push(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples")));
    // Last: the copies built into the program (a portable build has no folder beside it).
    if let Some(d) = unpack_examples() {
        dirs.push(d);
    }
    for d in dirs {
        if let Ok(rd) = std::fs::read_dir(&d) {
            let mut v: Vec<PathBuf> = rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    n.ends_with(".svs.toml") || n.ends_with(".strainvue") || n.ends_with(".strainview")
                })
                .collect();
            v.sort();
            if !v.is_empty() {
                return v.into_iter().filter_map(|p| p.canonicalize().ok()).collect();
            }
        }
    }
    Vec::new()
}

fn rayon_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Three significant digits, plain notation where it reads well.
fn fmt_value(v: f64) -> String {
    let a = v.abs();
    if a != 0.0 && !(1e-3..1e6).contains(&a) {
        format!("{v:.2e}")
    } else if a >= 100.0 || a == 0.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else if a >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    }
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

impl App {
    /// The main window's size: the default, shrunk to fit the screen.
    fn main_size(&self, ctx: &egui::Context) -> Vec2 {
        let want = Vec2::from(MAIN_SIZE);
        match ctx.input(|i| i.viewport().monitor_size) {
            Some(m) if m.x > 0.0 && m.y > 0.0 => want.min(m * Vec2::new(0.92, 0.86)),
            _ => want,
        }
    }

    /// The splash has faded out (the window is fully transparent now): resize the window
    /// into the main window, centred, while nobody can see it.
    fn grow_into_main_window(&mut self, ctx: &egui::Context) {
        let size = self.main_size(ctx);
        let monitor = ctx.input(|i| i.viewport().monitor_size);
        ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::from(MAIN_MIN_SIZE).min(size)));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        if let Some(m) = monitor {
            // Allow for the title bar the window gets once it is the main window.
            let outer = size + Vec2::new(0.0, 28.0);
            let pos = ((m - outer) * 0.5).max(Vec2::ZERO);
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos.to_pos2()));
        }
        self.window = WindowPhase::Growing(std::time::Instant::now());
        ctx.request_repaint();
    }
}

impl eframe::App for App {
    /// While the window is the splash, everything outside the card is see-through.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.window == WindowPhase::Normal {
            visuals.panel_fill.to_normalized_gamma_f32()
        } else {
            [0.0; 4]
        }
    }

    /// A normal exit: nothing to recover next time. Then end the process at once: a solve,
    /// a mesher or a GPU job still running must not hold the closing window up (the
    /// operating system frees everything; Gmsh is tied to StrainVue and ends with it).
    fn on_exit(&mut self) {
        self.autosave_clear();
        std::process::exit(0);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        #[cfg(not(target_os = "macos"))]
        let _ = frame;
        let ctx = ui.ctx().clone();
        self.poll_job();
        self.ramp_poll();
        self.warm_tick(&ctx);
        if let Some(sp) = &mut self.splash
            && !sp.show(&ctx, &self.render_state)
        {
            self.splash = None;
            if self.window == WindowPhase::Splash {
                self.grow_into_main_window(&ctx);
            }
        }
        match self.window {
            // The window is the splash (or still invisible while it grows): no app yet.
            WindowPhase::Splash => return,
            WindowPhase::Growing(since) => {
                let target = self.main_size(&ctx);
                let now = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size()));
                let there = now.is_some_and(|s| (s - target).length() < 2.0);
                if there || since.elapsed().as_secs_f32() > 0.6 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(true));
                    #[cfg(target_os = "macos")]
                    make_window_opaque(frame);
                    self.window = WindowPhase::Normal;
                } else {
                    ctx.request_repaint();
                    return;
                }
            }
            WindowPhase::Normal => {}
        }
        self.update_title(&ctx);
        let has_results = self.results.is_some() || self.modal.is_some() || self.thermal.is_some();
        if (self.display == Display::Results && !has_results)
            || (self.display == Display::Breaking
                && self.ramp.steps.is_empty()
                && !self.ramp.running()
                && self.ramp.error.is_none())
        {
            self.set_display(Display::Setup);
        }
        self.show_results = self.display == Display::Results;
        self.poll_dialog(&ctx);
        #[cfg(target_os = "macos")]
        self.native_menu_tick(&ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect()
        });
        // Files opened from Finder, the Dock or "Open With" arrive like drops.
        // They wait while a dialog is open; drops made then are dropped.
        let from_finder = if self.dialog_open() { Vec::new() } else { crate::open_files::take() };
        let dropped: Vec<PathBuf> = from_finder.into_iter().chain(dropped).collect();
        // While a file dialog is open, files dropped on the window are ignored: the
        // dialog decides what opens next.
        if let Some(p) = dropped.first().filter(|_| !self.dialog_open()) {
            let is_part =
                !sv_core::project::is_project(p) && !p.to_string_lossy().to_ascii_lowercase().ends_with(".toml");
            if self.in_project && !self.has_part() && is_part {
                self.import_part(p, &ctx);
            } else {
                self.request(project::Pending::Open(Some(p.clone())), &ctx);
            }
        }
        self.menu_keys(&ctx);
        self.tool_keys(&ctx);
        self.pending_dialog(&ctx);
        self.shortcuts_window(&ctx);
        self.about_window(&ctx);
        self.settings_window(&ctx);
        self.study_type_chooser(&ctx);
        self.recovery_dialog(&ctx);
        self.autosave_tick(&ctx);
        // Closing the window with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && self.in_project && self.dirty && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(project::Pending::Quit);
        }

        if !self.in_project {
            egui::CentralPanel::no_frame().show(ui, |ui| self.home_screen(ui));
            return;
        }
        let bar = |fill| egui::Frame::new().fill(fill).inner_margin(Margin::symmetric(10, 0));
        egui::Panel::top("top_bar")
            .exact_size(36.0)
            .frame(bar(BG_BAR).stroke(Stroke::new(1.0, theme::BORDER_STRONG)))
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status_bar").exact_size(22.0).frame(bar(BG_BAR)).show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("tools")
            .exact_size(58.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(BG_BAR).stroke(Stroke::new(1.0, BORDER)))
            .show(ui, |ui| fixed_width(ui, |ui| self.tool_strip(ui)));
        let side = egui::Frame::new()
            .fill(theme::BG_APP)
            .inner_margin(Margin::symmetric(12, 0))
            .stroke(Stroke::new(1.0, BORDER));
        // The step panel: only what the current step is about.
        egui::Panel::left("step").resizable(true).default_size(320.0).size_range(270.0..=460.0).frame(side).show(
            ui,
            |ui| {
                fixed_width(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(self.tool.label())
                        .auto_shrink([false, false])
                        .show(ui, |ui| column(ui, |ui| self.tool_panel(ui)));
                })
            },
        );
        // The inspector: only while something is selected.
        if self.has_inspector() {
            egui::Panel::right("inspector")
                .resizable(true)
                .default_size(300.0)
                .size_range(260.0..=440.0)
                .frame(side)
                .show(ui, |ui| {
                    fixed_width(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| column(ui, |ui| self.inspector_panel(ui)));
                    })
                });
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        self.history_tick(&ctx);
        let _ = ACCENT_HOVER;
    }
}

/// Lay out a side panel's contents in exactly the space the panel has. egui grows a panel
/// to fit whatever its contents report; wrapped text is rounded up to whole screen pixels,
/// so a panel left to size itself creeps wider every frame. Here the panel only ever sees
/// its own rect, and anything wider is clipped.
/// A side panel's scrolled column: exactly the visible width, clear of the scrollbar
/// that floats over the right edge. A control wider than that is clipped on its own; it
/// can never widen the column, so right-aligned controls stay at the edge.
fn column(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let w = (ui.available_width() - 10.0).max(40.0);
    let top = ui.cursor().min;
    let max = Rect::from_min_size(top, Vec2::new(w, f32::INFINITY));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(max).layout(*ui.layout()));
    child.set_clip_rect(Rect::from_min_max(ui.clip_rect().min, Pos2::new(top.x + w + 1.0, ui.clip_rect().max.y)));
    add(&mut child);
    let h = child.min_rect().height();
    ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
}

fn fixed_width(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let rect = ui.available_rect_before_wrap();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(*ui.layout()));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    add(&mut child);
    ui.allocate_rect(rect, egui::Sense::hover());
}

/// The window was created see-through for the borderless splash. As the main window it is
/// opaque again, or macOS leaves its title bar see-through too.
#[cfg(target_os = "macos")]
fn make_window_opaque(frame: &eframe::Frame) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
    // SAFETY: the handle's view is the app window's live NSView, used on the main thread.
    let view: &objc2_app_kit::NSView = unsafe { h.ns_view.cast().as_ref() };
    if let Some(window) = view.window() {
        window.setOpaque(true);
        window.setBackgroundColor(Some(&objc2_app_kit::NSColor::windowBackgroundColor()));
    }
}
