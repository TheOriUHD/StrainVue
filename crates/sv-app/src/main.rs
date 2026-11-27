//! StrainVue desktop application.

use sv_app::app;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("StrainVue")
            .with_inner_size([1480.0, 920.0])
            .with_min_inner_size([900.0, 600.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let initial = std::env::args().nth(1).map(std::path::PathBuf::from);
    sv_app::open_files::register();
    eframe::run_native(
        "StrainVue",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, initial).with_splash(cc)))),
    )
}
