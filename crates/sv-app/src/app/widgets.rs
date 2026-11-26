//! Graphical controls shared by the setup panels: direction picker, magnitude control,
//! option cards.

use crate::theme::{self, BG_ACTIVE, BG_HOVER, BORDER, TEXT, TEXT_DIM};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};

fn unit(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0.0 { v.map(|x| x / l) } else { [0.0, 0.0, -1.0] }
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() < 1e-6)
}

/// Direction picker: six axis buttons arranged around a centre (up/down for Z, left/right
/// for X, front/back for Y), the current direction highlighted. `normal` adds an
/// "into the face" choice. Returns true when changed.
pub fn direction(ui: &mut egui::Ui, dir: &mut [f64; 3], normal: Option<[f64; 3]>, advanced: bool) -> bool {
    let cur = unit(*dir);
    let mut changed = false;
    let size = Vec2::new(ui.available_width().min(250.0), 92.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let c = rect.center() - Vec2::new(30.0, 0.0);
    let bw = Vec2::new(56.0, 24.0);
    let buttons: [([f64; 3], &str, Vec2); 6] = [
        ([0.0, 0.0, 1.0], "Up +Z", Vec2::new(0.0, -32.0)),
        ([0.0, 0.0, -1.0], "Down −Z", Vec2::new(0.0, 32.0)),
        ([-1.0, 0.0, 0.0], "−X", Vec2::new(-62.0, 0.0)),
        ([1.0, 0.0, 0.0], "+X", Vec2::new(62.0, 0.0)),
        ([0.0, 1.0, 0.0], "+Y", Vec2::new(62.0, -32.0)),
        ([0.0, -1.0, 0.0], "−Y", Vec2::new(-62.0, 32.0)),
    ];
    let p = ui.painter().clone();
    // Centre mark.
    p.circle_stroke(c, 9.0, Stroke::new(1.0, BORDER));
    p.circle_filled(c, 2.5, TEXT_DIM);
    for (v, label, off) in buttons {
        let r = Rect::from_center_size(c + off, bw);
        let resp = ui.interact(r, ui.scope_id().with(("dir", label)), Sense::click());
        let on = close(cur, v);
        let fill = if on {
            theme::ACCENT
        } else if resp.hovered() {
            BG_HOVER
        } else {
            BG_ACTIVE
        };
        p.line_segment([c, c + off * 0.55], Stroke::new(1.0, if on { theme::ACCENT } else { BORDER }));
        p.rect_filled(r, CornerRadius::same(theme::RADIUS), fill);
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.5),
            if on { Color32::WHITE } else { TEXT },
        );
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, label));
        if resp.clicked() && !on {
            *dir = v;
            changed = true;
        }
    }
    // Into the face, to the right of the cross.
    if let Some(n) = normal {
        let into = unit(n.map(|x| -x));
        let r = Rect::from_min_size(Pos2::new(rect.right() - 64.0, rect.center().y - 12.0), Vec2::new(64.0, 24.0));
        let resp = ui.interact(r, ui.scope_id().with("dir_into"), Sense::click());
        let on = close(cur, into);
        p.rect_filled(
            r,
            CornerRadius::same(theme::RADIUS),
            if on {
                theme::ACCENT
            } else if resp.hovered() {
                BG_HOVER
            } else {
                BG_ACTIVE
            },
        );
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            "Into face",
            FontId::proportional(12.5),
            if on { Color32::WHITE } else { TEXT },
        );
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, "Into face"));
        if resp.clicked() && !on {
            *dir = into;
            changed = true;
        }
    }
    if advanced {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Custom").size(12.5).color(TEXT_DIM));
            let mut v = *dir;
            for (k, a) in ["x", "y", "z"].iter().enumerate() {
                if ui
                    .add(egui::DragValue::new(&mut v[k]).speed(0.01).range(-1.0..=1.0).prefix(format!("{a} ")))
                    .changed()
                {
                    changed = true;
                }
            }
            if changed && v.iter().any(|x| *x != 0.0) {
                *dir = unit(v);
            }
        });
    }
    changed
}

/// A bare slider rail filling `rect` (no value text). Returns true when dragged.
fn rail(ui: &mut egui::Ui, rect: Rect, t: &mut f64) -> bool {
    let mut changed = false;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.spacing_mut().slider_width = rect.width() - 4.0;
        changed = ui.add(egui::Slider::new(t, 0.0..=1.0).show_value(false)).changed();
    });
    changed
}

/// Slider filling the row, its value in a fixed box at the end: nothing on the row moves
/// or resizes while it is dragged, and it never runs past the panel edge.
pub fn slider(
    ui: &mut egui::Ui,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    step: f64,
    fmt: impl Fn(f64) -> String,
) -> bool {
    let (lo, hi) = (*range.start(), *range.end());
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    let value_w = 54.0;
    let track = Rect::from_min_max(row.min, Pos2::new(row.right() - value_w - 6.0, row.bottom()));
    let mut t = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0);
    let mut changed = false;
    if rail(ui, track, &mut t) {
        let mut v = lo + t * (hi - lo);
        if step > 0.0 {
            v = (v / step).round() * step;
        }
        if (v - *value).abs() > 1e-12 {
            *value = v.clamp(lo, hi);
            changed = true;
        }
    }
    let vr = Rect::from_min_max(Pos2::new(row.right() - value_w, row.top()), row.max);
    ui.painter().rect_filled(vr, CornerRadius::same(theme::RADIUS), theme::BG_FIELD);
    ui.painter().text(vr.center(), Align2::CENTER_CENTER, fmt(*value), FontId::monospace(12.0), TEXT);
    changed
}

/// Magnitude: a number field with unit (fixed width) plus a logarithmic slider over
/// [lo, hi] that takes the rest of the row.
pub fn magnitude(ui: &mut egui::Ui, value: &mut f64, unit_label: &str, lo: f64, hi: f64) -> bool {
    let mut changed = false;
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    let field_w = 104.0f32.min(row.width() * 0.5);
    let field = Rect::from_min_size(row.min, Vec2::new(field_w, row.height()));
    let speed = (*value * 0.01).max(lo * 0.1);
    ui.scope_builder(egui::UiBuilder::new().max_rect(field), |ui| {
        changed |= ui
            .add_sized(
                field.size(),
                egui::DragValue::new(value)
                    .range(0.0..=hi * 100.0)
                    .speed(speed)
                    .suffix(format!(" {unit_label}"))
                    .max_decimals(3),
            )
            .changed();
    });
    let track = Rect::from_min_max(Pos2::new(field.right() + 8.0, row.top()), row.max);
    let mut t = ((value.max(lo) / lo).ln() / (hi / lo).ln()).clamp(0.0, 1.0);
    if track.width() > 30.0 && rail(ui, track, &mut t) {
        let v = lo * (hi / lo).powf(t);
        // Round to two significant digits so slider values read cleanly.
        let mag = 10f64.powf(v.log10().floor() - 1.0);
        *value = (v / mag).round() * mag;
        changed = true;
    }
    changed
}

/// A choice card: title and one line of description; accent border when selected.
pub fn card(ui: &mut egui::Ui, title: &str, hint: &str, color: Color32, on: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 42.0), Sense::click());
    let p = ui.painter();
    let fill = if on {
        theme::ACCENT_DIM
    } else if resp.hovered() {
        BG_HOVER
    } else {
        BG_ACTIVE
    };
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
    if on {
        p.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS),
            Stroke::new(1.0, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    p.rect_filled(
        Rect::from_min_size(rect.min + Vec2::new(8.0, 10.0), Vec2::new(4.0, 22.0)),
        CornerRadius::same(1),
        color,
    );
    p.text(rect.left_top() + Vec2::new(20.0, 6.0), Align2::LEFT_TOP, title, FontId::proportional(13.5), Color32::WHITE);
    p.text(rect.left_top() + Vec2::new(20.0, 24.0), Align2::LEFT_TOP, hint, FontId::proportional(12.0), TEXT_DIM);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, title));
    resp
}

/// Section header with an optional "+ Add" button on the right; returns the button response.
pub fn header(ui: &mut egui::Ui, title: &str, add: Option<&str>) -> Option<egui::Response> {
    ui.add_space(10.0);
    let mut out = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title.to_uppercase()).size(11.5).strong().color(TEXT_DIM));
        if let Some(a) = add {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                out = Some(theme::tool_button(ui, a, false));
            });
        }
    });
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, BORDER));
    ui.add_space(4.0);
    out
}
