//! The Settings window: General (appearance, start-up), Preferences (new projects,
//! recovery copies, the mesh cache) and Acceleration (where the solver runs, and what
//! hardware and runtimes StrainVue found).

use super::*;
use crate::settings::Settings;
use crate::theme::{self, TEXT, TEXT_DIM, TEXT_FAINT};
use eframe::egui::RichText;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Tab {
    #[default]
    General,
    Preferences,
    Acceleration,
}

/// A native backend's devices: (index, name, API).
type NativeDevices = Vec<(u32, String, String)>;

/// What the machine offers, found once in the background.
pub(super) struct Hardware {
    cores: usize,
    gpus: Vec<sv_gpu::DeviceInfo>,
    /// (backend name, its devices as (index, name, api)).
    native: Vec<(String, NativeDevices)>,
    native_errors: Vec<String>,
    gmsh: Option<(PathBuf, String)>,
}

fn find_hardware() -> Hardware {
    let (plugins, native_errors) = sv_plugin::discover();
    Hardware {
        cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
        gpus: sv_gpu::devices(),
        native: plugins
            .iter()
            .map(|p| (p.name.clone(), p.devices().into_iter().map(|d| (d.index, d.name, d.api)).collect()))
            .collect(),
        native_errors,
        gmsh: sv_geom::find_gmsh().map(|p| {
            let v = sv_geom::gmsh_version().unwrap_or_default();
            (p, v.lines().next().unwrap_or("").trim().to_string())
        }),
    }
}

#[derive(Default)]
pub(super) struct SettingsUi {
    pub open: bool,
    tab: Tab,
    hardware: Option<Hardware>,
    finding: Option<Receiver<Hardware>>,
    cache: Option<(u64, usize)>,
}

fn megabytes(b: u64) -> String {
    if b < 1 << 20 { format!("{} KB", b.div_ceil(1024)) } else { format!("{:.0} MB", b as f64 / 1048576.0) }
}

impl App {
    /// Apply the user's settings (the desktop app; tests keep the defaults).
    pub fn with_settings(mut self, cc: &eframe::CreationContext<'_>, settings: Settings) -> App {
        settings.apply(&cc.egui_ctx);
        self.ask_type_on_new = true;
        if settings.autosave {
            self.enable_autosave(None);
        }
        if settings.reopen_last
            && !self.in_project
            && let Some(p) = self.recent.iter().find(|p| p.exists()).cloned()
        {
            self.open_path(&p, &cc.egui_ctx);
        }
        self.settings = settings;
        self
    }

    /// For tests: whether Settings is open, and switch its tab ("General", "Preferences",
    /// "Acceleration"). Returns whether the hardware list is ready.
    pub fn settings_open(&self) -> bool {
        self.settings_ui.open
    }
    pub fn settings_tab(&mut self, name: &str) -> bool {
        self.settings_ui.tab = match name {
            "Preferences" => Tab::Preferences,
            "Acceleration" => Tab::Acceleration,
            _ => Tab::General,
        };
        self.settings_ui.hardware.is_some()
    }

    pub(super) fn open_settings(&mut self) {
        self.settings_ui.open = true;
        self.settings_ui.cache = None;
    }

    fn settings_changed(&mut self, ctx: &egui::Context) {
        self.settings.apply(ctx);
        self.settings.save();
    }

    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_ui.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(560.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(130.0);
                        ui.add_space(4.0);
                        for (t, label) in
                            [(Tab::General, "General"), (Tab::Preferences, "Preferences"), (Tab::Acceleration, "Acceleration")]
                        {
                            let on = self.settings_ui.tab == t;
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(126.0, 30.0), Sense::click());
                            let fill = if on {
                                theme::BG_ACTIVE
                            } else if resp.hovered() {
                                theme::BG_HOVER
                            } else {
                                Color32::TRANSPARENT
                            };
                            ui.painter().rect_filled(r, egui::CornerRadius::same(4), fill);
                            ui.painter().text(
                                r.left_center() + Vec2::new(10.0, 0.0),
                                egui::Align2::LEFT_CENTER,
                                label,
                                egui::FontId::proportional(13.5),
                                if on { Color32::WHITE } else { TEXT },
                            );
                            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, label));
                            if resp.clicked() {
                                self.settings_ui.tab = t;
                            }
                        }
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_width(400.0);
                        ui.set_min_height(380.0);
                        match self.settings_ui.tab {
                            Tab::General => self.settings_general(ui),
                            Tab::Preferences => self.settings_preferences(ui),
                            Tab::Acceleration => self.settings_acceleration(ui),
                        }
                    });
                });
            });
        if !open {
            self.settings_ui.open = false;
        }
    }

    fn settings_general(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        theme::section(ui, "Appearance");
        let mut scale = (self.settings.ui_scale * 100.0).round() as i32;
        theme::row(ui, "Interface size", |ui| {
            theme::segmented(ui, &mut scale, &[(90, "90 %"), (100, "100 %"), (110, "110 %"), (125, "125 %")])
        });
        if (scale as f32 / 100.0 - self.settings.ui_scale).abs() > 1e-3 {
            self.settings.ui_scale = scale as f32 / 100.0;
            self.settings_changed(&ctx);
        }
        ui.label(RichText::new("Text, panels and buttons; the 3D view stays sharp at any size.").size(12.0).color(TEXT_FAINT));
        theme::section(ui, "Start-up");
        let mut changed = false;
        changed |= ui.checkbox(&mut self.settings.show_splash, "Show the splash screen while StrainVue loads").changed();
        changed |= ui.checkbox(&mut self.settings.reopen_last, "Open the last project instead of the home screen").changed();
        if changed {
            self.settings_changed(&ctx);
        }
    }

    fn settings_preferences(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        theme::section(ui, "New projects");
        let mut size = self.settings.default_element_size;
        let changed = theme::row(ui, "Element size", |ui| {
            widgets::number(ui, &mut size, 0.0, |d| {
                d.range(0.0..=100.0).speed(0.05).custom_formatter(|v, _| {
                    if v == 0.0 { "automatic".into() } else { format!("{v:.2} mm") }
                })
            })
        });
        if changed {
            self.settings.default_element_size = size;
            self.settings_changed(&ctx);
        }
        ui.label(
            RichText::new("Smaller elements are more accurate and slower. Each project can change it under Place (Advanced).")
                .size(12.0)
                .color(TEXT_FAINT),
        );
        theme::section(ui, "Recovery");
        if ui.checkbox(&mut self.settings.autosave, "Keep a recovery copy of unsaved work").changed() {
            if self.settings.autosave {
                self.enable_autosave(None);
            } else {
                self.autosave.dir = None;
            }
            self.settings_changed(&ctx);
        }
        ui.label(RichText::new("After a crash, StrainVue offers to restore it.").size(12.0).color(TEXT_FAINT));
        theme::section(ui, "Mesh cache");
        let (bytes, n) = *self.settings_ui.cache.get_or_insert_with(sv_core::mesh_cache::usage);
        theme::row(ui, "In use", |ui| {
            ui.label(theme::value_text(format!("{} · {n} part{}", megabytes(bytes), if n == 1 { "" } else { "s" })))
        });
        ui.label(
            RichText::new("Meshed parts are kept, so opening one again skips meshing. Up to 512 MB; the oldest go first.")
                .size(12.0)
                .color(TEXT_FAINT),
        );
        if ui.add_enabled(n > 0, egui::Button::new("Clear the cache")).clicked() {
            let removed = sv_core::mesh_cache::clear();
            self.status = format!("Cleared {removed} cached mesh{}", if removed == 1 { "" } else { "es" });
            self.settings_ui.cache = None;
        }
    }

    fn settings_acceleration(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // Find the hardware once, off the UI thread (asking the graphics driver takes a moment).
        if self.settings_ui.hardware.is_none() && self.settings_ui.finding.is_none() {
            let (tx, rx) = channel();
            let c = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(find_hardware());
                c.request_repaint();
            });
            self.settings_ui.finding = Some(rx);
        }
        if let Some(rx) = &self.settings_ui.finding
            && let Ok(h) = rx.try_recv()
        {
            self.settings_ui.hardware = Some(h);
            self.settings_ui.finding = None;
        }
        let Some(hw) = &self.settings_ui.hardware else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Looking for graphics cards and runtimes…").color(TEXT_DIM));
            });
            return;
        };

        theme::section(ui, "The solver runs on");
        let mut choices: Vec<(String, String, String)> = vec![
            ("auto".into(), "Automatic".into(), "A dedicated graphics card when there is one, else the CPU".into()),
            ("cpu".into(), "CPU".into(), format!("{} cores", hw.cores)),
        ];
        for g in &hw.gpus {
            choices.push((format!("gpu:{}", g.index), g.name.clone(), format!("Graphics card · {}", g.backend)));
        }
        for (name, devs) in &hw.native {
            for (i, d, api) in devs {
                choices.push((format!("plugin:{name}:{i}"), d.clone(), format!("{api} runtime")));
            }
        }
        let mut pick = None;
        for (spec, title, hint) in &choices {
            let on = self.settings.solver_device == *spec;
            ui.horizontal(|ui| {
                if ui.radio(on, RichText::new(title).color(Color32::WHITE)).clicked() && !on {
                    pick = Some(spec.clone());
                }
                ui.label(RichText::new(hint).size(12.0).color(TEXT_DIM));
            });
        }
        if !choices.iter().any(|c| c.0 == self.settings.solver_device) {
            ui.label(
                RichText::new(format!("{} is not available here: Automatic is used.", self.settings.solver_device))
                    .size(12.0)
                    .color(theme::WARN),
            );
        }

        theme::section(ui, "CPU");
        let mut threads = self.settings.threads;
        let t_changed = theme::row(ui, "Solver threads", |ui| {
            widgets::number(ui, &mut threads, 0, |d| {
                d.range(0..=hw.cores.max(1)).custom_formatter(|v, _| {
                    if v == 0.0 { "all cores".into() } else { format!("{v:.0}") }
                })
            })
        });
        let running = rayon::current_num_threads();
        let wanted = if self.settings.threads == 0 { hw.cores } else { self.settings.threads };
        let note = if running == wanted {
            format!("{running} threads in use.")
        } else {
            format!("{running} threads in use now; {wanted} after a restart.")
        };
        ui.label(RichText::new(note).size(12.0).color(TEXT_FAINT));

        theme::section(ui, "Graphics cards");
        if hw.gpus.is_empty() {
            ui.label(RichText::new("None found: everything runs on the CPU.").color(TEXT_DIM));
        }
        for g in &hw.gpus {
            theme::row(ui, &format!("GPU {}", g.index), |ui| {
                ui.label(RichText::new(format!("{} · {} · {}", g.name, g.backend, g.kind)).size(12.5).color(TEXT))
            });
        }

        theme::section(ui, "Native runtimes (CUDA, HIP)");
        if hw.native.is_empty() {
            ui.label(
                RichText::new("None installed. The portable GPU path (Metal, Vulkan, DX12) is used instead.")
                    .size(12.5)
                    .color(TEXT_DIM),
            );
        }
        for (name, devs) in &hw.native {
            let what = devs.iter().map(|d| format!("{} ({})", d.1, d.2)).collect::<Vec<_>>().join(", ");
            theme::row(ui, name, |ui| ui.label(RichText::new(what).size(12.5).color(TEXT)));
        }
        for e in &hw.native_errors {
            ui.label(RichText::new(e).size(11.5).color(TEXT_FAINT));
        }

        theme::section(ui, "Mesher");
        match &hw.gmsh {
            Some((p, v)) => {
                theme::row(ui, "Gmsh", |ui| ui.label(RichText::new(v).size(12.5).color(TEXT)))
                    .on_hover_text(p.display().to_string());
            }
            None => {
                ui.label(RichText::new("Gmsh not found: STEP and STL import need it.").color(theme::WARN));
            }
        }

        let threads_changed = t_changed && threads != self.settings.threads;
        if threads_changed {
            self.settings.threads = threads;
        }
        let device_changed = pick.is_some();
        if let Some(p) = pick {
            self.settings.solver_device = p;
        }
        if threads_changed || device_changed {
            self.settings_changed(&ctx);
        }
    }
}
