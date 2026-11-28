//! Start-up splash: the logo and name, a loading bar naming what is being loaded, and
//! above them a live demo: a printed hook breaking-tested by StrainVue's own solver.
//!
//! The demo is not a recording. Running it is one of the start-up tasks: it starts the
//! solver's thread pool and touches every stage of a breaking test (supports, assembly,
//! preconditioner, ramp), so the first real test of the session starts warm.

use super::*;
use crate::theme::{self, BORDER, TEXT, TEXT_DIM, TEXT_FAINT};
use eframe::egui::{Align2, CornerRadius, FontId, Id, Order};
use std::sync::mpsc::Sender;
use std::time::Instant;
use sv_core::loadtest::{Step, StepEvent};

/// Size of the splash card, and of the window while it is the splash.
pub const SIZE: [f32; 2] = [780.0, 488.0];

/// Shortest time the splash stays up, so a fast start does not flash it.
const MIN_SHOW: f32 = 0.6;
const FADE: f32 = 0.25;

pub(super) const COPYRIGHT: &str = "© 2026 Philipp Henning Buß";
pub(super) const AUTHOR_URL: &str = "https://github.com/TheOriUHD";
pub(super) const PROJECT_URL: &str = "https://github.com/TheOriUHD/StrainVue";
/// How long the demo takes to ramp from no load to the break.
const DEMO_RAMP: f32 = 1.7;

const TASKS: [&str; 4] =
    ["Starting the graphics engine", "Loading the material library", "Looking for Gmsh", "Warming up the solver"];

enum Msg {
    /// Task `i` finished (with a short note, e.g. the Gmsh version).
    Done(usize, Option<String>),
    Demo(Box<Demo>),
}

struct Demo {
    mesh: Mesh,
    steps: Vec<Step>,
}

pub(super) struct Splash {
    start: Instant,
    rx: Receiver<Msg>,
    done: Vec<bool>,
    notes: Vec<Option<String>>,
    /// Shown fraction of the loading bar (eased towards the real one).
    bar: f32,
    renderer: Renderer,
    texture: Option<(egui::TextureId, (u32, u32))>,
    demo: Option<(Demo, Surface, Instant, f32)>,
    closing: Option<Instant>,
    /// Stay up until clicked (screenshots in tests).
    pub hold: bool,
    /// The window is the splash (borderless, card-sized), rather than the splash being
    /// drawn over a full-size window.
    pub windowed: bool,
}

impl Splash {
    pub fn new(ctx: &egui::Context, rs: &egui_wgpu::RenderState) -> Splash {
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::Builder::new()
            .name("strainvue-startup".into())
            .spawn(move || load(tx, c))
            .expect("start-up thread");
        Splash {
            start: Instant::now(),
            rx,
            done: vec![true, false, false, false],
            notes: vec![None; TASKS.len()],
            bar: 0.0,
            renderer: Renderer::new(rs.device.clone(), rs.queue.clone()),
            texture: None,
            demo: None,
            closing: None,
            hold: false,
            windowed: false,
        }
    }

    /// Draw the splash over the app. Returns false once it has faded out.
    pub fn show(&mut self, ctx: &egui::Context, rs: &egui_wgpu::RenderState) -> bool {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Done(i, note) => {
                    self.done[i] = true;
                    self.notes[i] = note;
                }
                Msg::Demo(d) => {
                    let surface = Surface::new(&d.mesh, FEATURE_ANGLE);
                    self.renderer.set_surface(&surface);
                    let peak = d.steps.iter().rev().find(|s| s.kg > 0.0);
                    let scale = peak.map_or(1.0, |s| {
                        let u: Vec<f64> = s.u.iter().map(|v| *v as f64).collect();
                        sv_render::auto_deform_scale(&u, surface.radius(), 0.07)
                    });
                    self.demo = Some((*d, surface, Instant::now(), scale));
                }
            }
        }
        let t = self.start.elapsed().as_secs_f32();
        let all_done = self.done.iter().all(|d| *d);
        // Gone as soon as start-up is done: the demo plays only while there is loading to wait for.
        let skip = ctx.input(|i| i.pointer.any_click() || i.key_pressed(egui::Key::Escape));
        let ready = !self.hold && all_done && t >= MIN_SHOW;
        if self.closing.is_none() && (skip || ready) {
            self.closing = Some(Instant::now());
        }
        let alpha = match self.closing {
            Some(c) => 1.0 - (c.elapsed().as_secs_f32() / FADE).min(1.0),
            None => (t / 0.18).min(1.0),
        };
        if alpha <= 0.0 && self.closing.is_some() {
            if let Some((id, _)) = self.texture.take() {
                rs.renderer.write().free_texture(&id);
            }
            return false;
        }
        let real = self.done.iter().filter(|d| **d).count() as f32 / TASKS.len() as f32;
        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        self.bar += (real - self.bar) * (1.0 - (-dt * 9.0).exp());

        let screen = ctx.content_rect();
        egui::Area::new(Id::unique("splash")).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            ui.set_opacity(alpha);
            // Swallow input meant for the app underneath.
            let _ = ui.allocate_rect(screen, Sense::click_and_drag());
            let p = ui.painter().clone();
            let r = CornerRadius::same(10);
            let card = if self.windowed {
                // The window is the card; the system draws its shadow.
                screen
            } else {
                p.rect_filled(screen, 0.0, Color32::from_rgb(0x10, 0x11, 0x13));
                let size = Vec2::new(SIZE[0].min(screen.width() - 48.0), SIZE[1].min(screen.height() - 48.0));
                let card = Rect::from_center_size(screen.center(), size);
                // Soft shadow under the card.
                for k in 1..=6 {
                    let e = k as f32 * 3.0;
                    p.rect_filled(card.expand(e), CornerRadius::same(10 + k * 3), Color32::from_black_alpha(14));
                }
                card
            };
            p.rect_filled(card, r, theme::BG_BAR);

            // Top: the live demo.
            let view = Rect::from_min_size(card.min, Vec2::new(card.width(), (card.height() * 0.64).round()));
            self.draw_demo(ui, rs, view);
            p.hline(view.x_range(), view.bottom(), Stroke::new(1.0, BORDER));

            // Bottom: logo, name, loading bar.
            let inner =
                Rect::from_min_max(view.left_bottom() + Vec2::new(36.0, 28.0), card.max - Vec2::new(36.0, 28.0));
            let mark = Rect::from_min_size(inner.min, Vec2::splat(50.0));
            logo(&p, mark);
            p.text(
                Pos2::new(mark.right() + 16.0, mark.top() - 4.0),
                Align2::LEFT_TOP,
                "StrainVue",
                FontId::proportional(31.0),
                Color32::WHITE,
            );
            p.text(
                Pos2::new(mark.right() + 17.0, mark.bottom() + 2.0),
                Align2::LEFT_BOTTOM,
                "Structural simulation for real parts",
                FontId::proportional(12.5),
                TEXT_DIM,
            );
            p.text(
                Pos2::new(inner.right(), mark.top() + 4.0),
                Align2::RIGHT_TOP,
                format!("Version {}", env!("CARGO_PKG_VERSION")),
                FontId::monospace(11.5),
                TEXT_FAINT,
            );

            // Loading bar with the task running now.
            let bar = Rect::from_min_max(
                Pos2::new(inner.left(), inner.bottom() - 3.0),
                Pos2::new(inner.right(), inner.bottom()),
            );
            let current = self.done.iter().position(|d| !d);
            let label = match current {
                Some(i) => format!("{}…", TASKS[i]),
                None => "Ready".to_string(),
            };
            p.text(bar.left_top() - Vec2::new(0.0, 9.0), Align2::LEFT_BOTTOM, label, FontId::proportional(12.0), TEXT);
            let note = self.notes.iter().rev().flatten().next().cloned().unwrap_or_default();
            p.text(
                bar.right_top() - Vec2::new(0.0, 9.0),
                Align2::RIGHT_BOTTOM,
                note,
                FontId::proportional(12.0),
                TEXT_FAINT,
            );
            p.rect_filled(bar, CornerRadius::same(2), theme::BG_ACTIVE);
            let fill = Rect::from_min_size(bar.min, Vec2::new(bar.width() * self.bar.clamp(0.0, 1.0), bar.height()));
            p.rect_filled(fill, CornerRadius::same(2), theme::ACCENT);
            if current.is_some() {
                // A glint running along the filled part: busy, not stuck.
                let g = ((ui.input(|i| i.time) * 0.9).fract() as f32) * fill.width();
                let glint = Rect::from_center_size(Pos2::new(fill.left() + g, bar.center().y), Vec2::new(40.0, 3.0))
                    .intersect(fill);
                if glint.width() > 0.0 {
                    p.rect_filled(glint, CornerRadius::same(2), Color32::from_white_alpha(70));
                }
            }
            p.text(
                Pos2::new(inner.right(), mark.bottom() + 2.0),
                Align2::RIGHT_BOTTOM,
                COPYRIGHT,
                FontId::proportional(11.5),
                TEXT_FAINT,
            );
            p.rect_stroke(card, r, Stroke::new(1.0, theme::BORDER_STRONG), egui::StrokeKind::Inside);
        });
        ctx.request_repaint();
        true
    }

    fn draw_demo(&mut self, ui: &egui::Ui, rs: &egui_wgpu::RenderState, view: Rect) {
        let p = ui.painter();
        let ppp = ui.ctx().pixels_per_point();
        let px = ((view.width() * ppp) as u32, (view.height() * ppp) as u32);
        let Some((demo, surface, since, scale)) = &self.demo else {
            // The solver is still warming up: the backdrop, and a quiet note.
            p.rect_filled(view, CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }, Color32::from_rgb(0x23, 0x25, 0x29));
            p.text(view.center(), Align2::CENTER_CENTER, "Preparing demo…", FontId::proportional(12.0), TEXT_FAINT);
            return;
        };
        let steps = &demo.steps;
        let last = steps.last().map_or(0.0, |s| s.kg);
        // Load rises with an ease-in-out to the break, then holds.
        let tt = (since.elapsed().as_secs_f32() / DEMO_RAMP).clamp(0.0, 1.0);
        let e = tt * tt * (3.0 - 2.0 * tt);
        let m = e as f64 * last;
        let i = steps.partition_point(|s| s.kg <= m).saturating_sub(1).min(steps.len() - 1);
        let j = (i + 1).min(steps.len() - 1);
        let f = if j > i && steps[j].kg > steps[i].kg {
            ((m - steps[i].kg) / (steps[j].kg - steps[i].kg)) as f32
        } else {
            0.0
        };
        let (a, b) = (&steps[i], &steps[j]);
        let disp: Vec<[f32; 3]> = surface
            .node
            .iter()
            .map(|&n| {
                let n = 3 * n as usize;
                [0, 1, 2].map(|c| a.u[n + c] + f * (b.u[n + c] - a.u[n + c]))
            })
            .collect();
        self.renderer.set_displacement(Some(&disp));
        let util: Vec<f32> = surface
            .node
            .iter()
            .map(|&n| a.utilisation[n as usize] + f * (b.utilisation[n as usize] - a.utilisation[n as usize]))
            .collect();
        self.renderer.set_scalar(&util);
        let mut camera = Camera::fit(surface.center(), surface.radius() * 1.12);
        // A slow turn around the part.
        let yaw = -58.0 + 14.0 * (self.start.elapsed().as_secs_f64() * 0.35).sin();
        camera.set_view(yaw, 16.0);
        let params = ViewParams {
            camera,
            deform_scale: *scale,
            color: ColorMode::Contour { min: 0.0, max: 1.0, bands: 10 },
            clip: None,
            show_edges: true,
            background: theme::linear(theme::VIEW_TOP),
            background_bottom: theme::linear(theme::VIEW_BOTTOM),
            show_grid: true,
            hardware: sv_render::HardwareMode::Solid,
            layers: None,
            infill: None,
        };
        let tex = self.renderer.render(px, &params).clone();
        let mut er = rs.renderer.write();
        let id = match self.texture {
            Some((id, s)) if s == px => id,
            Some((id, _)) => {
                er.update_egui_texture_from_wgpu_texture(&rs.device, &tex, wgpu::FilterMode::Linear, id);
                self.texture = Some((id, px));
                id
            }
            None => {
                let id = er.register_native_texture(&rs.device, &tex, wgpu::FilterMode::Linear);
                self.texture = Some((id, px));
                id
            }
        };
        drop(er);
        egui::Image::new((id, view.size()))
            .corner_radius(CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 })
            .paint_at(ui, view);

        // HUD, as in the app's breaking test.
        let st = if f > 0.5 { b } else { a };
        let failed = steps.iter().find(|s| s.event != StepEvent::Holding).is_some_and(|s| m >= s.kg * 0.9999);
        let broken = steps.iter().find(|s| s.event == StepEvent::Break).is_some_and(|s| m >= s.kg * 0.9999);
        let hud = Rect::from_min_size(view.min + Vec2::new(16.0, 16.0), Vec2::new(176.0, 92.0));
        p.rect_filled(hud, CornerRadius::same(4), Color32::from_rgba_unmultiplied(0x14, 0x15, 0x18, 225));
        p.rect_stroke(hud, CornerRadius::same(4), Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);
        let x = hud.left() + 12.0;
        p.text(Pos2::new(x, hud.top() + 10.0), Align2::LEFT_TOP, "LOAD", FontId::proportional(10.5), TEXT_DIM);
        if tt < 1.0 {
            p.text(
                Pos2::new(x + 36.0, hud.top() + 10.0),
                Align2::LEFT_TOP,
                "● LIVE",
                FontId::proportional(10.5),
                theme::DANGER,
            );
        }
        p.text(
            Pos2::new(x, hud.top() + 24.0),
            Align2::LEFT_TOP,
            super::breaking::fmt_kg(m),
            FontId::proportional(22.0),
            if failed { theme::DANGER } else { Color32::WHITE },
        );
        let (word, col) = if broken {
            ("BREAKS", theme::DANGER)
        } else if failed {
            ("YIELDS", theme::DANGER)
        } else {
            ("HOLDING", theme::OK)
        };
        p.text(Pos2::new(x, hud.top() + 52.0), Align2::LEFT_TOP, word, FontId::proportional(11.5), col);
        let bar = Rect::from_min_size(Pos2::new(x, hud.top() + 72.0), Vec2::new(hud.width() - 24.0, 6.0));
        for k in 0..30 {
            let t0 = k as f32 / 30.0;
            let seg = Rect::from_min_max(
                Pos2::new(bar.left() + t0 * bar.width(), bar.top()),
                Pos2::new(bar.left() + (t0 + 1.0 / 30.0) * bar.width(), bar.bottom()),
            );
            p.rect_filled(seg, 0.0, super::ui::turbo_pub(t0));
        }
        let mx = bar.left() + (st.peak.min(1.0) as f32) * bar.width();
        p.vline(mx, bar.top() - 2.0..=bar.bottom() + 2.0, Stroke::new(2.0, Color32::WHITE));
        p.text(
            view.right_bottom() - Vec2::new(14.0, 12.0),
            Align2::RIGHT_BOTTOM,
            "Live demo · printed PA6-CF hook, breaking test",
            FontId::proportional(11.0),
            Color32::from_white_alpha(120),
        );
    }
}

/// The StrainVue mark: a cantilever bending under load, held by a wall, with the hot
/// spot where it is strained most (at the wall), on the app's blue.
/// The app icon ("Sv" in the stress colours), as shipped with the app.
pub const ICON_PNG: &[u8] = include_bytes!("../../../../packaging/icons/icon-256.png");

/// The StrainVue mark: the app icon, drawn in `r`.
pub(super) fn logo(p: &egui::Painter, r: Rect) {
    let ctx = p.ctx();
    let id = Id::unique("strainvue_logo");
    let tex = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)).or_else(|| {
        let icon = eframe::icon_data::from_png_bytes(ICON_PNG).ok()?;
        let img = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
        let t = ctx.load_texture("strainvue_logo", img, egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(id, t.clone()));
        Some(t)
    });
    if let Some(t) = tex {
        p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
}

/// The start-up tasks, in order, on their own thread.
fn load(tx: Sender<Msg>, ctx: egui::Context) {
    let send = |m: Msg| {
        let _ = tx.send(m);
        ctx.request_repaint();
    };
    // Materials: resolve every library entry once (parses and checks the data).
    let n = sv_core::materials::LIBRARY.iter().filter(|m| sv_core::materials::find(m.id).is_some()).count();
    send(Msg::Done(1, Some(format!("{n} materials"))));
    let gmsh = sv_geom::gmsh_version()
        .map(|v| format!("Gmsh {}", v.lines().next().unwrap_or("").trim()))
        .unwrap_or_else(|| "Gmsh not found: STEP import needs it".into());
    send(Msg::Done(2, Some(gmsh)));
    match demo() {
        Ok(d) => {
            let note = format!("{} steps solved", d.steps.len());
            send(Msg::Demo(Box::new(d)));
            send(Msg::Done(3, Some(note)));
        }
        Err(_) => send(Msg::Done(3, None)),
    }
}

/// A printed hook (J shape) held at the top, a weight on its tip, ramped to the break.
fn demo() -> anyhow::Result<Demo> {
    let (h, rad, h2, th, w) = (58.0, 13.0, 26.0, 6.5, 12.0);
    let len = h + std::f64::consts::PI * rad + h2;
    let mesh = sv_mesh::mapped_tet10([2, 56, 3], |q| {
        let s = q[1] * len;
        let (c, n) = if s <= h {
            ([0.0, h - s], [1.0, 0.0])
        } else if s <= h + std::f64::consts::PI * rad {
            let a = std::f64::consts::PI + (s - h) / rad;
            ([rad + rad * a.cos(), rad * a.sin()], [-a.cos(), -a.sin()])
        } else {
            ([2.0 * rad, s - h - std::f64::consts::PI * rad], [-1.0, 0.0])
        };
        let o = (q[0] - 0.5) * th;
        [c[0] + o * n[0], (q[2] - 0.5) * w, c[1] + o * n[1]]
    });
    let study = Study::from_toml(&format!(
        r#"
[geometry]
type = "box"
size = [1.0, 1.0, 1.0]
cells = [1, 1, 1]
[material]
name = "pa6-cf"
[[constraint]]
type = "fixed"
where = {{ plane = {{ axis = "z", value = {h} }} }}
[[load]]
type = "weight"
where = {{ plane = {{ axis = "z", value = {h2} }} }}
mass = 1.0
"#
    ))?;
    let mut steps = Vec::new();
    sv_core::loadtest::ramp_loads(
        &study,
        mesh.clone(),
        0.0,
        3.0,
        &mut |s| {
            steps.push(s);
            true
        },
        true,
    )?;
    Ok(Demo { mesh, steps })
}

#[cfg(test)]
mod tests {
    #[test]
    fn demo_solves_quickly() {
        let t = std::time::Instant::now();
        let d = super::demo().map_err(|e| format!("{e:#}")).unwrap();
        let last = d.steps.last().unwrap();
        eprintln!(
            "demo: {} nodes, {} steps, {:.2} s, last {:?} at {}",
            d.mesh.nodes.len(),
            d.steps.len(),
            t.elapsed().as_secs_f64(),
            last.event,
            last.kg
        );
        assert!(t.elapsed().as_secs_f64() < 1.0);
    }
}
