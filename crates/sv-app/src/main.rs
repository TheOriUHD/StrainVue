//! StrainVue desktop application.
// No console window behind the app on Windows (release builds).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use sv_app::app;

fn main() -> eframe::Result {
    // The window opens as the splash: borderless, card-sized, see-through around the
    // card. Once start-up is done it grows into the main window (`App::with_splash_window`).
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("StrainVue")
            .with_inner_size(app::splash::SIZE)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_icon(std::sync::Arc::new(
                eframe::icon_data::from_png_bytes(app::splash::ICON_PNG).unwrap_or_default(),
            )),
        centered: true,
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let initial = std::env::args().nth(1).map(std::path::PathBuf::from);
    sv_app::open_files::register();
    eframe::run_native(
        "StrainVue",
        options,
        Box::new(move |cc| Ok(Box::new({
            let app = app::App::new(cc, initial).with_splash_window(cc);
            #[cfg(target_os = "macos")]
            let app = app.with_native_menu(cc);
            app
        }))),
    )
}
