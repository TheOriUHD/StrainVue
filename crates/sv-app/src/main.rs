//! StrainVue desktop application.
// No console window behind the app on Windows (release builds).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use sv_app::app;
use sv_app::settings::Settings;

fn main() -> eframe::Result {
    let settings = Settings::load();
    settings.apply_threads();
    let icon = std::sync::Arc::new(eframe::icon_data::from_png_bytes(app::splash::ICON_PNG).unwrap_or_default());
    let viewport = if settings.show_splash {
        // The window opens as the splash: borderless, card-sized, see-through around the
        // card. Once start-up is done it grows into the main window (`App::with_splash_window`).
        eframe::egui::ViewportBuilder::default()
            .with_title("StrainVue")
            .with_inner_size(app::splash::SIZE)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_icon(icon)
    } else {
        eframe::egui::ViewportBuilder::default()
            .with_title("StrainVue")
            .with_inner_size(app::MAIN_SIZE)
            .with_min_inner_size(app::MAIN_MIN_SIZE)
            .with_icon(icon)
    };
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let initial = std::env::args().nth(1).map(std::path::PathBuf::from);
    sv_app::open_files::register();
    eframe::run_native(
        "StrainVue",
        options,
        Box::new(move |cc| {
            Ok(Box::new({
                let app = app::App::new(cc, initial);
                let app = if settings.show_splash { app.with_splash_window(cc) } else { app };
                let app = app.with_settings(cc, settings);
                #[cfg(target_os = "macos")]
                let app = app.with_native_menu(cc);
                app
            }))
        }),
    )
}
