//! The top bar: a desktop menu bar (File, Edit, View, Analysis, Help), the project name,
//! and the two run buttons. Every command lives in a menu with its shortcut, so nothing is
//! only reachable through a hidden key or a floating button.

use super::*;
use crate::theme::{self, TEXT_DIM, TEXT_FAINT};
use eframe::egui::RichText;

/// The delete key as it is labelled on the keyboard.
const DELETE_KEY: &str = if cfg!(target_os = "macos") { "⌫" } else { "Del" };

/// "⌘S" on macOS, "Ctrl+S" elsewhere.
fn cmd(key: &str) -> String {
    if cfg!(target_os = "macos") { format!("⌘{key}") } else { format!("Ctrl+{key}") }
}
fn shift_cmd(key: &str) -> String {
    if cfg!(target_os = "macos") { format!("⇧⌘{key}") } else { format!("Ctrl+Shift+{key}") }
}

/// A menu entry with its shortcut on the right.
fn item(ui: &mut egui::Ui, enabled: bool, text: &str, shortcut: &str) -> bool {
    ui.add_enabled(enabled, egui::Button::new(text).shortcut_text(RichText::new(shortcut).color(TEXT_FAINT))).clicked()
}

/// A checkable menu entry.
fn check(ui: &mut egui::Ui, on: bool, text: &str, shortcut: &str) -> bool {
    use egui::AtomExt as _;
    // The tick sits in a fixed-width column so ticked and unticked entries line up.
    let tick = RichText::new(if on { "✓" } else { " " }).atom_size(Vec2::new(14.0, 14.0));
    ui.add(egui::Button::new((tick, text)).shortcut_text(RichText::new(shortcut).color(TEXT_FAINT))).clicked()
}

/// The default three-quarter view: from the front-left corner, looking down at the
/// isometric angle (atan(1/√2) = 35.26°), so it is a true isometric in orthographic.
pub(super) const HOME: (f64, f64) = (-135.0, 35.264);

/// Standard views: (menu label, key, yaw, pitch).
pub(super) const VIEWS: [(&str, &str, f64, f64); 7] = [
    ("Home", "0", HOME.0, HOME.1),
    ("Front", "1", -90.0, 0.0),
    ("Back", "⌘1", 90.0, 0.0),
    ("Right", "3", 0.0, 0.0),
    ("Left", "⌘3", 180.0, 0.0),
    ("Top", "7", -90.0, 90.0),
    ("Bottom", "⌘7", -90.0, -90.0),
];

pub(super) const ANALYSES: [(Analysis, &str, &str); 4] = [
    (Analysis::Static, "Stress", "Will it hold? Stresses, deflection and the breaking test: how much it carries before it fails."),
    (
        Analysis::Modal,
        "Vibration",
        "How does it vibrate? Its natural frequencies: the speeds at which a motor or a fan would make it shake hard.",
    ),
    (
        Analysis::Buckling,
        "Buckling",
        "Will it buckle? The push at which a slender part suddenly bows sideways, often long before the material breaks.",
    ),
    (
        Analysis::Thermal,
        "Thermal",
        "How hot does it get? Where heat flows, the temperatures it reaches, and the stress from expanding.",
    ),
];

/// Colour of each study type (badge, chooser).
pub(super) fn analysis_color(a: Analysis) -> Color32 {
    match a {
        Analysis::Static => theme::ACCENT_HOVER,
        Analysis::Modal => Color32::from_rgb(0x8E, 0x6B, 0xE0),
        Analysis::Buckling => Color32::from_rgb(0xE0, 0xA6, 0x3B),
        Analysis::Thermal => Color32::from_rgb(0xE5, 0x6A, 0x4F),
    }
}

impl App {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let bar = ui.max_rect();
        // Centre: what kind of study this project is (set when it was created).
        {
            let a = self.study.study.analysis;
            let (_, label, hint) = ANALYSES.iter().find(|x| x.0 == a).copied().unwrap_or(ANALYSES[0]);
            let text = format!("{label} study");
            let g = ui.painter().layout_no_wrap(text, egui::FontId::proportional(12.5), Color32::WHITE);
            let pill = Rect::from_center_size(bar.center(), g.size() + Vec2::new(30.0, 8.0));
            let resp = ui.interact(pill, egui::Id::unique("study_type_badge"), Sense::hover());
            let p = ui.painter();
            p.rect_filled(pill, egui::CornerRadius::same(12), theme::BG_FIELD);
            p.rect_stroke(pill, egui::CornerRadius::same(12), Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
            p.circle_filled(pill.left_center() + Vec2::new(12.0, 0.0), 3.5, analysis_color(a));
            p.galley(pill.left_top() + Vec2::new(21.0, 4.0), g, Color32::WHITE);
            resp.on_hover_text(format!("{hint}\nA project is one kind of study, chosen when it is created."));
        }
        let name = format!("{}{}", self.project_name, if self.dirty { " •" } else { "" });
        let tip = match &self.project_path {
            Some(p) => p.display().to_string(),
            None => "Not saved yet".into(),
        };

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(4.0);
            // Run: one menu for every way of solving, like a renderer's Render menu.
            // While a solve or the breaking test runs, Run becomes Stop.
            if self.ramp.running() || self.solving() {
                if theme::primary_button(ui, "Stop", true).on_hover_text("Stop (Esc)").clicked() {
                    if self.ramp.running() {
                        self.ramp.stop();
                    } else {
                        self.stop_solve();
                    }
                }
            } else {
                let label = if self.busy() { "Meshing…" } else { "Run  ▾" };
                let run = theme::primary_button(ui, label, true).on_hover_text(format!(
                    "Check {} · Breaking test {}",
                    cmd("Return"),
                    shift_cmd("Return")
                ));
                egui::Popup::menu(&run).show(|ui| self.run_menu(ui, &ctx));
            }
            // Settings: a gear beside Run.
            let (g, resp) = ui.allocate_exact_size(Vec2::new(28.0, 26.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(g, egui::CornerRadius::same(4), theme::BG_HOVER);
            }
            widgets::gear(ui.painter(), g.center(), 7.5, if resp.hovered() { Color32::WHITE } else { TEXT_DIM });
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Settings"));
            if resp.on_hover_text(format!("Settings ({})", cmd(","))).clicked() {
                self.open_settings();
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                // Logo: back to the home screen.
                let (mark, resp) = ui.allocate_exact_size(Vec2::new(22.0, 26.0), Sense::click());
                let m = Rect::from_center_size(mark.center(), Vec2::splat(if resp.hovered() { 21.0 } else { 19.0 }));
                super::splash::logo(ui.painter(), m);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Home"));
                if resp.on_hover_text("Home: projects and examples").clicked() {
                    self.request(project::Pending::Home, &ctx);
                }
                ui.add_space(4.0);
                if self.has_native_menu() {
                    // The menus are in the system menu bar; the project name sits by the logo.
                    ui.label(RichText::new(&name).size(12.5).color(Color32::WHITE)).on_hover_text(&tip);
                    return;
                }
                // Menu titles read as plain text until hovered or open, like a desktop menu bar.
                ui.spacing_mut().button_padding = Vec2::new(8.0, 4.0);
                let w = &mut ui.visuals_mut().widgets;
                w.inactive.weak_bg_fill = Color32::TRANSPARENT;
                w.inactive.bg_stroke = egui::Stroke::NONE;
                w.hovered.bg_stroke = egui::Stroke::NONE;
                w.active.bg_stroke = egui::Stroke::NONE;
                w.open.bg_stroke = egui::Stroke::NONE;
                for (title, which) in [("File", 0), ("Edit", 1), ("View", 2), ("Analysis", 3), ("Help", 4)] {
                    ui.menu_button(title, |ui| match which {
                        0 => self.file_menu(ui, &ctx),
                        1 => self.edit_menu(ui),
                        2 => self.view_menu(ui),
                        3 => self.analysis_menu(ui, &ctx),
                        _ => self.help_menu(ui),
                    });
                }
                ui.add_space(8.0);
                ui.label(RichText::new(&name).size(12.5).color(Color32::WHITE)).on_hover_text(&tip);
            });
        });
    }

    pub(super) fn start_breaking_test(&mut self, ctx: &egui::Context) {
        self.set_tool(Tool::Break, ctx);
        if self.ramp.steps.is_empty() && !self.ramp.running() {
            self.ramp_run(ctx);
        }
    }

    fn file_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.set_min_width(240.0);
        if item(ui, true, "New project", &cmd("N")) {
            self.request(project::Pending::New, ctx);
        }
        if item(ui, true, "Open…", &cmd("O")) {
            self.request(project::Pending::Open(None), ctx);
        }
        let recent = self.recent.clone();
        ui.add_enabled_ui(!recent.is_empty(), |ui| {
            ui.menu_button("Open recent", |ui| {
                for p in &recent {
                    if ui.button(sv_core::project::name_of(p)).on_hover_text(p.display().to_string()).clicked() {
                        self.request(project::Pending::Open(Some(p.clone())), ctx);
                    }
                }
            });
        });
        ui.separator();
        if item(ui, true, if self.has_part() { "Replace part…" } else { "Import part…" }, &cmd("I")) {
            self.import_dialog(ctx);
        }
        ui.separator();
        if item(ui, true, "Save", &cmd("S")) {
            self.save(false, ctx);
        }
        if item(ui, true, "Save as…", &shift_cmd("S")) {
            self.save(true, ctx);
        }
        ui.separator();
        ui.add_enabled_ui(self.model.is_some(), |ui| {
            ui.menu_button("Export", |ui| {
                ui.set_min_width(230.0);
                if ui.button("Image of the view (PNG)…").clicked() {
                    self.export_png(ctx);
                }
                if ui
                    .add_enabled(
                        self.results.is_some() || self.modal.is_some(),
                        egui::Button::new("Results for ParaView (VTU)…"),
                    )
                    .clicked()
                {
                    self.export_vtu(ctx);
                }
            });
        });
        ui.separator();
        if item(ui, true, "Settings…", &cmd(",")) {
            self.open_settings();
        }
        ui.separator();
        if item(ui, true, "Close project", &cmd("W")) {
            self.request(project::Pending::Home, ctx);
        }
    }

    fn edit_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(220.0);
        let ctx = ui.ctx().clone();
        if item(ui, self.history.can_undo(), "Undo", &cmd("Z")) {
            self.undo(&ctx);
        }
        if item(ui, self.history.can_redo(), "Redo", &shift_cmd("Z")) {
            self.redo(&ctx);
        }
        ui.separator();
        let sel = self.selected.filter(|&i| self.item_exists(i));
        let name = sel.map(|i| self.item_summary(i).0);
        if item(ui, sel.is_some(), &format!("Delete {}", name.as_deref().unwrap_or("selection")), DELETE_KEY)
            && let Some(i) = sel
        {
            self.remove_item(i);
        }
        if item(ui, sel.is_some() || !self.face_sel.is_empty(), "Deselect", "Esc") {
            self.deselect();
        }
        ui.separator();
        if item(ui, self.model.is_some(), "Add support…", "") {
            self.set_tool(Tool::Setup, &ui.ctx().clone());
            self.add_item(setup::Kind::Fixed, Vec::new());
        }
        if item(ui, self.model.is_some(), "Add load…", "") {
            self.set_tool(Tool::Setup, &ui.ctx().clone());
            self.add_item(setup::Kind::Weight, Vec::new());
        }
    }

    pub(super) fn deselect(&mut self) {
        self.selected = None;
        self.picking = false;
        self.lay_flat = false;
        self.face_sel.clear();
        self.probe = None;
    }

    fn view_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(220.0);
        if check(ui, !self.ortho, "Perspective", "5") {
            self.ortho = false;
        }
        if check(ui, self.ortho, "Orthographic", "5") {
            self.ortho = true;
        }
        ui.separator();
        if item(ui, self.model.is_some(), "Fit part in view", "F") {
            self.fit_view(None);
        }
        for (label, key, yaw, pitch) in VIEWS {
            if item(ui, self.model.is_some(), label, key) {
                self.fit_view(Some((yaw, pitch)));
            }
        }
        ui.separator();
        if check(ui, self.show_grid, "Floor grid", "G") {
            self.show_grid = !self.show_grid;
        }
        if check(ui, self.show_edges, "Edges", "E") {
            self.show_edges = !self.show_edges;
        }
        if check(ui, self.clip_on, "Section cut", "X") {
            self.clip_on = !self.clip_on;
        }
        ui.menu_button("Bolts", |ui| {
            for (mode, label) in [
                (sv_render::HardwareMode::Solid, "Solid"),
                (sv_render::HardwareMode::Transparent, "See-through"),
                (sv_render::HardwareMode::Hidden, "Hidden"),
            ] {
                if check(ui, self.hardware == mode, label, "") {
                    self.hardware = mode;
                }
            }
        });
    }

    fn analysis_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.set_min_width(260.0);
        self.run_menu(ui, ctx);
    }

    /// What can be run, each with why it cannot run yet.
    fn run_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.set_min_width(280.0);
        let missing = self.missing_text();
        let can_solve = self.model.is_some() && !self.busy() && !self.ramp.running();
        let check_ready = can_solve && missing.is_none();
        if item(ui, check_ready, "Check", &cmd("Return")) {
            self.solve(ctx);
            self.set_tool(Tool::Check, ctx);
        }
        let static_study = self.study.study.analysis == Analysis::Static;
        if item(ui, check_ready && static_study, "Breaking test", &shift_cmd("Return")) {
            self.start_breaking_test(ctx);
        }
        let reason = if self.busy() {
            Some("Solving…".to_string())
        } else if !static_study {
            missing.clone().or(Some("Breaking test needs a Stress analysis".into()))
        } else {
            missing
        };
        if let Some(r) = reason
            && !self.ramp.running()
        {
            ui.label(RichText::new(r).size(12.0).color(theme::WARN));
        }
        if self.ramp.running() {
            ui.separator();
            if item(ui, true, "Stop breaking test", "Esc") {
                self.ramp.stop();
            }
        } else if self.solving() {
            ui.separator();
            if item(ui, true, "Stop", "Esc") {
                self.stop_solve();
            }
        }
    }

    /// What still stops a run, in a few words.
    pub(super) fn missing_text(&self) -> Option<String> {
        if self.model.is_none() {
            return Some("Import a part first".into());
        }
        let held = !self.study.constraints.is_empty();
        let loaded = self.study.loads.iter().any(|l| !matches!(l, Load::Gravity { .. }));
        match self.study.study.analysis {
            // A part rings whether or not it is held.
            Analysis::Modal => None,
            Analysis::Thermal => {
                if self.study.thermal_bcs.is_empty() {
                    Some("Needs a temperature or a heat source: click a face".into())
                } else if self.study.thermal.stress && !held {
                    Some("Needs a support for the thermal stress (or turn it off)".into())
                } else {
                    None
                }
            }
            Analysis::Static | Analysis::Buckling => match (held, loaded) {
                (true, true) => None,
                (false, false) => Some("Needs a support and a load".into()),
                (false, true) => Some("Needs a support".into()),
                (true, false) => Some("Needs a load".into()),
            },
        }
    }

    /// Everything the Check needs is there.
    pub(super) fn can_check(&self) -> bool {
        self.model.is_some() && self.missing_text().is_none()
    }

    fn help_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(220.0);
        if item(ui, true, "Keyboard shortcuts", "?") {
            self.show_shortcuts = true;
        }
        ui.separator();
        if item(ui, true, "About StrainVue", "") {
            self.show_about = true;
        }
    }

    /// Switch the analysis: results of the old one no longer apply.
    #[doc(hidden)]
    pub fn set_analysis(&mut self, a: Analysis) {
        if self.study.study.analysis != a {
            self.study.study.analysis = a;
            self.dirty = true;
            self.on_study_changed();
        }
    }

    /// Single-key and ⌘ shortcuts that the menus list (tool keys live in `tools.rs`).
    pub(super) fn menu_keys(&mut self, ctx: &egui::Context) {
        // With the system menu bar, ⌘ shortcuts are the menus' key equivalents.
        let native = self.has_native_menu();
        let cmd_key = |k| !native && ctx.input(|i| i.modifiers.command && !i.modifiers.shift && i.key_pressed(k));
        let shift_cmd_key =
            |k| !native && ctx.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(k));
        if self.in_project {
            if cmd_key(egui::Key::S) {
                self.save(false, ctx);
            }
            if shift_cmd_key(egui::Key::S) {
                self.save(true, ctx);
            }
            // Text fields keep ⌘Z for their own text.
            if !ctx.egui_wants_keyboard_input() {
                if cmd_key(egui::Key::Z) {
                    self.undo(ctx);
                }
                if shift_cmd_key(egui::Key::Z) {
                    self.redo(ctx);
                }
            }
            if cmd_key(egui::Key::I) {
                self.import_dialog(ctx);
            }
            if cmd_key(egui::Key::W) {
                self.request(project::Pending::Home, ctx);
            }
            if cmd_key(egui::Key::Enter) && self.model.is_some() && !self.busy() {
                self.solve(ctx);
                self.set_tool(Tool::Check, ctx);
            }
            if shift_cmd_key(egui::Key::Enter)
                && self.ready_to_test()
                && !self.busy()
                && self.study.study.analysis == Analysis::Static
            {
                self.start_breaking_test(ctx);
            }
        }
        if cmd_key(egui::Key::Comma) {
            self.open_settings();
        }
        if cmd_key(egui::Key::O) {
            self.request(project::Pending::Open(None), ctx);
        }
        if cmd_key(egui::Key::N) {
            self.request(project::Pending::New, ctx);
        }
        if !self.in_project || ctx.egui_wants_keyboard_input() {
            return;
        }
        let plain = |k| ctx.input(|i| i.modifiers.is_none() && i.key_pressed(k));
        if self.model.is_some() {
            let ctrl = ctx.input(|i| i.modifiers.command && !i.modifiers.shift);
            for (key, yaw, pitch, opposite) in [
                (egui::Key::Num0, HOME.0, HOME.1, None),
                (egui::Key::Num1, -90.0, 0.0, Some((90.0, 0.0))),
                (egui::Key::Num3, 0.0, 0.0, Some((180.0, 0.0))),
                (egui::Key::Num7, -90.0, 90.0, Some((-90.0, -90.0))),
            ] {
                if ctx.input(|i| i.key_pressed(key)) && !ctx.input(|i| i.modifiers.shift || i.modifiers.alt) {
                    match (ctrl, opposite) {
                        (true, Some(o)) => self.fit_view(Some(o)),
                        (false, _) => self.fit_view(Some((yaw, pitch))),
                        _ => {}
                    }
                }
            }
            if plain(egui::Key::Num5) {
                self.ortho = !self.ortho;
            }
            if plain(egui::Key::F) {
                self.fit_view(None);
            }
        }
        if plain(egui::Key::G) {
            self.show_grid = !self.show_grid;
        }
        if plain(egui::Key::E) {
            self.show_edges = !self.show_edges;
        }
        if plain(egui::Key::X) {
            self.clip_on = !self.clip_on;
        }
        if plain(egui::Key::Escape) {
            if self.solving() {
                self.stop_solve();
            } else {
                self.deselect();
            }
        }
        if (plain(egui::Key::Backspace) || plain(egui::Key::Delete))
            && let Some(i) = self.selected.filter(|&i| self.item_exists(i))
        {
            self.remove_item(i);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Questionmark)) {
            self.show_shortcuts = !self.show_shortcuts;
        }
    }

    /// Help → About StrainVue.
    pub(super) fn about_window(&mut self, ctx: &egui::Context) {
        if !self.show_about {
            return;
        }
        let mut open = true;
        egui::Window::new("About StrainVue")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                    super::splash::logo(ui.painter(), r);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("StrainVue").size(22.0).family(theme::semibold()).color(Color32::WHITE));
                        ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(TEXT_DIM));
                    });
                });
                ui.add_space(8.0);
                ui.label(RichText::new("Structural simulation for real parts").color(theme::TEXT));
                ui.add_space(10.0);
                ui.hyperlink_to(
                    RichText::new(super::splash::COPYRIGHT).color(theme::ACCENT_HOVER),
                    super::splash::AUTHOR_URL,
                )
                .on_hover_text(super::splash::AUTHOR_URL);
                ui.hyperlink_to("Source code on GitHub", super::splash::PROJECT_URL);
                ui.add_space(6.0);
                ui.label(RichText::new("Licensed under the GNU GPL v3 or later.").size(12.0).color(TEXT_DIM));
                ui.add_space(4.0);
            });
        if !open {
            self.show_about = false;
        }
    }

    /// Help → Keyboard shortcuts.
    pub(super) fn shortcuts_window(&mut self, ctx: &egui::Context) {
        if !self.show_shortcuts {
            return;
        }
        let mut open = true;
        egui::Window::new("Keyboard shortcuts")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(420.0);
                let groups: [(&str, Vec<(String, &str)>); 4] = [
                    (
                        "Steps",
                        vec![
                            ("P".into(), "Place the part"),
                            ("T".into(), "Material"),
                            ("S".into(), "Set up supports and loads"),
                            ("M".into(), "Measure"),
                            ("C".into(), "Check"),
                            ("B".into(), "Breaking test"),
                        ],
                    ),
                    (
                        "Run",
                        vec![(cmd("Return"), "Check (solve once)"), (shift_cmd("Return"), "Start the breaking test")],
                    ),
                    (
                        "View",
                        vec![
                            ("Drag".into(), "Orbit"),
                            ("Right-drag / ⇧-drag".into(), "Pan"),
                            ("Scroll / pinch".into(), "Zoom"),
                            ("F".into(), "Fit the part"),
                            ("0  1  3  7".into(), "Home, front, right, top view"),
                            (
                                format!("{}1 3 7", if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" }),
                                "Back, left, bottom view",
                            ),
                            ("5".into(), "Perspective / orthographic"),
                            ("G  E  X".into(), "Grid, edges, section cut"),
                        ],
                    ),
                    (
                        "Project",
                        vec![
                            (cmd("N"), "New project"),
                            (cmd("O"), "Open"),
                            (cmd("I"), "Import or replace the part"),
                            (cmd("S"), "Save"),
                            (shift_cmd("S"), "Save as"),
                            (cmd("W"), "Close the project"),
                            (cmd("Z"), "Undo"),
                            (shift_cmd("Z"), "Redo"),
                            ("Esc".into(), "Deselect"),
                            (DELETE_KEY.into(), "Delete the selected support or load"),
                        ],
                    ),
                ];
                for (title, rows) in groups {
                    theme::section(ui, title);
                    for (k, what) in rows {
                        theme::row(ui, &k, |ui| ui.label(RichText::new(what).color(theme::TEXT)));
                    }
                }
                let _ = TEXT_DIM;
            });
        if !open {
            self.show_shortcuts = false;
        }
    }
}
