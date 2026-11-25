//! Click a face, get the actions for it: hold it (fixed, bolted, resting, sliding), load
//! it, or heat it. Choosing one creates the item and edits it right there in the popup.

use super::*;
use crate::theme::{self, DANGER, TEXT_DIM, TEXT_FAINT};
use eframe::egui::{Align2, CornerRadius, FontId, Margin, RichText};
use sv_core::study::ThermalBcSpec as TB;

impl App {
    /// Open the action popup for the face `region`, clicked at `pos`.
    pub(super) fn open_face_menu(&mut self, region: String, pos: Pos2, frame: u64) {
        let hole = self.model.as_ref().and_then(|m| m.holes.iter().position(|h| h.groups.contains(&region)));
        let groups = match hole {
            Some(i) => self.model.as_ref().unwrap().holes[i].groups.clone(),
            None => vec![region],
        };
        self.face_menu = Some(FaceMenu { groups, hole, pos, editing: None, lt_load: false, opened: frame });
        self.selected = None;
        self.picking = false;
        self.update_highlight();
    }

    /// Shift-click while editing from the popup: add or remove a face.
    pub(super) fn face_menu_toggle(&mut self, region: String) -> bool {
        let Some(menu) = self.face_menu.clone() else { return false };
        if menu.lt_load {
            if let Some(i) = self.lt.load_faces.iter().position(|r| *r == region) {
                self.lt.load_faces.remove(i);
            } else {
                self.lt.load_faces.push(region);
            }
            self.lt.reset();
            self.update_highlight();
            return true;
        }
        if let Some(item) = menu.editing {
            self.selected = Some(item);
            self.toggle_region(region);
            return true;
        }
        false
    }

    fn items_using(&self, groups: &[String]) -> Vec<(Item, String)> {
        let uses = |sel: &Selector| match sel {
            Selector::Groups(v) => v.iter().any(|g| groups.contains(g)),
            Selector::Group(g) => groups.contains(g),
            _ => false,
        };
        let mut out = Vec::new();
        for (i, c) in self.study.constraints.iter().enumerate() {
            if uses(c.selector()) {
                out.push((Item::Constraint(i), c.name().clone().unwrap_or_else(|| c.kind_label().to_string())));
            }
        }
        for i in 0..self.study.loads.len() {
            if let Some(sel) = self.selector_of(Item::Load(i))
                && uses(sel)
            {
                out.push((Item::Load(i), format!("Load {}", i + 1)));
            }
        }
        for i in 0..self.study.thermal_bcs.len() {
            if let Some(sel) = self.selector_of(Item::Thermal(i))
                && uses(sel)
            {
                out.push((Item::Thermal(i), format!("Heat {}", i + 1)));
            }
        }
        out
    }

    fn remove_item(&mut self, item: Item) {
        match item {
            Item::Constraint(i) if i < self.study.constraints.len() => {
                self.study.constraints.remove(i);
            }
            Item::Load(i) if i < self.study.loads.len() => {
                self.study.loads.remove(i);
            }
            Item::Thermal(i) if i < self.study.thermal_bcs.len() => {
                self.study.thermal_bcs.remove(i);
            }
            _ => {}
        }
        self.selected = None;
        self.dirty = true;
        self.lt.reset();
        self.update_highlight();
    }

    /// Draw the popup (if open) inside the viewport `rect`.
    pub(super) fn face_menu_ui(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(menu) = self.face_menu.clone() else { return };
        let width = 300.0;
        let pos = Pos2::new(
            (menu.pos.x + 14.0).min(rect.right() - width - 8.0).max(rect.left() + 8.0),
            (menu.pos.y - 10.0).clamp(rect.top() + 8.0, (rect.bottom() - 120.0).max(rect.top() + 8.0)),
        );
        let ctx = ui.ctx().clone();
        let mut close = false;
        let mut create: Option<Item> = None;
        let area = egui::Area::new(egui::Id::unique("face_menu"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .constrain_to(rect)
            .show(&ctx, |ui| {
                theme::overlay_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
                    ui.set_width(width);
                    // Header: what was clicked.
                    ui.horizontal(|ui| {
                        let title = match menu.hole.and_then(|h| self.model.as_ref().map(|m| &m.holes[h])) {
                            Some(h) => h.label.split(" at ").next().unwrap_or(&h.label).to_string(),
                            None if menu.groups.len() == 1 => face_title(&menu.groups[0]),
                            None => format!("{} faces", menu.groups.len()),
                        };
                        ui.label(RichText::new(title).strong().size(14.0).color(Color32::WHITE));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::tool_button(ui, "×", false).on_hover_text("Close (Esc)").clicked() {
                                close = true;
                            }
                        });
                    });
                    if menu.editing.is_none() && !menu.lt_load {
                        self.face_actions(ui, &menu, &mut create, &mut close);
                    } else if menu.lt_load {
                        ui.label(RichText::new("Test load").size(12.0).color(TEXT_DIM));
                        if menu.hole.is_some() {
                            theme::row(ui, "Applied", |ui| {
                                let mut b = self.lt.through_bolt;
                                if theme::segmented(ui, &mut b, &[(false, "On the faces"), (true, "Through a bolt")]) {
                                    self.lt.through_bolt = b;
                                    self.lt.reset();
                                    self.update_highlight();
                                }
                            });
                        }
                        let n = self.lt.load_faces.len();
                        theme::row(ui, "Faces", |ui| {
                            ui.label(theme::value_text(format!("{n} face{}", if n == 1 { "" } else { "s" })));
                            ui.label(RichText::new("shift-click to add").size(12.0).color(TEXT_FAINT));
                        });
                        self.lt_load_settings(ui);
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let ready = !self.study.constraints.is_empty() && self.lt.job.is_none();
                            if theme::primary_button(ui, "Run load test", ready).clicked() {
                                self.lt_run(&ctx);
                                close = true;
                            }
                            if ui.button("Done").clicked() {
                                close = true;
                            }
                            if self.study.constraints.is_empty() {
                                ui.label(RichText::new("add a support first").size(12.0).color(DANGER));
                            }
                        });
                    } else if let Some(item) = menu.editing {
                        ui.add_space(2.0);
                        self.item_editor(ui, item);
                        ui.label(RichText::new("Shift-click more faces to add them.").size(12.0).color(TEXT_FAINT));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if theme::primary_button(ui, "Done", true).clicked() {
                                close = true;
                            }
                            if ui.button(RichText::new("Delete").color(DANGER)).clicked() {
                                self.remove_item(item);
                                close = true;
                            }
                        });
                    }
                });
            });
        if let Some(item) = create {
            if let Some(m) = &mut self.face_menu {
                m.editing = Some(item);
            }
            self.selected = Some(item);
            self.dirty = true;
            self.lt.reset();
            self.update_highlight();
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        // A click elsewhere outside the viewport closes it too.
        let frame = ui.ctx().cumulative_frame_nr();
        if ui.input(|i| i.pointer.any_click())
            && frame > menu.opened + 1
            && let Some(p) = ui.input(|i| i.pointer.interact_pos())
            && !area.response.rect.contains(p)
            && !rect.contains(p)
        {
            close = true;
        }
        if close {
            self.face_menu = None;
            self.selected = None;
            self.update_highlight();
        }
    }

    /// The action buttons for a clicked face.
    fn face_actions(&mut self, ui: &mut egui::Ui, menu: &FaceMenu, create: &mut Option<Item>, close: &mut bool) {
        let on = Selector::Groups(menu.groups.clone());
        let used = self.items_using(&menu.groups);
        if !used.is_empty() {
            ui.label(RichText::new("Used by").size(12.0).color(TEXT_DIM));
            for (item, name) in used {
                if theme::list_row(ui, false, &name, "edit", theme::ACCENT).clicked() {
                    *create = Some(item);
                }
            }
            ui.add_space(4.0);
        }
        let lt = self.workspace == Workspace::LoadTest;
        ui.add_space(4.0);
        ui.label(RichText::new("HOW IS IT HELD HERE?").size(11.5).strong().color(TEXT_DIM));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
            let mut add = |c: Constraint, s: &mut Self| {
                s.study.constraints.push(c);
                *create = Some(Item::Constraint(s.study.constraints.len() - 1));
            };
            if menu.hole.is_none() && action(ui, "Clamped", "Glued, clamped or welded: cannot move at all").clicked() {
                add(Constraint::Fixed { name: None, on: on.clone() }, self);
            }
            if menu.hole.is_some()
                && action(ui, "Screwed down", "A screw through this hole holds it to a rigid wall").clicked()
            {
                let d = self.model.as_ref().map_or(0.0, |m| 2.0 * m.holes[menu.hole.unwrap()].hole.radius);
                add(
                    Constraint::Bolt {
                        name: Some(format!("bolt Ø{d:.0}")),
                        on: on.clone(),
                        washer_diameter: None,
                        preload: None,
                        grade: None,
                    },
                    self,
                );
            }
            if menu.hole.is_none()
                && action(ui, "Sits on a surface", "Rests on a table or wall: pushed back, can lift off").clicked()
            {
                add(Constraint::Contact { name: None, on: on.clone() }, self);
            }
            if menu.hole.is_none()
                && action(ui, "Symmetry plane", "Slides along the face, never through it (for half models)").clicked()
            {
                add(Constraint::Frictionless { name: None, on: on.clone() }, self);
            }
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new(if lt { "TEST LOAD" } else { "WHAT PUSHES OR PULLS HERE?" })
                .size(11.5)
                .strong()
                .color(TEXT_DIM),
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
            if lt {
                if action(ui, "Put the load here", "The test load in kg acts on this face").clicked() {
                    self.lt.load_faces = menu.groups.clone();
                    self.lt.through_bolt = menu.hole.is_some();
                    self.lt.reset();
                    if let Some(m) = &mut self.face_menu {
                        m.lt_load = true;
                    }
                    self.update_highlight();
                }
                return;
            }
            let mut add = |l: Load, s: &mut Self| {
                s.study.loads.push(l);
                *create = Some(Item::Load(s.study.loads.len() - 1));
            };
            if menu.hole.is_none() && action(ui, "A force", "A total force in newtons, spread over the face").clicked()
            {
                add(Load::Force { name: None, on: on.clone(), vector: [0.0, 0.0, -100.0] }, self);
            }
            if menu.hole.is_none()
                && action(ui, "Pressure", "A pressure pushing on the face (gas, fluid, contact)").clicked()
            {
                add(Load::Pressure { name: None, on: on.clone(), value: 1.0 }, self);
            }
            if menu.hole.is_some()
                && action(ui, "A force through a bolt", "A bolt in this hole carries a force into the part").clicked()
            {
                add(Load::Bolt { name: None, on: on.clone(), vector: [0.0, 0.0, -100.0], washer_diameter: None }, self);
            }
        });
        if !lt && self.study.study.analysis == Analysis::Thermal {
            ui.add_space(4.0);
            ui.label(RichText::new("HEAT").size(11.5).strong().color(TEXT_DIM));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
                let mut add = |b: TB, s: &mut Self| {
                    s.study.thermal_bcs.push(b);
                    *create = Some(Item::Thermal(s.study.thermal_bcs.len() - 1));
                };
                if action(ui, "Fixed temperature", "Held at a set temperature").clicked() {
                    add(TB::Temperature { name: None, on: on.clone(), value: 60.0 }, self);
                }
                if action(ui, "Heat source", "Heat flows in here, in watts").clicked() {
                    add(TB::Heat { name: None, on: on.clone(), power: 5.0 }, self);
                }
                if action(ui, "Cooled by air", "Gives heat to the surrounding air").clicked() {
                    add(TB::Convection { name: None, on: on.clone(), h: 10.0, ambient: 25.0 }, self);
                }
            });
        }
        let _ = close;
    }
}

/// "face:12" → "Face 12", "region:3" → "Region 3".
fn face_title(g: &str) -> String {
    match g.split_once(':') {
        Some((k, v)) => {
            let mut k = k.to_string();
            if let Some(f) = k.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            format!("{k} {v}")
        }
        None => g.to_string(),
    }
}

/// Full-width choice: title and a line saying what it means.
fn action(ui: &mut egui::Ui, title: &str, hint: &str) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS), if hovered { theme::ACCENT_DIM } else { theme::BG_ACTIVE });
    if hovered {
        p.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS),
            Stroke::new(1.0, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    p.text(rect.left_top() + Vec2::new(10.0, 6.0), Align2::LEFT_TOP, title, FontId::proportional(13.5), Color32::WHITE);
    p.text(rect.left_top() + Vec2::new(10.0, 23.0), Align2::LEFT_TOP, hint, FontId::proportional(12.0), TEXT_DIM);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
    resp
}
