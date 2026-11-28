//! The macOS menu bar. The menus are the same as the in-window ones (`menu.rs`): File,
//! Edit, View, Analysis, Help, plus the app menu and Window menu every Mac app has. The
//! ⌘ shortcuts are the menus' own key equivalents; single-key shortcuts (F, G, E…) stay
//! in the app, so typing in a field is never taken by a menu.
//!
//! Menu clicks arrive on a channel and are handled on the next frame, never inside
//! AppKit's menu tracking.

use super::*;
use muda::accelerator::Accelerator;
use muda::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use std::collections::HashMap;

pub(super) struct NativeMenu {
    _menu: Menu,
    rx: Receiver<String>,
    items: HashMap<&'static str, MenuItem>,
    checks: HashMap<&'static str, CheckMenuItem>,
    /// Last state pushed to AppKit, so unchanged items are not touched every frame.
    state: HashMap<&'static str, (bool, bool)>,
    recent: Submenu,
    recent_items: Vec<MenuItem>,
    recent_shown: Vec<PathBuf>,
}

fn acc(s: &str) -> Option<Accelerator> {
    s.parse().ok()
}

impl NativeMenu {
    pub fn new(ctx: &egui::Context) -> NativeMenu {
        let (tx, rx) = channel();
        let ctx2 = ctx.clone();
        let tx = std::sync::Mutex::new(tx);
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            if let Ok(tx) = tx.lock() {
                let _ = tx.send(e.id.0.clone());
            }
            ctx2.request_repaint();
        })));

        let mut items = HashMap::new();
        let mut checks = HashMap::new();
        let mut item = |id: &'static str, text: &str, a: &str| {
            let m = MenuItem::with_id(id, text, true, acc(a));
            items.insert(id, m.clone());
            m
        };
        let sep = PredefinedMenuItem::separator;

        let menu = Menu::new();
        let app = Submenu::new("StrainVue", true);
        let _ = app.append_items(&[
            &item("about", "About StrainVue", ""),
            &sep(),
            &item("shortcuts", "Keyboard Shortcuts", ""),
            &sep(),
            &PredefinedMenuItem::services(None),
            &sep(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &sep(),
            &item("quit", "Quit StrainVue", "CmdOrCtrl+Q"),
        ]);

        let recent = Submenu::new("Open Recent", true);
        let export = Submenu::new("Export", true);
        let _ = export.append_items(&[
            &item("export_png", "Image of the View (PNG)…", ""),
            &item("export_vtu", "Results for ParaView (VTU)…", ""),
        ]);
        let file = Submenu::new("File", true);
        let _ = file.append_items(&[
            &item("new", "New Project", "CmdOrCtrl+N"),
            &item("open", "Open…", "CmdOrCtrl+O"),
            &recent,
            &sep(),
            &item("import", "Import Part…", "CmdOrCtrl+I"),
            &sep(),
            &item("save", "Save", "CmdOrCtrl+S"),
            &item("save_as", "Save As…", "CmdOrCtrl+Shift+S"),
            &sep(),
            &export,
            &sep(),
            &item("close", "Close Project", "CmdOrCtrl+W"),
        ]);

        let edit = Submenu::new("Edit", true);
        let _ = edit.append_items(&[
            &item("undo", "Undo", "CmdOrCtrl+Z"),
            &item("redo", "Redo", "CmdOrCtrl+Shift+Z"),
            &sep(),
            &item("delete", "Delete Selection", ""),
            &item("deselect", "Deselect", ""),
            &sep(),
            &item("add_support", "Add Support…", ""),
            &item("add_load", "Add Load…", ""),
        ]);

        let mut check = |id: &'static str, text: &str| {
            let m = CheckMenuItem::with_id(id, text, true, false, None);
            checks.insert(id, m.clone());
            m
        };
        let views = Submenu::new("Standard Views", true);
        for (i, (label, _, _, _)) in menu::VIEWS.iter().enumerate() {
            let id: &'static str = ["view_0", "view_1", "view_2", "view_3", "view_4", "view_5", "view_6"][i];
            let _ = views.append(&item(id, label, ""));
        }
        let bolts = Submenu::new("Bolts", true);
        let _ = bolts.append_items(&[
            &check("bolts_solid", "Solid"),
            &check("bolts_see", "See-through"),
            &check("bolts_hidden", "Hidden"),
        ]);
        let view = Submenu::new("View", true);
        let _ = view.append_items(&[
            &check("persp", "Perspective"),
            &check("ortho", "Orthographic"),
            &sep(),
            &item("fit", "Fit Part in View", ""),
            &views,
            &sep(),
            &check("grid", "Floor Grid"),
            &check("edges", "Edges"),
            &check("section", "Section Cut"),
            &bolts,
            &sep(),
            &PredefinedMenuItem::fullscreen(None),
        ]);

        let analysis = Submenu::new("Analysis", true);
        let _ = analysis.append_items(&[
            &check("an_static", "Stress"),
            &check("an_modal", "Vibration"),
            &check("an_buckling", "Buckling"),
            &check("an_thermal", "Thermal"),
            &sep(),
            &item("check", "Check", "CmdOrCtrl+Enter"),
            &item("break", "Breaking Test", "CmdOrCtrl+Shift+Enter"),
            &item("stop", "Stop Breaking Test", ""),
        ]);

        let window = Submenu::new("Window", true);
        let _ = window.append_items(&[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::maximize(None),
            &sep(),
            &PredefinedMenuItem::bring_all_to_front(None),
        ]);
        let help = Submenu::new("Help", true);
        let _ = help.append_items(&[&item("shortcuts_help", "Keyboard Shortcuts", "")]);

        let _ = menu.append_items(&[&app, &file, &edit, &view, &analysis, &window, &help]);
        menu.init_for_nsapp();
        set_dock_icon();
        window.set_as_windows_menu_for_nsapp();
        help.set_as_help_menu_for_nsapp();

        NativeMenu {
            _menu: menu,
            rx,
            items,
            checks,
            state: HashMap::new(),
            recent,
            recent_items: Vec::new(),
            recent_shown: Vec::new(),
        }
    }

    fn set(&mut self, id: &'static str, enabled: bool, checked: bool) {
        if self.state.get(id) == Some(&(enabled, checked)) {
            return;
        }
        self.state.insert(id, (enabled, checked));
        if let Some(m) = self.items.get(id) {
            m.set_enabled(enabled);
        }
        if let Some(m) = self.checks.get(id) {
            m.set_enabled(enabled);
            m.set_checked(checked);
        }
    }
}

impl App {
    /// The desktop app on macOS: commands live in the system menu bar.
    pub fn with_native_menu(mut self, cc: &eframe::CreationContext<'_>) -> App {
        self.native_menu = Some(NativeMenu::new(&cc.egui_ctx));
        self
    }

    /// Bring the menus up to date (enabled, ticked, recent files) and run what was chosen.
    pub(super) fn native_menu_tick(&mut self, ctx: &egui::Context) {
        let Some(mut nm) = self.native_menu.take() else { return };
        let ids: Vec<String> = nm.rx.try_iter().collect();

        let proj = self.in_project;
        let model = self.model.is_some();
        let has_results = self.results.is_some() || self.modal.is_some();
        let sel = self.selected.is_some_and(|i| self.item_exists(i));
        let can_solve = model && !self.busy() && !self.ramp.running();
        let check_ready = can_solve && (self.missing_text().is_none() || self.study.study.analysis == Analysis::Modal);
        let stat = self.study.study.analysis == Analysis::Static;
        for (id, on) in [
            ("import", true),
            ("save", proj),
            ("save_as", proj),
            ("export_png", model),
            ("export_vtu", has_results),
            ("close", proj),
            ("undo", proj && self.history.can_undo()),
            ("redo", proj && self.history.can_redo()),
            ("delete", sel),
            ("deselect", sel || !self.face_sel.is_empty()),
            ("add_support", model),
            ("add_load", model),
            ("fit", model),
            ("check", check_ready),
            ("break", check_ready && stat),
            ("stop", self.ramp.running()),
        ] {
            nm.set(id, on, false);
        }
        for id in ["view_0", "view_1", "view_2", "view_3", "view_4", "view_5", "view_6"] {
            nm.set(id, model, false);
        }
        let a = self.study.study.analysis;
        for (id, on, en) in [
            ("persp", !self.ortho, proj),
            ("ortho", self.ortho, proj),
            ("grid", self.show_grid, proj),
            ("edges", self.show_edges, proj),
            ("section", self.clip_on, proj),
            ("bolts_solid", self.hardware == sv_render::HardwareMode::Solid, proj),
            ("bolts_see", self.hardware == sv_render::HardwareMode::Transparent, proj),
            ("bolts_hidden", self.hardware == sv_render::HardwareMode::Hidden, proj),
            ("an_static", a == Analysis::Static, proj),
            ("an_modal", a == Analysis::Modal, proj),
            ("an_buckling", a == Analysis::Buckling, proj),
            ("an_thermal", a == Analysis::Thermal, proj),
        ] {
            nm.set(id, en, on);
        }
        // Open Recent follows the recent list.
        if nm.recent_shown != self.recent {
            for m in nm.recent_items.drain(..) {
                let _ = nm.recent.remove(&m);
            }
            for (i, p) in self.recent.iter().enumerate() {
                let m = MenuItem::with_id(format!("recent_{i}"), sv_core::project::name_of(p), true, None);
                let _ = nm.recent.append(&m);
                nm.recent_items.push(m);
            }
            nm.recent.set_enabled(!self.recent.is_empty());
            nm.recent_shown = self.recent.clone();
        }
        self.native_menu = Some(nm);

        for id in ids {
            self.native_command(&id, ctx);
        }
    }

    fn native_command(&mut self, id: &str, ctx: &egui::Context) {
        use project::Pending;
        if let Some(i) = id.strip_prefix("recent_").and_then(|i| i.parse::<usize>().ok()) {
            if let Some(p) = self.recent.get(i).cloned() {
                self.request(Pending::Open(Some(p)), ctx);
            }
            return;
        }
        if let Some(i) = id.strip_prefix("view_").and_then(|i| i.parse::<usize>().ok()) {
            if let Some((_, _, yaw, pitch)) = menu::VIEWS.get(i) {
                self.fit_view(Some((*yaw, *pitch)));
            }
            return;
        }
        match id {
            "about" => self.show_about = true,
            "shortcuts" | "shortcuts_help" => self.show_shortcuts = true,
            "quit" => self.request(Pending::Quit, ctx),
            "new" => self.request(Pending::New, ctx),
            "open" => self.request(Pending::Open(None), ctx),
            "import" => self.import_dialog(ctx),
            "save" => self.save(false, ctx),
            "save_as" => self.save(true, ctx),
            "export_png" => self.export_png(ctx),
            "export_vtu" => self.export_vtu(ctx),
            "close" => self.request(Pending::Home, ctx),
            // ⌘Z in a text field is the field's own undo.
            "undo" if !ctx.egui_wants_keyboard_input() => self.undo(ctx),
            "redo" if !ctx.egui_wants_keyboard_input() => self.redo(ctx),
            "delete" => {
                if let Some(i) = self.selected.filter(|&i| self.item_exists(i)) {
                    self.remove_item(i);
                }
            }
            "deselect" => self.deselect(),
            "add_support" => {
                self.set_tool(Tool::Setup, ctx);
                self.add_item(setup::Kind::Fixed, Vec::new());
            }
            "add_load" => {
                self.set_tool(Tool::Setup, ctx);
                self.add_item(setup::Kind::Weight, Vec::new());
            }
            "persp" => self.ortho = false,
            "ortho" => self.ortho = true,
            "fit" => self.fit_view(None),
            "grid" => self.show_grid = !self.show_grid,
            "edges" => self.show_edges = !self.show_edges,
            "section" => self.clip_on = !self.clip_on,
            "bolts_solid" => self.hardware = sv_render::HardwareMode::Solid,
            "bolts_see" => self.hardware = sv_render::HardwareMode::Transparent,
            "bolts_hidden" => self.hardware = sv_render::HardwareMode::Hidden,
            "an_static" => self.set_analysis(Analysis::Static),
            "an_modal" => self.set_analysis(Analysis::Modal),
            "an_buckling" => self.set_analysis(Analysis::Buckling),
            "an_thermal" => self.set_analysis(Analysis::Thermal),
            "check" => {
                self.solve(ctx);
                self.set_tool(Tool::Check, ctx);
            }
            "break" => self.start_breaking_test(ctx),
            "stop" => self.ramp.stop(),
            _ => {}
        }
        // Check items toggle themselves in AppKit; the next tick sets them to the truth.
        if let Some(nm) = &mut self.native_menu {
            nm.state.clear();
        }
    }
}

/// The Dock icon. A packaged StrainVue.app gets it from its bundle; this also covers
/// running the bare program (a development build), which would show a blank placeholder.
fn set_dock_icon() {
    use objc2::AllocAnyThread;
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let data = objc2_foundation::NSData::with_bytes(include_bytes!("../../../../packaging/icons/icon-1024.png"));
    if let Some(img) = objc2_app_kit::NSImage::initWithData(objc2_app_kit::NSImage::alloc(), &data) {
        // SAFETY: called on the main thread with a valid image.
        unsafe { objc2_app_kit::NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&img)) };
    }
}
