//! The user's settings: kept in settings.json next to the recent-files list, read once at
//! start-up and written whenever one changes.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // General
    /// Size of everything in the window (1 = normal).
    pub ui_scale: f32,
    /// Show the splash with its demo while StrainVue starts.
    pub show_splash: bool,
    /// Open the project last worked on at start-up, instead of the home screen.
    pub reopen_last: bool,
    // Preferences
    /// Element size for new projects in mm (0 = automatic).
    pub default_element_size: f64,
    /// Keep a recovery copy of unsaved work, offered after a crash.
    pub autosave: bool,
    // Acceleration
    /// Where the solver runs when a project says "auto": `auto`, `cpu`, `gpu:<i>`,
    /// `plugin:<name>:<i>`.
    pub solver_device: String,
    /// Solver threads (0 = every core). Applies after a restart.
    pub threads: usize,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            ui_scale: 1.0,
            show_splash: true,
            reopen_last: false,
            default_element_size: 0.0,
            autosave: true,
            solver_device: "auto".into(),
            threads: 0,
        }
    }
}

/// The folder StrainVue keeps its own files in (recent files, settings, autosave).
pub fn config_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("APPDATA"))?;
    let base = PathBuf::from(home);
    Some(if cfg!(target_os = "macos") {
        base.join("Library/Application Support/StrainVue")
    } else if cfg!(windows) {
        base.join("StrainVue")
    } else {
        base.join(".config/strainvue")
    })
}

fn file() -> Option<PathBuf> {
    Some(config_dir()?.join("settings.json"))
}

impl Settings {
    /// The saved settings, or the defaults.
    pub fn load() -> Settings {
        file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
            .unwrap_or_default()
            .sanitised()
    }

    pub fn save(&self) {
        if let Some(f) = file() {
            if let Some(d) = f.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if let Ok(s) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(f, s);
            }
        }
    }

    fn sanitised(mut self) -> Settings {
        self.ui_scale = self.ui_scale.clamp(0.75, 1.5);
        self.default_element_size = self.default_element_size.clamp(0.0, 1e4);
        self
    }

    /// Apply what takes effect at once (the scale; the preferred solver device).
    pub fn apply(&self, ctx: &eframe::egui::Context) {
        ctx.set_zoom_factor(self.ui_scale);
        sv_core::set_preferred_device(Some(self.solver_device.clone()));
    }

    /// Size the solver's thread pool; only possible before the first solve, so at start-up.
    pub fn apply_threads(&self) {
        if self.threads > 0 {
            let _ = rayon::ThreadPoolBuilder::new().num_threads(self.threads).build_global();
        }
    }
}
