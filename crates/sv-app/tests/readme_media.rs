//! Frames for the README animations, rendered by the app itself at Retina resolution.
//! Run with packaging/readme/make-media.sh (it turns the frames into looping GIFs), or:
//!   STRAINVUE_MEDIA=<dir> STRAINVUE_PART=<a .strainvue with supports and loads> \
//!   cargo test --release -p sv-app --test readme_media -- --ignored --test-threads 1
//! Every scene is written as <dir>/<scene>/0000.png … and is made to loop seamlessly.

use eframe::egui::{Event, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::path::{Path, PathBuf};
use sv_app::app::{App, Tool};

const SIZE: [f32; 2] = [1440.0, 900.0];
const FPS: f32 = 30.0;
/// The view of the test part: its front, where the hooks are, from above.
const VIEW: (f64, f64) = (55.0, 28.0);

fn out(scene: &str) -> Option<PathBuf> {
    let d = Path::new(&std::env::var_os("STRAINVUE_MEDIA")?).join(scene);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Some(d)
}

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn harness(build: impl FnOnce(&mut eframe::CreationContext<'_>) -> App + 'static) -> Harness<'static, App> {
    Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / FPS)
        .with_max_steps(100_000)
        .wgpu()
        .build_eframe(build)
}

fn settle(h: &mut Harness<'static, App>) {
    for _ in 0..20_000 {
        h.step();
        if h.state().idle() {
            for _ in 0..6 {
                h.step();
            }
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("app did not settle");
}

/// One frame: step the app, render, save.
struct Rec {
    dir: PathBuf,
    n: usize,
}

impl Rec {
    fn frame(&mut self, h: &mut Harness<'static, App>) {
        h.step();
        let img = h.render().expect("render");
        img.save(self.dir.join(format!("{:04}.png", self.n))).unwrap();
        self.n += 1;
    }
    fn hold(&mut self, h: &mut Harness<'static, App>, frames: usize) {
        for _ in 0..frames {
            self.frame(h);
        }
    }
}

/// A frame count from the environment (for longer, non-looping takes), else the default.
fn frames(var: &str, default: usize) -> usize {
    std::env::var(var).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn ease(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn part() -> PathBuf {
    std::env::var_os("STRAINVUE_PART").map(PathBuf::from).unwrap_or_else(|| examples().join("bracket-loadtest.svs.toml"))
}

fn open(h: &mut Harness<'static, App>, p: &Path) {
    let ctx = h.ctx.clone();
    h.state_mut().open(p, &ctx);
    settle(h);
}

fn pointer(h: &mut Harness<'static, App>, p: Pos2) {
    h.event(Event::PointerMoved(p));
}

fn click(h: &mut Harness<'static, App>, p: Pos2) {
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
}

/// The breaking test: the load rises until the part breaks, the colours spreading from
/// where it fails; then it eases back for the loop, the camera still.
#[test]
#[ignore]
fn breaking_test() {
    let Some(dir) = out("breaking") else { return };
    let mut h = harness(|cc| App::new(cc, None));
    open(&mut h, &part());
    let ctx = h.ctx.clone();
    h.state_mut().media_start_breaking_test(&ctx);
    settle(&mut h);
    let (_, last) = h.state().breaking_shown();
    assert!(last > 0.0, "the breaking test ran");
    let (yaw0, pitch) = VIEW;
    let (up, top, down) = (
        frames("STRAINVUE_MEDIA_UP", 100),
        frames("STRAINVUE_MEDIA_TOP", 26),
        frames("STRAINVUE_MEDIA_DOWN", 34),
    );
    let total = up + top + down;
    let mut rec = Rec { dir, n: 0 };
    for i in 0..total {
        let m = if i < up {
            ease(i as f64 / up as f64)
        } else if i < up + top {
            1.0
        } else {
            1.0 - ease((i - up - top) as f64 / down as f64)
        };
        // A still camera: only the part changes, which keeps the GIF small.
        if i == 0 {
            h.state_mut().media_view(yaw0, pitch);
        }
        h.state_mut().media_breaking_at(m * last);
        rec.frame(&mut h);
    }
}

/// One check, the deformation exaggerated and animated (three cycles).
#[test]
#[ignore]
fn deformation() {
    let Some(dir) = out("deformation") else { return };
    let mut h = harness(|cc| App::new(cc, None));
    open(&mut h, &part());
    let ctx = h.ctx.clone();
    h.state_mut().media_check(&ctx);
    settle(&mut h);
    // Coloured by how far it moves; strength used stays low at the working load.
    h.get_by_label("Deflection").click();
    h.step();
    // No pointer in the picture.
    h.event(Event::PointerGone);
    h.state_mut().media_deform(1.6, true);
    // The animation runs one cycle per 1.6 s: 48 frames at 30 fps.
    let total = 3 * 48;
    let mut rec = Rec { dir, n: 0 };
    for i in 0..total {
        if i == 0 {
            h.state_mut().media_view(VIEW.0, VIEW.1);
        }
        rec.frame(&mut h);
    }
}

/// Measuring: hover a hole, pick it (its diameter), pick a face (the distance from the
/// hole's centre), clear, around again.
#[test]
#[ignore]
fn measuring() {
    let Some(dir) = out("measuring") else { return };
    let mut h = harness(|cc| App::new(cc, None));
    let ctx = h.ctx.clone();
    h.state_mut().import(&examples().join("bracket.step"), &ctx);
    settle(&mut h);
    h.state_mut().media_tool(Tool::Measure, &ctx);
    h.step();
    h.step();
    let holes = h.state().holes();
    let wall = holes.iter().find(|x| x.1[0].abs() > 0.9).expect("wall hole").0[0].clone();
    let base_top = h.state().region_facing([0.0, 0.0, 1.0], false).expect("base top");
    let hole_at = h.state().screen_point_of(&wall).unwrap();
    let face_at = h.state().screen_point_of(&base_top).unwrap();
    let empty = Pos2::new(1300.0, 820.0);
    let mut rec = Rec { dir, n: 0 };
    pointer(&mut h, empty);
    rec.hold(&mut h, 14);
    // Glide to the hole.
    for k in 1..=12 {
        let t = ease(k as f64 / 12.0) as f32;
        pointer(&mut h, empty + (hole_at - empty) * t);
        rec.frame(&mut h);
    }
    rec.hold(&mut h, 14);
    click(&mut h, hole_at);
    rec.hold(&mut h, 34);
    for k in 1..=12 {
        let t = ease(k as f64 / 12.0) as f32;
        pointer(&mut h, hole_at + (face_at - hole_at) * t);
        rec.frame(&mut h);
    }
    rec.hold(&mut h, 10);
    click(&mut h, face_at);
    rec.hold(&mut h, 60);
    // Clear by clicking empty space, back where it started.
    for k in 1..=12 {
        let t = ease(k as f64 / 12.0) as f32;
        pointer(&mut h, face_at + (empty - face_at) * t);
        rec.frame(&mut h);
    }
    click(&mut h, empty);
    rec.hold(&mut h, 8);
}

/// The splash: the live demo breaking test while StrainVue loads.
#[test]
#[ignore]
fn splash() {
    let Some(dir) = out("splash") else { return };
    let mut h = harness(|cc| {
        let mut app = App::new(cc, None).with_splash(cc);
        app.hold_splash();
        app
    });
    // Let the demo get solved, then record its ramp from the start.
    for _ in 0..400 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // The demo runs on real time, so this is a still, taken once it has broken.
    std::thread::sleep(std::time::Duration::from_millis(2500));
    for _ in 0..3 {
        h.step();
    }
    h.render().unwrap().save(dir.join("splash.png")).unwrap();
}

/// Stills: the home screen, the material step, the setup with supports and loads.
#[test]
#[ignore]
fn stills() {
    let Some(dir) = out("stills") else { return };
    let mut h = harness(|cc| App::new(cc, None));
    let t = std::time::Instant::now();
    while !h.state().home_previews_done() && t.elapsed().as_secs() < 120 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    for _ in 0..4 {
        h.step();
    }
    h.render().unwrap().save(dir.join("home.png")).unwrap();
    open(&mut h, &part());
    let ctx = h.ctx.clone();
    h.state_mut().media_view(VIEW.0, VIEW.1);
    h.state_mut().media_tool(Tool::Setup, &ctx);
    for _ in 0..4 {
        h.step();
    }
    h.render().unwrap().save(dir.join("setup.png")).unwrap();
    h.state_mut().media_tool(Tool::Material, &ctx);
    for _ in 0..4 {
        h.step();
    }
    h.render().unwrap().save(dir.join("material.png")).unwrap();
}

/// Stills of the check: the verdict with strength used, and with the deflection.
#[test]
#[ignore]
fn check_stills() {
    let Some(dir) = out("check") else { return };
    let mut h = harness(|cc| App::new(cc, None));
    open(&mut h, &part());
    let ctx = h.ctx.clone();
    h.state_mut().media_check(&ctx);
    settle(&mut h);
    h.state_mut().media_view(VIEW.0, VIEW.1);
    for (label, file) in [("Strength used", "check_strength.png"), ("Deflection", "check_deflection.png")] {
        h.get_by_label(label).click();
        h.step();
        // No pointer in the picture.
        h.event(Event::PointerGone);
        for _ in 0..4 {
            h.step();
        }
        h.render().unwrap().save(dir.join(file)).unwrap();
    }
}
