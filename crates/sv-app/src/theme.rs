//! Visual design: a flat, dense, dark engineering-tool theme.
//!
//! Principles (in the spirit of Fusion, Onshape and Ansys Discovery):
//! square panels separated by hairlines, 2 px radii only on controls, one
//! accent colour used for primary actions and selection, the platform UI font,
//! and tabular numbers in a monospace face.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Vec2,
};
use std::sync::Arc;

pub const BG_APP: Color32 = Color32::from_rgb(0x1E, 0x1F, 0x22);
pub const BG_BAR: Color32 = Color32::from_rgb(0x17, 0x18, 0x1A);
pub const BG_FIELD: Color32 = Color32::from_rgb(0x13, 0x14, 0x16);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x2A, 0x2C, 0x30);
pub const BG_ACTIVE: Color32 = Color32::from_rgb(0x32, 0x35, 0x3A);
pub const BORDER: Color32 = Color32::from_rgb(0x30, 0x32, 0x37);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x41, 0x44, 0x4A);
pub const TEXT: Color32 = Color32::from_rgb(0xDC, 0xDE, 0xE2);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x91, 0x95, 0x9D);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x63, 0x67, 0x6F);
pub const ACCENT: Color32 = Color32::from_rgb(0x3B, 0x7F, 0xE0);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x4C, 0x8D, 0xEB);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(0x1F, 0x3A, 0x63);
pub const OK: Color32 = Color32::from_rgb(0x4C, 0xB7, 0x82);
pub const WARN: Color32 = Color32::from_rgb(0xE0, 0xA6, 0x3B);
pub const DANGER: Color32 = Color32::from_rgb(0xE5, 0x5A, 0x4F);
pub const PICK: Color32 = Color32::from_rgb(0xF0, 0x8C, 0x28);

/// Viewport backdrop (sRGB), top and bottom of the gradient.
pub const VIEW_TOP: [u8; 3] = [0x4A, 0x4E, 0x56];
pub const VIEW_BOTTOM: [u8; 3] = [0x1C, 0x1E, 0x22];
/// Flat backdrop for the "free space" environment.
pub const VIEW_FLAT: [u8; 3] = [0x26, 0x28, 0x2C];

pub const RADIUS: u8 = 2;
/// Width of the label column in property rows.
pub const ROW_LABEL: f32 = 100.0;

/// Colour for the renderer. The viewport texture is composited by egui as display
/// values, so sRGB bytes map straight through.
pub fn linear(c: [u8; 3]) -> [f64; 4] {
    [c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0, 1.0]
}

/// Load the platform UI font (SF Pro / Segoe UI / Inter or DejaVu), keeping egui's
/// bundled fonts as fallbacks for glyph coverage.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates: &[(&str, &[&str])] = &[
        (
            "ui",
            &[
                "/System/Library/Fonts/SFNS.ttf",
                "C:\\Windows\\Fonts\\segoeui.ttf",
                "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
                "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ],
        ),
        (
            "mono",
            &[
                "/System/Library/Fonts/SFNSMono.ttf",
                "C:\\Windows\\Fonts\\consola.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            ],
        ),
    ];
    for (name, paths) in candidates {
        if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
            fonts.font_data.insert((*name).into(), Arc::new(FontData::from_owned(bytes)));
            let family = if *name == "ui" { FontFamily::Proportional } else { FontFamily::Monospace };
            fonts.families.entry(family).or_default().insert(0, (*name).into());
        }
    }
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(16.0)),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.5)),
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();

        let sp = &mut style.spacing;
        sp.item_spacing = Vec2::new(6.0, 3.0);
        sp.button_padding = Vec2::new(8.0, 3.0);
        sp.interact_size = Vec2::new(40.0, 24.0);
        sp.indent = 12.0;
        sp.slider_width = 140.0;
        sp.combo_width = 190.0;
        sp.window_margin = Margin::same(8);
        sp.menu_margin = Margin::same(4);

        let v = &mut style.visuals;
        v.dark_mode = true;
        v.panel_fill = BG_APP;
        v.window_fill = BG_APP;
        v.window_stroke = Stroke::new(1.0, BORDER_STRONG);
        v.window_corner_radius = CornerRadius::same(RADIUS);
        v.menu_corner_radius = CornerRadius::same(RADIUS);
        v.window_shadow = Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(90) };
        v.popup_shadow = Shadow { offset: [0, 3], blur: 8, spread: 0, color: Color32::from_black_alpha(80) };
        v.extreme_bg_color = BG_FIELD;
        v.text_edit_bg_color = Some(BG_FIELD);
        v.faint_bg_color = Color32::from_rgb(0x23, 0x24, 0x28);
        v.code_bg_color = BG_FIELD;
        v.override_text_color = None;
        v.hyperlink_color = ACCENT_HOVER;
        v.warn_fg_color = WARN;
        v.error_fg_color = DANGER;
        v.selection.bg_fill = ACCENT_DIM;
        v.selection.stroke = Stroke::new(1.0, ACCENT_HOVER);
        v.collapsing_header_frame = false;
        v.indent_has_left_vline = false;
        v.striped = false;
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Rect { aspect_ratio: 0.5 };
        v.resize_corner_size = 8.0;

        let r = CornerRadius::same(RADIUS);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = BG_APP;
        w.noninteractive.weak_bg_fill = BG_APP;
        w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        w.noninteractive.corner_radius = r;

        w.inactive.bg_fill = Color32::from_rgb(0x2B, 0x2D, 0x31);
        w.inactive.weak_bg_fill = Color32::from_rgb(0x2B, 0x2D, 0x31);
        w.inactive.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
        w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        w.inactive.corner_radius = r;
        w.inactive.expansion = 0.0;

        w.hovered.bg_fill = BG_HOVER;
        w.hovered.weak_bg_fill = Color32::from_rgb(0x34, 0x37, 0x3C);
        w.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x55, 0x59, 0x60));
        w.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.hovered.corner_radius = r;
        w.hovered.expansion = 0.0;

        w.active.bg_fill = BG_ACTIVE;
        w.active.weak_bg_fill = BG_ACTIVE;
        w.active.bg_stroke = Stroke::new(1.0, ACCENT);
        w.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.active.corner_radius = r;
        w.active.expansion = 0.0;

        w.open = w.active;
    });
}

// ---------- widgets ----------

/// Uppercase section header with a hairline, as used in property panels.
pub fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(9.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title.to_uppercase()).size(11.5).color(TEXT_DIM).strong());
        let rect = ui.available_rect_before_wrap();
        let y = rect.center().y;
        ui.painter().hline(rect.left() + 4.0..=rect.right(), y, Stroke::new(1.0, BORDER));
    });
    ui.add_space(2.0);
}

/// Two-column property row: dim label on the left, value widget on the right.
pub fn row<R>(ui: &mut egui::Ui, label: &str, value: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ROW_LABEL, 24.0), egui::Sense::hover());
        ui.painter().with_clip_rect(rect).text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.0),
            TEXT_DIM,
        );
        value(ui)
    })
    .inner
}

/// Read-only value text in the tabular monospace face.
pub fn value_text(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).monospace().color(TEXT)
}

/// Flat toolbar button: no fill until hovered; accent fill when `on`.
pub fn tool_button(ui: &mut egui::Ui, text: &str, on: bool) -> egui::Response {
    flat_button(ui, text, on, false)
}

/// On/off toolbar toggle (reported to assistive tech as a toggle).
pub fn toggle_button(ui: &mut egui::Ui, text: &str, on: bool) -> egui::Response {
    flat_button(ui, text, on, true)
}

fn flat_button(ui: &mut egui::Ui, text: &str, on: bool, toggle: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(13.5), TEXT);
    let size = Vec2::new(galley.size().x + 14.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if on {
        ACCENT_DIM
    } else if resp.hovered() {
        BG_HOVER
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), fill);
    let color = if on || resp.hovered() { Color32::WHITE } else { TEXT };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, FontId::proportional(13.5), color);
    let enabled = ui.is_enabled();
    if toggle {
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, on, text));
    } else {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    }
    resp
}

/// Filled accent button for the one primary action.
pub fn primary_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let font = FontId::proportional(13.5);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE);
    let size = Vec2::new(galley.size().x + 28.0, 28.0);
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let fill = if !enabled {
        Color32::from_rgb(0x2D, 0x3A, 0x4E)
    } else if resp.hovered() {
        ACCENT_HOVER
    } else {
        ACCENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), fill);
    let fg = if enabled { Color32::WHITE } else { TEXT_FAINT };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, font, fg);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    resp
}

/// Segmented control: equal-height adjacent options sharing one border.
pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    let font = FontId::proportional(13.0);
    let widths: Vec<f32> = options
        .iter()
        .map(|(_, t)| ui.painter().layout_no_wrap((*t).to_owned(), font.clone(), TEXT).size().x + 16.0)
        .collect();
    let total: f32 = widths.iter().sum();
    let (outer, _) = ui.allocate_exact_size(Vec2::new(total, 24.0), egui::Sense::hover());
    ui.painter().rect_filled(outer, CornerRadius::same(RADIUS), BG_FIELD);
    let mut x = outer.left();
    for ((opt, label), w) in options.iter().zip(&widths) {
        let rect = egui::Rect::from_min_size(egui::pos2(x, outer.top()), Vec2::new(*w, outer.height()));
        let resp = ui.interact(rect, ui.scope_id().with(("seg", label)), egui::Sense::click());
        let on = *value == *opt;
        if on {
            ui.painter().rect_filled(rect.shrink(2.0), CornerRadius::same(RADIUS), BG_ACTIVE);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect.shrink(2.0), CornerRadius::same(RADIUS), BG_HOVER);
        }
        let color = if on { Color32::WHITE } else { TEXT_DIM };
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, *label, font.clone(), color);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, *label));
        if resp.clicked() && !on {
            *value = *opt;
            changed = true;
        }
        x += w;
    }
    ui.painter().rect_stroke(outer, CornerRadius::same(RADIUS), Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);
    changed
}

/// Selectable list row for the model browser: full-width, left accent bar when selected.
pub fn list_row(ui: &mut egui::Ui, selected: bool, title: &str, detail: &str, tag_color: Color32) -> egui::Response {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 26.0), egui::Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, CornerRadius::ZERO, ACCENT_DIM);
        p.rect_filled(
            egui::Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height())),
            CornerRadius::ZERO,
            ACCENT_HOVER,
        );
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius::ZERO, BG_HOVER);
    }
    // Small square type marker.
    let marker = egui::Rect::from_center_size(egui::pos2(rect.left() + 12.0, rect.center().y), Vec2::splat(7.0));
    p.rect_filled(marker, CornerRadius::ZERO, tag_color);
    p.text(
        egui::pos2(rect.left() + 24.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.5),
        if selected { Color32::WHITE } else { TEXT },
    );
    p.text(
        egui::pos2(rect.right() - 8.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        detail,
        FontId::proportional(12.0),
        TEXT_DIM,
    );
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem, true, selected, format!("{title}, {detail}")));
    resp
}

/// Text-only action ("+ Add load").
pub fn link_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let resp =
        ui.add(egui::Label::new(egui::RichText::new(text).color(ACCENT_HOVER).size(13.0)).sense(egui::Sense::click()));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Frame for floating viewport overlays (legend, view tools): square, hairline border.
pub fn overlay_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(0x1A, 0x1B, 0x1E, 235))
        .stroke(Stroke::new(1.0, BORDER_STRONG))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(8, 6))
}

/// Document-style tab strip: the active tab is filled with the panel colour and open at
/// the bottom, so it joins the content below; inactive tabs sit flat on the bar.
/// Returns the index clicked.
pub fn tab_strip(ui: &mut egui::Ui, tabs: &[(&str, bool)], active: usize) -> Option<usize> {
    let font = FontId::proportional(13.5);
    let h = ui.available_height();
    let bottom = ui.max_rect().bottom();
    let mut clicked = None;
    for (i, (label, enabled)) in tabs.iter().enumerate() {
        let w = ui.painter().layout_no_wrap((*label).to_owned(), font.clone(), TEXT).size().x + 32.0;
        let sense = if *enabled { egui::Sense::click() } else { egui::Sense::hover() };
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w.max(96.0), h), sense);
        let rect =
            egui::Rect::from_min_max(egui::pos2(rect.left(), rect.top() + 5.0), egui::pos2(rect.right(), bottom));
        let on = i == active;
        let p = ui.painter();
        if on {
            p.rect_filled(rect, CornerRadius::ZERO, BG_APP);
            let s = Stroke::new(1.0, BORDER_STRONG);
            p.vline(rect.left(), rect.y_range(), s);
            p.vline(rect.right(), rect.y_range(), s);
            p.hline(rect.x_range(), rect.top(), s);
            p.hline(rect.left()..=rect.right(), rect.top(), Stroke::new(2.0, ACCENT));
        } else if resp.hovered() && *enabled {
            p.rect_filled(rect.shrink2(Vec2::new(1.0, 0.0)), CornerRadius::ZERO, BG_HOVER);
        }
        let color = if !enabled {
            TEXT_FAINT
        } else if on {
            Color32::WHITE
        } else if resp.hovered() {
            TEXT
        } else {
            TEXT_DIM
        };
        p.text(rect.center(), egui::Align2::CENTER_CENTER, *label, font.clone(), color);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, *enabled, on, *label));
        if resp.clicked() && *enabled && !on {
            clicked = Some(i);
        }
        ui.add_space(1.0);
    }
    clicked
}
