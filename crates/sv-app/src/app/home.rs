//! The home screen: a sidebar, a start bar, a gallery of the examples with rendered
//! previews, and the recent projects as a table.
//!
//! Previews are rendered once per file: a background thread opens each study and meshes
//! it (meshes of CAD files come from the disk cache after the first time), and the main
//! thread renders one preview per frame into a texture.

use super::*;
use crate::theme::{self, BORDER, BORDER_STRONG, TEXT, TEXT_DIM, TEXT_FAINT};
use eframe::egui::{Align2, CornerRadius, FontId, RichText};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::Sender;
use sv_core::project as proj;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum HomeView {
    #[default]
    Home,
    Examples,
    Recent,
}

/// What the gallery and table show about a file.
#[derive(Clone, Default)]
struct Info {
    title: String,
    tag: &'static str,
    description: String,
}

enum Preview {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}

#[derive(Default)]
pub(super) struct Home {
    pub view: HomeView,
    to_worker: Option<Sender<PathBuf>>,
    from_worker: Option<Receiver<(PathBuf, Info, Option<Mesh>)>>,
    asked: HashSet<PathBuf>,
    info: HashMap<PathBuf, Info>,
    previews: HashMap<PathBuf, Preview>,
    to_render: VecDeque<(PathBuf, Mesh)>,
    renderer: Option<Renderer>,
}

/// Title, kind and a one-line story for a study file.
fn describe(path: &Path, study: &Study) -> Info {
    let stem = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let mut title = study.study.name.trim().to_string();
    if title.is_empty() {
        title = proj::name_of(path);
    }
    if let Some(c) = title.chars().next() {
        title = c.to_uppercase().collect::<String>() + &title[c.len_utf8()..];
    }
    let tag = match study.study.analysis {
        Analysis::Modal => "Vibration",
        Analysis::Buckling => "Buckling",
        Analysis::Thermal => "Thermal",
        Analysis::Static if study.process.is_some() => "3D printed",
        Analysis::Static if stem.contains("joint") || stem.contains("preload") => "Bolted joint",
        Analysis::Static if study.load_test.is_some() || stem.contains("loadtest") => "Load test",
        Analysis::Static => "Stress",
    };
    // Example files start with a comment saying what they show.
    let mut description = String::new();
    if let Ok(text) = std::fs::read_to_string(path)
        && !proj::is_project(path)
    {
        for line in text.lines() {
            let Some(c) = line.strip_prefix('#') else { break };
            let c = c.trim();
            if c.is_empty() || c.starts_with("Run") || c.starts_with("Units") || c.starts_with("StrainVue study") {
                continue;
            }
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(c);
        }
    }
    Info { title, tag, description }
}

/// Background thread: open and mesh each file it is sent.
fn worker(rx: Receiver<PathBuf>, tx: Sender<(PathBuf, Info, Option<Mesh>)>, ctx: egui::Context) {
    for path in rx {
        let (info, mesh) = match proj::open(&path) {
            Ok(p) => {
                let info = describe(&path, &p.study);
                let mesh = match p.mesh {
                    Some(mut m) => {
                        sv_core::apply_splits(&mut m, &p.study.mesh.splits);
                        Some(sv_core::place_mesh(m, &p.study.placement))
                    }
                    None => sv_core::build_mesh(&p.study, &p.base).ok(),
                };
                (info, mesh)
            }
            Err(_) => (Info { title: proj::name_of(&path), tag: "Project", description: String::new() }, None),
        };
        if tx.send((path, info, mesh)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn tag_color(tag: &str) -> Color32 {
    match tag {
        "Vibration" => Color32::from_rgb(0x8E, 0x6B, 0xE0),
        "Buckling" => Color32::from_rgb(0xE0, 0xA6, 0x3B),
        "Thermal" => Color32::from_rgb(0xE5, 0x6A, 0x4F),
        "3D printed" => Color32::from_rgb(0x4C, 0xB7, 0x82),
        "Bolted joint" => Color32::from_rgb(0x5A, 0xB4, 0xD6),
        "Load test" => Color32::from_rgb(0xF0, 0x8C, 0x28),
        _ => theme::ACCENT_HOVER,
    }
}

/// "12 KB", "1.4 MB".
fn fmt_size(b: u64) -> String {
    if b < 1024 * 1024 { format!("{} KB", b.div_ceil(1024)) } else { format!("{:.1} MB", b as f64 / 1048576.0) }
}

/// "Just now", "3 hours ago", "Yesterday", "Nov 24".
fn fmt_when(t: std::time::SystemTime) -> String {
    let now = std::time::SystemTime::now();
    let Ok(ago) = now.duration_since(t) else { return "Just now".into() };
    let s = ago.as_secs();
    if s < 90 {
        return "Just now".into();
    }
    if s < 3600 {
        return format!("{} minutes ago", s / 60);
    }
    if s < 86400 {
        let h = s / 3600;
        return if h == 1 { "An hour ago".into() } else { format!("{h} hours ago") };
    }
    if s < 2 * 86400 {
        return "Yesterday".into();
    }
    // Calendar date (UTC), from days since 1970 (Howard Hinnant's civil_from_days).
    let days = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86400) as i64;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {d}", months[(m - 1) as usize])
}

impl App {
    /// Every preview asked for has been rendered (or failed). For tests.
    pub fn home_previews_done(&self) -> bool {
        !self.home.asked.is_empty()
            && self.home.to_render.is_empty()
            && !self.home.previews.values().any(|p| matches!(p, Preview::Loading))
    }

    /// Ask for previews of these files (once each).
    fn want_previews(&mut self, paths: &[PathBuf], ctx: &egui::Context) {
        if self.home.to_worker.is_none() {
            let (tx, rx) = channel();
            let (rtx, rrx) = channel();
            let c = ctx.clone();
            let _ = std::thread::Builder::new().name("strainvue-previews".into()).spawn(move || worker(rx, rtx, c));
            self.home.to_worker = Some(tx);
            self.home.from_worker = Some(rrx);
        }
        for p in paths {
            if self.home.asked.insert(p.clone()) {
                self.home.previews.insert(p.clone(), Preview::Loading);
                if let Some(tx) = &self.home.to_worker {
                    let _ = tx.send(p.clone());
                }
            }
        }
    }

    /// Take finished meshes and render one preview per frame.
    fn preview_tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.home.from_worker {
            for (path, info, mesh) in rx.try_iter() {
                self.home.info.insert(path.clone(), info);
                match mesh {
                    Some(m) => self.home.to_render.push_back((path, m)),
                    None => {
                        self.home.previews.insert(path, Preview::Failed);
                    }
                }
            }
        }
        let Some((path, mesh)) = self.home.to_render.pop_front() else { return };
        let rs = &self.render_state;
        let r = self.home.renderer.get_or_insert_with(|| Renderer::new(rs.device.clone(), rs.queue.clone()));
        let surface = Surface::new(&mesh, FEATURE_ANGLE);
        r.set_surface(&surface);
        r.set_displacement(None);
        let mut camera = Camera::fit(surface.center(), surface.radius() * 1.02);
        camera.set_view(menu::HOME.0, 24.0);
        let params = ViewParams {
            camera,
            deform_scale: 0.0,
            color: ColorMode::Plain,
            clip: None,
            show_edges: true,
            background: theme::linear(theme::VIEW_TOP),
            background_bottom: theme::linear(theme::VIEW_BOTTOM),
            show_grid: false,
            hardware: sv_render::HardwareMode::Solid,
            layers: None,
            infill: None,
        };
        r.render((640, 400), &params);
        let preview = match r.read_rgba() {
            Ok((w, h, px)) => {
                let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px);
                Preview::Ready(ctx.load_texture(path.display().to_string(), img, egui::TextureOptions::LINEAR))
            }
            Err(_) => Preview::Failed,
        };
        self.home.previews.insert(path, preview);
        if !self.home.to_render.is_empty() {
            ctx.request_repaint();
        }
    }

    pub(super) fn home_screen(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let rect = ui.max_rect();
        let p = ui.painter().clone();
        p.rect_filled(rect, 0.0, theme::BG_APP);

        let examples: Vec<PathBuf> = super::ui::find_examples()
            .into_iter()
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(".svs.toml")))
            .collect();
        let is_example = |p: &PathBuf| p.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "examples");
        let recent: Vec<PathBuf> =
            self.recent.iter().filter(|p| !is_example(p) && p.exists()).cloned().collect();
        let all: Vec<PathBuf> = examples.iter().chain(recent.iter()).cloned().collect();
        self.want_previews(&all, &ctx);
        self.preview_tick(&ctx);

        // Sidebar.
        let side = Rect::from_min_max(rect.min, Pos2::new(rect.left() + 232.0, rect.bottom()));
        p.rect_filled(side, 0.0, theme::BG_BAR);
        p.vline(side.right(), side.y_range(), Stroke::new(1.0, BORDER));
        let mut open: Option<PathBuf> = None;
        {
            let mut s = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(side.shrink2(Vec2::new(16.0, 18.0)))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            s.horizontal(|ui| {
                let (mark, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                super::splash::logo(ui.painter(), mark);
                ui.add_space(6.0);
                ui.label(RichText::new("StrainVue").size(19.0).family(theme::semibold()).color(Color32::WHITE));
            });
            s.add_space(22.0);
            for (v, label, count) in [
                (HomeView::Home, "Home", None),
                (HomeView::Examples, "Examples", Some(examples.len())),
                (HomeView::Recent, "Recent", Some(recent.len())),
            ] {
                let on = self.home.view == v;
                let (r, resp) = s.allocate_exact_size(Vec2::new(s.available_width(), 34.0), Sense::click());
                let fill = if on {
                    theme::BG_ACTIVE
                } else if resp.hovered() {
                    theme::BG_HOVER
                } else {
                    Color32::TRANSPARENT
                };
                s.painter().rect_filled(r, CornerRadius::same(5), fill);
                s.painter().text(
                    r.left_center() + Vec2::new(12.0, 0.0),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(13.5),
                    if on { Color32::WHITE } else { TEXT },
                );
                if let Some(n) = count {
                    s.painter().text(
                        r.right_center() - Vec2::new(12.0, 0.0),
                        Align2::RIGHT_CENTER,
                        n.to_string(),
                        FontId::proportional(12.0),
                        TEXT_FAINT,
                    );
                }
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, label));
                if resp.clicked() {
                    self.home.view = v;
                }
                s.add_space(2.0);
            }
            s.add_space(18.0);
            s.label(RichText::new("OPEN RECENT").size(11.0).color(TEXT_FAINT));
            s.add_space(4.0);
            if recent.is_empty() {
                s.label(RichText::new("Nothing yet").size(12.5).color(TEXT_FAINT));
            }
            for p in recent.iter().take(6) {
                let r = s.add(
                    egui::Label::new(RichText::new(proj::name_of(p)).size(12.5).color(TEXT_DIM))
                        .truncate()
                        .sense(Sense::click()),
                );
                if r.on_hover_text(p.display().to_string()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                {
                    open = Some(p.clone());
                }
            }
        }
        // Sidebar footer: Settings, version, About.
        let srow = Rect::from_min_size(Pos2::new(side.left() + 16.0, side.bottom() - 96.0), Vec2::new(side.width() - 32.0, 34.0));
        let sresp = ui.interact(srow, egui::Id::unique("home_settings"), Sense::click());
        if sresp.hovered() {
            p.rect_filled(srow, CornerRadius::same(5), theme::BG_HOVER);
        }
        super::widgets::gear(&p, srow.left_center() + Vec2::new(18.0, 0.0), 7.0, TEXT_DIM);
        p.text(srow.left_center() + Vec2::new(34.0, 0.0), Align2::LEFT_CENTER, "Settings", FontId::proportional(13.5), TEXT);
        sresp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Settings"));
        if sresp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.open_settings();
        }
        // Sidebar footer.
        let foot = Pos2::new(side.left() + 16.0, side.bottom() - 18.0);
        p.text(
            foot - Vec2::new(0.0, 18.0),
            Align2::LEFT_BOTTOM,
            format!("Version {}", env!("CARGO_PKG_VERSION")),
            FontId::proportional(11.5),
            TEXT_FAINT,
        );
        let about = p.text(foot, Align2::LEFT_BOTTOM, "About StrainVue", FontId::proportional(11.5), TEXT_DIM);
        let resp = ui.interact(about, egui::Id::unique("home_about"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, "About StrainVue"));
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.show_about = true;
        }

        // Main area.
        let main = Rect::from_min_max(Pos2::new(side.right() + 1.0, rect.top()), rect.max);
        let mut m = ui.new_child(egui::UiBuilder::new().max_rect(main).layout(egui::Layout::top_down(egui::Align::Min)));
        m.set_clip_rect(main);
        egui::ScrollArea::vertical().id_salt("home_scroll").auto_shrink([false, false]).show(&mut m, |ui| {
            let w = main.width();
            let pad = 40.0;
            let inner_w = (w - 2.0 * pad).max(300.0);
            ui.add_space(26.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(inner_w);
                    match self.home.view {
                        HomeView::Home => {
                            self.home_start(ui, &ctx, &mut open);
                            ui.add_space(30.0);
                            self.home_heading(ui, "Examples", Some(HomeView::Examples));
                            self.home_gallery(ui, &examples, Some(4), &mut open);
                            ui.add_space(30.0);
                            self.home_heading(ui, "Recent", (recent.len() > 5).then_some(HomeView::Recent));
                            self.home_table(ui, &recent, Some(5), &mut open);
                        }
                        HomeView::Examples => {
                            self.home_heading(ui, "Examples", None);
                            ui.label(
                                RichText::new("Ready-made studies to open, run and change. Each one is a plain text file next to the app.")
                                    .color(TEXT_DIM),
                            );
                            ui.add_space(12.0);
                            self.home_gallery(ui, &examples, None, &mut open);
                        }
                        HomeView::Recent => {
                            self.home_heading(ui, "Recent", None);
                            self.home_table(ui, &recent, None, &mut open);
                        }
                    }
                    ui.add_space(40.0);
                });
            });
        });
        if let Some(p) = open {
            self.open_path(&p, &ctx);
        }
    }

    fn home_heading(&mut self, ui: &mut egui::Ui, title: &str, more: Option<HomeView>) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(18.0).family(theme::semibold()).color(Color32::WHITE));
            if let Some(v) = more {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let r = ui.add(
                        egui::Label::new(RichText::new("View all").size(13.0).color(theme::ACCENT_HOVER))
                            .sense(Sense::click()),
                    );
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.home.view = v;
                    }
                });
            }
        });
        ui.add_space(10.0);
    }

    /// Greeting, the start bar, and the drop target.
    fn home_start(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, open: &mut Option<PathBuf>) {
        ui.label(RichText::new("Welcome to StrainVue").size(26.0).family(theme::semibold()).color(Color32::WHITE));
        ui.label(
            RichText::new("Import a part, hold it, load it, and see whether it holds. Or watch it break.").color(TEXT_DIM),
        );
        ui.add_space(18.0);

        let w = ui.available_width();
        let (band, _) = ui.allocate_exact_size(Vec2::new(w, 124.0), Sense::hover());
        let p = ui.painter();
        // A faint stress-colour sweep behind the start bar, like a result fading in.
        let mut mesh = egui::Mesh::default();
        let stops = [
            Color32::from_rgb(0x30, 0x12, 0x8C),
            Color32::from_rgb(0x1E, 0x7F, 0xE8),
            Color32::from_rgb(0x1F, 0xC8, 0x9A),
            Color32::from_rgb(0xD8, 0xD2, 0x2C),
            Color32::from_rgb(0xF0, 0x6A, 0x1C),
            Color32::from_rgb(0xC8, 0x1E, 0x24),
        ];
        let n = stops.len() - 1;
        for (i, c) in stops.iter().enumerate() {
            let x = band.left() + band.width() * i as f32 / n as f32;
            let top = c.gamma_multiply(0.30);
            let bottom = c.gamma_multiply(0.06);
            mesh.colored_vertex(Pos2::new(x, band.top()), top);
            mesh.colored_vertex(Pos2::new(x, band.bottom()), bottom);
        }
        for i in 0..n as u32 {
            let a = 2 * i;
            mesh.add_triangle(a, a + 1, a + 2);
            mesh.add_triangle(a + 1, a + 3, a + 2);
        }
        p.add(egui::Shape::mesh(mesh));
        p.rect_stroke(band, CornerRadius::same(8), Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);

        // The start bar: four big actions.
        let drop_w = (band.width() * 0.26).clamp(200.0, 300.0);
        let bar = Rect::from_min_max(band.min + Vec2::new(18.0, 18.0), Pos2::new(band.right() - drop_w - 30.0, band.bottom() - 18.0));
        p.rect_filled(bar, CornerRadius::same(8), Color32::from_rgba_unmultiplied(0x14, 0x15, 0x18, 235));
        p.rect_stroke(bar, CornerRadius::same(8), Stroke::new(1.0, BORDER_STRONG), egui::StrokeKind::Inside);
        let first_example = super::ui::find_examples()
            .into_iter()
            .find(|p| p.file_name().is_some_and(|n| n == "bracket-loadtest.svs.toml"));
        let actions: [(&str, &str, u8); 4] = [
            ("New project", "Start empty", 0),
            ("Import part…", "STEP, IGES, STL, 3MF", 1),
            ("Open project…", ".strainvue files", 2),
            ("Try an example", "Bracket breaking test", 3),
        ];
        let tile_w = (bar.width() - 16.0) / actions.len() as f32;
        for (i, (title, hint, which)) in actions.into_iter().enumerate() {
            let r = Rect::from_min_size(
                bar.min + Vec2::new(8.0 + tile_w * i as f32, 8.0),
                Vec2::new(tile_w - 6.0, bar.height() - 16.0),
            );
            let resp = ui.interact(r, egui::Id::unique(("home_action", which)), Sense::click());
            let p = ui.painter();
            if resp.hovered() {
                p.rect_filled(r, CornerRadius::same(6), theme::BG_HOVER);
            }
            let icon = Rect::from_min_size(r.left_center() + Vec2::new(12.0, -15.0), Vec2::splat(30.0));
            let primary = which == 0;
            p.rect_filled(icon, CornerRadius::same(6), if primary { theme::ACCENT } else { theme::BG_ACTIVE });
            let c = icon.center();
            let s = Stroke::new(1.6, Color32::WHITE);
            match which {
                0 => {
                    p.line_segment([c - Vec2::new(6.0, 0.0), c + Vec2::new(6.0, 0.0)], s);
                    p.line_segment([c - Vec2::new(0.0, 6.0), c + Vec2::new(0.0, 6.0)], s);
                }
                1 => {
                    // A cube.
                    let q = 6.0;
                    p.rect_stroke(
                        Rect::from_center_size(c + Vec2::new(-1.5, 1.5), Vec2::splat(2.0 * q)),
                        CornerRadius::ZERO,
                        s,
                        egui::StrokeKind::Middle,
                    );
                    p.line_segment([c + Vec2::new(-7.5, -4.5), c + Vec2::new(-4.5, -7.5)], s);
                    p.line_segment([c + Vec2::new(4.5, -4.5), c + Vec2::new(7.5, -7.5)], s);
                    p.line_segment([c + Vec2::new(-4.5, -7.5), c + Vec2::new(7.5, -7.5)], s);
                    p.line_segment([c + Vec2::new(7.5, -7.5), c + Vec2::new(7.5, 4.5)], s);
                    p.line_segment([c + Vec2::new(4.5, 7.5), c + Vec2::new(7.5, 4.5)], s);
                }
                2 => {
                    // A folder.
                    let f = Rect::from_center_size(c + Vec2::new(0.0, 1.5), Vec2::new(16.0, 11.0));
                    p.rect_stroke(f, CornerRadius::same(1), s, egui::StrokeKind::Middle);
                    p.line_segment([f.left_top() + Vec2::new(0.0, 0.0), f.left_top() + Vec2::new(5.0, -3.0)], s);
                    p.line_segment([f.left_top() + Vec2::new(5.0, -3.0), f.left_top() + Vec2::new(8.0, 0.0)], s);
                }
                _ => {
                    // A crack: the breaking test.
                    let pts = [
                        c + Vec2::new(-2.0, -8.0),
                        c + Vec2::new(2.0, -2.0),
                        c + Vec2::new(-2.0, 2.0),
                        c + Vec2::new(2.0, 8.0),
                    ];
                    p.line_segment([pts[0], pts[1]], Stroke::new(1.6, theme::PICK));
                    p.line_segment([pts[1], pts[2]], Stroke::new(1.6, theme::PICK));
                    p.line_segment([pts[2], pts[3]], Stroke::new(1.6, theme::PICK));
                }
            }
            p.text(
                Pos2::new(icon.right() + 12.0, r.center().y - 9.0),
                Align2::LEFT_CENTER,
                title,
                FontId::new(14.0, theme::semibold()),
                Color32::WHITE,
            );
            p.text(Pos2::new(icon.right() + 12.0, r.center().y + 9.0), Align2::LEFT_CENTER, hint, FontId::proportional(12.0), TEXT_DIM);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                match which {
                    0 => self.new_project(),
                    1 => self.import_dialog(ctx),
                    2 => self.run_pending(project::Pending::Open(None), ctx),
                    _ => *open = first_example.clone(),
                }
            }
        }

        // Drop target.
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let drop = Rect::from_min_max(Pos2::new(band.right() - drop_w - 18.0, band.top() + 18.0), band.max - Vec2::splat(18.0));
        let p = ui.painter();
        p.rect_filled(drop, CornerRadius::same(8), Color32::from_rgba_unmultiplied(0x14, 0x15, 0x18, if hovering { 250 } else { 200 }));
        let col = if hovering { theme::ACCENT_HOVER } else { BORDER_STRONG };
        // Dashed outline.
        let pts = [drop.left_top(), drop.right_top(), drop.right_bottom(), drop.left_bottom(), drop.left_top()];
        for w in pts.windows(2) {
            p.extend(egui::Shape::dashed_line(&[w[0], w[1]], Stroke::new(1.2, col), 6.0, 4.0));
        }
        p.text(drop.center() - Vec2::new(0.0, 10.0), Align2::CENTER_CENTER, "Drop a part here", FontId::new(14.0, theme::semibold()), Color32::WHITE);
        p.text(
            drop.center() + Vec2::new(0.0, 10.0),
            Align2::CENTER_CENTER,
            "or a .strainvue project, anywhere",
            FontId::proportional(12.0),
            TEXT_DIM,
        );
    }

    /// Cards with a rendered preview, a kind tag, a title and what the study shows.
    fn home_gallery(&mut self, ui: &mut egui::Ui, files: &[PathBuf], limit: Option<usize>, open: &mut Option<PathBuf>) {
        let w = ui.available_width();
        let gap = 16.0;
        let cols = ((w + gap) / (250.0 + gap)).floor().max(1.0) as usize;
        let card_w = (w - gap * (cols as f32 - 1.0)) / cols as f32;
        let img_h = (card_w * 0.6).round();
        let card_h = img_h + 92.0;
        // On the home view: one full row.
        let shown: Vec<&PathBuf> = files.iter().take(if limit.is_some() { cols } else { usize::MAX }).collect();
        for row in shown.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for path in row {
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                    let p = ui.painter();
                    let hover = resp.hovered();
                    p.rect_filled(r, CornerRadius::same(8), theme::BG_BAR);
                    let img = Rect::from_min_size(r.min, Vec2::new(card_w, img_h));
                    match self.home.previews.get(*path) {
                        Some(Preview::Ready(t)) => {
                            egui::Image::new((t.id(), img.size()))
                                .corner_radius(CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 })
                                .paint_at(ui, img);
                        }
                        other => {
                            p.rect_filled(img, CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, Color32::from_rgb(0x2A, 0x2D, 0x32));
                            let msg = if matches!(other, Some(Preview::Failed)) { "No preview" } else { "Rendering…" };
                            p.text(img.center(), Align2::CENTER_CENTER, msg, FontId::proportional(12.0), TEXT_FAINT);
                        }
                    }
                    let info = self.home.info.get(*path).cloned().unwrap_or_else(|| Info {
                        title: proj::name_of(path),
                        tag: "",
                        description: String::new(),
                    });
                    if !info.tag.is_empty() {
                        let g = p.layout_no_wrap(info.tag.to_string(), FontId::proportional(11.5), Color32::WHITE);
                        let chip = Rect::from_min_size(img.min + Vec2::new(10.0, 10.0), g.size() + Vec2::new(26.0, 8.0));
                        p.rect_filled(chip, CornerRadius::same(4), Color32::from_rgba_unmultiplied(0x10, 0x11, 0x13, 225));
                        p.circle_filled(chip.left_center() + Vec2::new(9.0, 0.0), 3.0, tag_color(info.tag));
                        p.galley(chip.min + Vec2::new(17.0, 4.0), g, Color32::WHITE);
                    }
                    let text_x = r.left() + 14.0;
                    p.text(
                        Pos2::new(text_x, img.bottom() + 12.0),
                        Align2::LEFT_TOP,
                        &info.title,
                        FontId::new(14.0, theme::semibold()),
                        Color32::WHITE,
                    );
                    let mut job = egui::text::LayoutJob::simple(
                        info.description.clone(),
                        FontId::proportional(12.0),
                        TEXT_DIM,
                        card_w - 28.0,
                    );
                    job.wrap.max_rows = 3;
                    job.wrap.overflow_character = Some('…');
                    let g = ui.fonts_mut(|f| f.layout_job(job));
                    p.galley(Pos2::new(text_x, img.bottom() + 34.0), g, TEXT_DIM);
                    p.rect_stroke(
                        r,
                        CornerRadius::same(8),
                        Stroke::new(1.0, if hover { theme::ACCENT } else { BORDER }),
                        egui::StrokeKind::Inside,
                    );
                    let title = info.title.clone();
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{title}, example")));
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        *open = Some((*path).clone());
                    }
                }
            });
            ui.add_space(gap);
        }
    }

    /// Recent projects as a table: name (with a small preview), folder, when, size.
    fn home_table(&mut self, ui: &mut egui::Ui, files: &[PathBuf], limit: Option<usize>, open: &mut Option<PathBuf>) {
        if files.is_empty() {
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
            ui.painter().rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);
            ui.painter().text(
                r.center(),
                Align2::CENTER_CENTER,
                "Projects you save show up here.",
                FontId::proportional(13.0),
                TEXT_FAINT,
            );
            return;
        }
        let w = ui.available_width();
        let cols = [0.0, 0.46, 0.72, 0.88];
        let x = |k: usize, r: Rect| r.left() + 16.0 + (w - 32.0) * cols[k];
        let (head, _) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::hover());
        let p = ui.painter();
        for (k, h) in ["NAME", "FOLDER", "OPENED", "SIZE"].iter().enumerate() {
            p.text(Pos2::new(x(k, head) + if k == 0 { 56.0 } else { 0.0 }, head.center().y), Align2::LEFT_CENTER, *h, FontId::proportional(11.0), TEXT_FAINT);
        }
        p.hline(head.x_range(), head.bottom(), Stroke::new(1.0, BORDER));
        for path in files.iter().take(limit.unwrap_or(usize::MAX)) {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 56.0), Sense::click());
            let p = ui.painter();
            if resp.hovered() {
                p.rect_filled(r, CornerRadius::same(4), theme::BG_HOVER);
            }
            let thumb = Rect::from_min_size(Pos2::new(x(0, r), r.center().y - 17.0), Vec2::new(44.0, 34.0));
            match self.home.previews.get(path) {
                Some(Preview::Ready(t)) => {
                    egui::Image::new((t.id(), thumb.size())).corner_radius(CornerRadius::same(3)).paint_at(ui, thumb);
                }
                _ => {
                    p.rect_filled(thumb, CornerRadius::same(3), theme::BG_ACTIVE);
                }
            }
            let p = ui.painter();
            p.text(
                Pos2::new(thumb.right() + 12.0, r.center().y - 8.0),
                Align2::LEFT_CENTER,
                proj::name_of(path),
                FontId::proportional(13.5),
                Color32::WHITE,
            );
            let kind = self.home.info.get(path).map_or("", |i| i.tag);
            p.text(
                Pos2::new(thumb.right() + 12.0, r.center().y + 9.0),
                Align2::LEFT_CENTER,
                if kind.is_empty() { "StrainVue project".to_string() } else { format!("StrainVue project · {kind}") },
                FontId::proportional(11.5),
                TEXT_FAINT,
            );
            let dir = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
            p.text(Pos2::new(x(1, r), r.center().y), Align2::LEFT_CENTER, super::ui::short_dir(&dir), FontId::proportional(12.5), TEXT_DIM);
            let meta = std::fs::metadata(path).ok();
            let when = meta.as_ref().and_then(|m| m.modified().ok()).map(fmt_when).unwrap_or_default();
            p.text(Pos2::new(x(2, r), r.center().y), Align2::LEFT_CENTER, when, FontId::proportional(12.5), TEXT_DIM);
            let size = meta.map(|m| fmt_size(m.len())).unwrap_or_default();
            p.text(Pos2::new(x(3, r), r.center().y), Align2::LEFT_CENTER, size, FontId::proportional(12.5), TEXT_DIM);
            p.hline(r.x_range(), r.bottom(), Stroke::new(1.0, BORDER));
            let name = proj::name_of(path);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.clone()));
            if resp.on_hover_text(path.display().to_string()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *open = Some(path.clone());
            }
        }
    }
}
