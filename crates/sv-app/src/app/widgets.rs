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
pub fn direction(ui: &mut egui::Ui, dir: &mut [f64; 3], normal: Option<[f64; 3]>) -> bool {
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
            FontId::proportional(12.0),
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
            FontId::proportional(12.0),
            if on { Color32::WHITE } else { TEXT },
        );
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, "Into face"));
        if resp.clicked() && !on {
            *dir = into;
            changed = true;
        }
    }
    disclosure(ui, "exact_direction", "Exact direction", |ui| {
        ui.horizontal(|ui| {
            let mut v = *dir;
            let mut edited = false;
            for (k, a) in ["x", "y", "z"].iter().enumerate() {
                edited |= ui
                    .add(egui::DragValue::new(&mut v[k]).speed(0.01).range(-1.0..=1.0).prefix(format!("{a} ")))
                    .changed();
            }
            if edited && v.iter().any(|x| *x != 0.0) {
                *dir = unit(v);
                changed = true;
            }
        });
    });
    changed
}

/// A bare slider rail filling `rect` (no value text). Returns (dragged, double-clicked).
fn rail(ui: &mut egui::Ui, rect: Rect, t: &mut f64) -> (bool, bool) {
    let mut out = (false, false);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.spacing_mut().slider_width = rect.width() - 4.0;
        let r = ui.add(egui::Slider::new(t, 0.0..=1.0).show_value(false));
        if let Some(name) = ui.data(|d| d.get_temp::<String>(theme::row_label_id())) {
            let v = *t;
            r.widget_info(|| egui::WidgetInfo::slider(true, v, &name));
        }
        // egui's slider only senses drags; listen for the double-click on top of it.
        let c = ui.interact(r.rect, r.id.with("double"), Sense::click());
        out = (r.changed(), c.double_clicked() || r.double_clicked());
    });
    out
}

/// Double-clicking any number control puts it back to its default. Call with the
/// control's response; true when the value was reset.
pub fn reset_on_double_click<T: PartialEq + Copy>(
    ui: &egui::Ui,
    resp: &egui::Response,
    value: &mut T,
    default: T,
) -> bool {
    if !resp.double_clicked() {
        return false;
    }
    // A click turns a number field into a text box: leave it, showing the default.
    ui.memory_mut(|m| m.surrender_focus(resp.id));
    if *value == default {
        return false;
    }
    *value = default;
    true
}

/// A number field (configured by `build`) that double-clicks back to `default`.
/// Returns true when the value changed.
pub fn number<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut T,
    default: T,
    build: impl FnOnce(egui::DragValue<'_>) -> egui::DragValue<'_>,
) -> bool {
    let r = ui.add(build(egui::DragValue::new(value)));
    if let Some(name) = ui.data(|d| d.get_temp::<String>(theme::row_label_id())) {
        let v = value.to_f64();
        r.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::Role::SpinButton, true, &name);
            info.value = Some(v);
            info
        });
    }
    let changed = r.changed();
    reset_on_double_click(ui, &r, value, default) || changed
}

/// Slider filling the row, its value in a fixed box at the end: nothing on the row moves
/// or resizes while it is dragged, and it never runs past the panel edge.
pub fn slider(
    ui: &mut egui::Ui,
    value: &mut f64,
    default: f64,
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
    let (dragged, double) = rail(ui, track, &mut t);
    if dragged {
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
    let box_resp =
        ui.interact(vr, ui.scope_id().with(("slider_value", row.min.x as i32, row.min.y as i32)), Sense::click());
    if (double || box_resp.double_clicked()) && *value != default {
        *value = default;
        changed = true;
    }
    ui.painter().rect_filled(vr, CornerRadius::same(theme::RADIUS), theme::BG_FIELD);
    ui.painter().text(vr.center(), Align2::CENTER_CENTER, fmt(*value), FontId::proportional(12.0), TEXT);
    changed
}

/// Magnitude: a number field with unit (fixed width) plus a logarithmic slider over
/// [lo, hi] that takes the rest of the row.
pub fn magnitude(ui: &mut egui::Ui, value: &mut f64, default: f64, unit_label: &str, lo: f64, hi: f64) -> bool {
    let mut changed = false;
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    let field_w = 104.0f32.min(row.width() * 0.5);
    let field = Rect::from_min_size(row.min, Vec2::new(field_w, row.height()));
    let speed = (*value * 0.01).max(lo * 0.1);
    ui.scope_builder(egui::UiBuilder::new().max_rect(field), |ui| {
        let r = ui.add_sized(
            field.size(),
            egui::DragValue::new(value)
                .range(0.0..=hi * 100.0)
                .speed(speed)
                .suffix(format!(" {unit_label}"))
                .max_decimals(3),
        );
        changed |= r.changed();
        changed |= reset_on_double_click(ui, &r, value, default);
    });
    let track = Rect::from_min_max(Pos2::new(field.right() + 8.0, row.top()), row.max);
    let mut t = ((value.max(lo) / lo).ln() / (hi / lo).ln()).clamp(0.0, 1.0);
    let (dragged, double) = if track.width() > 30.0 { rail(ui, track, &mut t) } else { (false, false) };
    if double && *value != default {
        *value = default;
        return true;
    }
    if dragged {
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
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::click());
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
        Rect::from_min_size(rect.min + Vec2::new(8.0, 8.0), Vec2::new(3.0, 20.0)),
        CornerRadius::same(1),
        color,
    );
    p.text(rect.left_top() + Vec2::new(18.0, 4.0), Align2::LEFT_TOP, title, FontId::proportional(12.5), Color32::WHITE);
    p.text(rect.left_top() + Vec2::new(18.0, 20.0), Align2::LEFT_TOP, hint, FontId::proportional(11.0), TEXT_DIM);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, title));
    resp
}

/// A small round "?" that explains something on hover. Explanations live here, never as
/// running text in the panels.
pub fn help(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    let hovered = resp.hovered();
    let p = ui.painter();
    let c = rect.center();
    p.circle_stroke(c, 6.5, Stroke::new(1.0, if hovered { TEXT } else { theme::BORDER_STRONG }));
    p.text(c, Align2::CENTER_CENTER, "?", FontId::proportional(10.0), if hovered { TEXT } else { TEXT_DIM });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("Help: {text}")));
    resp.on_hover_ui(|ui| {
        ui.set_max_width(280.0);
        ui.label(egui::RichText::new(text).size(12.0));
    })
}

/// A section that opens and closes: a header like [`header`] with a disclosure triangle.
/// Everyday controls sit outside these; finer settings sit inside, closed at first. The
/// open state is remembered per `id` for the session.
pub fn disclosure(ui: &mut egui::Ui, id: &str, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    let key = egui::Id::unique(("disclosure", id));
    let mut open = ui.data_mut(|d| *d.get_temp_mut_or(key, false));
    ui.add_space(8.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::click());
    let color = if resp.hovered() { TEXT } else { TEXT_DIM };
    let p = ui.painter();
    p.text(rect.left_center(), Align2::LEFT_CENTER, if open { "▾" } else { "▸" }, FontId::proportional(11.5), color);
    p.text(
        rect.left_center() + Vec2::new(14.0, 0.0),
        Align2::LEFT_CENTER,
        title.to_uppercase(),
        FontId::proportional(11.5),
        color,
    );
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, title));
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(key, open));
    }
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, BORDER));
    ui.add_space(4.0);
    if open {
        add(ui);
    }
}

/// Section header with an optional "+ Add" button on the right; returns the button response.
pub fn header(ui: &mut egui::Ui, title: &str, add: Option<&str>) -> Option<egui::Response> {
    header_help(ui, title, add, None)
}

/// [`header`] with a "?" explaining the section.
pub fn header_help(
    ui: &mut egui::Ui,
    title: &str,
    add: Option<&str>,
    help_text: Option<&str>,
) -> Option<egui::Response> {
    ui.add_space(8.0);
    let mut out = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title.to_uppercase()).size(11.5).family(theme::semibold()).color(TEXT_DIM));
        if let Some(t) = help_text {
            help(ui, t);
        }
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

/// A gear (settings) icon, drawn: no font has to have the glyph.
pub fn gear(p: &egui::Painter, c: egui::Pos2, r: f32, color: egui::Color32) {
    let teeth = 8;
    let mut pts = Vec::with_capacity(teeth * 4);
    for k in 0..teeth {
        let a0 = std::f32::consts::TAU * k as f32 / teeth as f32;
        let step = std::f32::consts::TAU / teeth as f32;
        for (da, rr) in [(0.0, r * 0.78), (step * 0.18, r), (step * 0.5, r), (step * 0.68, r * 0.78)] {
            let a = a0 + da;
            pts.push(c + egui::vec2(a.cos(), a.sin()) * rr);
        }
    }
    p.add(egui::Shape::closed_line(pts, egui::Stroke::new(1.5, color)));
    p.circle_stroke(c, r * 0.34, egui::Stroke::new(1.5, color));
}
