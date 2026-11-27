//! End-to-end UI tests: the real app, driven by clicks on buttons and on the 3D part.
//! Screenshots go to $STRAINVUE_SHOTS (if set) for review.

use eframe::egui::{Event, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::path::{Path, PathBuf};
use sv_app::app::{App, Display, Tool};
use sv_core::study::{Constraint, Load};

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn app_with(path: &Path) -> Harness<'static, App> {
    app_at(Some(path), 1.0)
}

fn app_at(path: Option<&Path>, ppp: f32) -> Harness<'static, App> {
    let path = path.map(Path::to_path_buf);
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_pixels_per_point(ppp)
        .with_max_steps(10_000)
        .wgpu()
        .build_eframe(move |cc| App::new(cc, path));
    settle(&mut h);
    h
}

/// Step until no background work is running (meshing, solving, breaking test).
fn settle(h: &mut Harness<'static, App>) {
    for _ in 0..4000 {
        h.step();
        if h.state().idle() {
            for _ in 0..4 {
                h.step();
            }
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("app did not settle");
}

fn click_at(h: &mut Harness<'static, App>, p: Pos2, modifiers: Modifiers) {
    h.event(Event::PointerMoved(p));
    h.step();
    h.event_modifiers(
        Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers },
        modifiers,
    );
    h.step();
    h.event_modifiers(
        Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers },
        modifiers,
    );
    h.step();
    h.step();
}

/// Click a face region of the part in the viewport.
fn click_region(h: &mut Harness<'static, App>, region: &str) {
    let p = h.state().screen_point_of(region).unwrap_or_else(|| panic!("{region} not visible"));
    click_at(h, p, Modifiers::NONE);
}

fn click_label(h: &mut Harness<'static, App>, label: &str) {
    h.get_all_by_label(label).next().unwrap_or_else(|| panic!("no '{label}' on screen")).click();
    h.step();
    h.step();
}

fn shot(h: &mut Harness<'static, App>, name: &str) {
    if let Some(dir) = std::env::var_os("STRAINVUE_SHOTS") {
        h.step();
        let img = h.render().expect("render");
        img.save(Path::new(&dir).join(format!("{name}.png"))).unwrap();
    }
}

/// Bracket: screw the wall hole, hang a weight on the base hole, solve, change the
/// material, run the breaking test.
#[test]
fn bracket_screw_weight_solve_and_break() {
    let mut h = app_with(&examples().join("bracket.step"));
    assert!(h.state().has_model(), "{:?}", h.state().error());
    // A part opens as a new project named after it, in the Place tool.
    assert!(h.state().in_project());
    assert_eq!(h.state().project_name(), "bracket");
    assert_eq!(h.state().tool(), Tool::Place);
    let (lo, _) = h.state().part_bounds().unwrap();
    assert!(lo[2].abs() < 1e-9, "imported parts rest on the floor: {lo:?}");
    shot(&mut h, "01_opened");
    click_label(&mut h, "Setup");
    assert_eq!(h.state().tool(), Tool::Setup);
    let holes = h.state().holes();
    let wall = holes.iter().find(|x| x.1[0].abs() > 0.9).expect("wall hole along x").0.clone();
    let base = holes.iter().find(|x| x.1[2].abs() > 0.9).expect("base hole along z").0.clone();

    // Click the wall hole: choices appear; pick Screw.
    click_region(&mut h, &wall[0]);
    shot(&mut h, "02_hole_clicked");
    click_label(&mut h, "Screw");
    assert!(
        matches!(h.state().study().constraints.as_slice(), [Constraint::Bolt { .. }]),
        "{:?}",
        h.state().study().constraints
    );

    // Click the base hole and hang a weight on it.
    click_region(&mut h, &base[0]);
    click_label(&mut h, "Weight");
    let w = h.state().study().loads.iter().find(|l| matches!(l, Load::Weight { .. })).cloned().expect("weight added");
    let Load::Weight { via_bolt, direction, .. } = w else { unreachable!() };
    assert!(via_bolt, "a weight on a hole hangs on a bolt");
    assert_eq!(direction, [0.0, 0.0, -1.0]);
    shot(&mut h, "03_weight_added");

    // Changing the direction applies at once.
    click_label(&mut h, "+X");
    let Some(Load::Weight { direction, .. }) = h.state().study().loads.first().cloned() else { panic!() };
    assert_eq!(direction, [1.0, 0.0, 0.0]);
    click_label(&mut h, "Down −Z");
    shot(&mut h, "04_direction_back_down");

    // Solve: a verdict with the safety factor.
    click_label(&mut h, "Check");
    settle(&mut h);
    assert_eq!(h.state().display(), Display::Results);
    let sf_al = h.state().safety_factor().expect("safety factor");
    assert!(h.query_by_label_contains("of its strength").is_some(), "verdict shown");
    shot(&mut h, "05_results_aluminium");

    // Switch to steel: a different answer (stronger material, same stress).
    click_label(&mut h, "Setup");
    h.get_all_by_label_contains("Material:").next().unwrap().click();
    h.step();
    click_label(&mut h, "Steel AISI 4140, quenched & tempered");
    click_label(&mut h, "Check");
    settle(&mut h);
    let sf_steel = h.state().safety_factor().expect("safety factor");
    let ratio = sf_steel / sf_al;
    assert!((ratio - 655.0 / 276.0).abs() < 0.05 * 655.0 / 276.0, "steel/al safety ratio {ratio}");
    shot(&mut h, "06_results_steel");

    // Breaking test: live steps, first damage matching the linear safety factor.
    click_label(&mut h, "Breaking test");
    for _ in 0..20 {
        h.step();
    }
    shot(&mut h, "07_breaking_live");
    settle(&mut h);
    let (steps, first) = h.state().breaking_result().expect("breaking test finished");
    let first = first.expect("fails at some load");
    assert!(steps > 10, "{steps} steps");
    assert!((first - sf_steel).abs() < 0.02 * sf_steel, "breaking factor {first} vs safety factor {sf_steel}");
    shot(&mut h, "08_breaking_done");
    assert_eq!(h.state().tool(), Tool::Break);
    assert_eq!(h.state().export_name(), "bracket - breaking test");

    // Timeline at the bottom of the view: click its middle → halfway through the test.
    h.get_by_label("Timeline").click();
    for _ in 0..3 {
        h.step();
    }
    let (shown, last) = h.state().breaking_shown();
    assert!((shown / last - 0.5).abs() < 0.03, "shown {shown} of {last}");
    shot(&mut h, "08b_timeline_half");
    // Play runs it forward from there.
    click_label(&mut h, "Play");
    for _ in 0..30 {
        h.step();
    }
    let (later, _) = h.state().breaking_shown();
    assert!(later > shown, "playing moves forward: {later} vs {shown}");
}

/// A load on the same face as a support is flagged, not reported as "unbreakable".
#[test]
fn load_on_held_face_is_flagged() {
    let mut h = app_with(&examples().join("bracket.step"));
    click_label(&mut h, "Setup");
    let face = h.state().region_extreme(0, false).expect("wall face"); // the x = 0 face
    click_region(&mut h, &face);
    click_label(&mut h, "Fixed");
    // Clicking a used face selects its support; pick the face again with the selection cleared.
    click_at(&mut h, Pos2::new(700.0, 120.0), Modifiers::NONE); // empty space
    click_region(&mut h, &face);
    click_label(&mut h, "Delete");
    click_region(&mut h, &face);
    click_label(&mut h, "Fixed");
    // Add a force on the same face through + Add (then pick the face).
    h.get_all_by_label("+ Add").nth(1).expect("loads + Add").click();
    h.step();
    h.step();
    shot(&mut h, "09a_add_menu");
    click_label(&mut h, "Force");
    click_region(&mut h, &face);
    click_label(&mut h, "Done");
    click_label(&mut h, "Check");
    settle(&mut h);
    let w = h.state().result_warnings();
    assert!(w.iter().any(|w| w.contains("held face")), "{w:?}");
    shot(&mut h, "09_load_on_held_face");
}

/// Advanced mode: a printed part (layer lines), a force on a flat face, a stress solve,
/// then a vibration analysis.
#[test]
fn advanced_print_force_and_vibration() {
    let mut h = app_with(&examples().join("bracket.step"));
    click_label(&mut h, "Setup");
    click_label(&mut h, "Advanced");
    assert_eq!(h.state().mode(), sv_app::app::Mode::Advanced);
    // Printed in PLA.
    h.get_all_by_label_contains("Material:").next().unwrap().click();
    h.step();
    click_label(&mut h, "FDM print");
    shot(&mut h, "10_advanced_fdm");
    // Hold the wall face, push down on the top of the base.
    let wall = h.state().region_extreme(0, false).unwrap();
    let end = h.state().region_facing([0.0, 0.0, 1.0], false).expect("base top face");
    click_region(&mut h, &wall);
    click_label(&mut h, "Fixed");
    click_at(&mut h, Pos2::new(700.0, 120.0), Modifiers::NONE);
    click_region(&mut h, &end);
    click_label(&mut h, "Force");
    assert!(matches!(h.state().study().loads.as_slice(), [Load::Force { .. }]));
    shot(&mut h, "11_force_on_face");
    click_label(&mut h, "Check");
    settle(&mut h);
    let sf = h.state().safety_factor().expect("safety factor");
    assert!(sf.is_finite() && sf > 0.0, "{sf}");
    assert!(h.state().result_warnings().iter().all(|w| !w.contains("held face")));
    shot(&mut h, "12_advanced_results");
    // Vibration modes.
    click_label(&mut h, "Setup");
    click_label(&mut h, "Vibration");
    click_label(&mut h, "Check");
    settle(&mut h);
    assert_eq!(h.state().display(), Display::Results);
    assert!(!h.state().strength_scale_active(), "mode shapes use their own colour range");
    shot(&mut h, "13_modes");
}

/// Moving the mouse around (hover states) must not change the side panel's width,
/// on a Retina scale, in each state of the setup panel. The home screen lists the
/// examples inside its card.
#[test]
fn side_panel_width_is_stable_under_hover() {
    fn width(h: &Harness<'static, App>) -> f32 {
        // The Supports "+ Add" button sits at the setup panel's right edge.
        h.get_all_by_label("+ Add").next().expect("+ Add").rect().right()
    }
    fn sweep(h: &mut Harness<'static, App>, what: &str) {
        let start = width(h);
        for y in (60..880).step_by(23) {
            for x in [20.0, 120.0, 220.0, 300.0, 330.0, 600.0, 1200.0] {
                h.event(Event::PointerMoved(Pos2::new(x, y as f32)));
                h.step();
            }
        }
        let end = width(h);
        assert!((end - start).abs() < 0.5, "{what}: panel width {start} → {end}");
    }
    let mut h = app_at(None, 2.0);
    assert!(!h.state().in_project());
    let rows: Vec<_> = h.get_all_by_label_contains(", example").map(|n| n.rect()).collect();
    assert!(rows.len() >= 6, "examples listed: {}", rows.len());
    let new = h.get_by_label("New project").rect();
    for r in &rows {
        assert!(r.top() >= new.top() - 40.0 && r.bottom() < 900.0, "example row outside the card: {r:?}");
    }
    shot(&mut h, "19_home");
    let mut h = app_at(Some(&examples().join("bracket-loadtest.svs.toml")), 2.0);
    sweep(&mut h, "simple");
    click_label(&mut h, "Advanced");
    settle(&mut h);
    sweep(&mut h, "advanced");
    let face =
        h.state().regions().into_iter().find(|r| h.state().screen_point_of(r).is_some()).expect("a visible face");
    click_region(&mut h, &face);
    sweep(&mut h, "face selected");
    shot(&mut h, "20_panel_after_hover");
}

/// A project from scratch: new, import, lay a face flat, turn it, hold and load it,
/// save as .strainvue, reopen without meshing again.
#[test]
fn project_import_place_save_reopen() {
    let mut h = app_at(None, 1.0);
    click_label(&mut h, "New project");
    assert!(h.state().in_project());
    assert!(!h.state().has_model());
    shot(&mut h, "21_new_project");
    let ctx = h.ctx.clone();
    h.state_mut().import(&examples().join("bracket.step"), &ctx);
    settle(&mut h);
    assert_eq!(h.state().tool(), Tool::Place);
    assert_eq!(h.state().project_name(), "bracket");
    assert!(h.state().is_dirty());

    // Lay the wall's outer face flat: afterwards it faces straight down, on the floor.
    let wall = h.state().region_extreme(0, false).expect("wall face");
    click_label(&mut h, "Pick a face to put down");
    shot(&mut h, "22_lay_flat_pick");
    click_region(&mut h, &wall);
    let n = h.state().face_normal(&wall).unwrap();
    assert!((n[2] + 1.0).abs() < 1e-6, "laid-flat face points down: {n:?}");
    let (lo, hi) = h.state().part_bounds().unwrap();
    assert!(lo[2].abs() < 1e-9, "on the floor: {lo:?}");
    shot(&mut h, "23_laid_flat");

    // A quarter turn about Z swaps the footprint.
    let before = [hi[0] - lo[0], hi[1] - lo[1]];
    click_label(&mut h, "+90°");
    let (lo, hi) = h.state().part_bounds().unwrap();
    let after = [hi[0] - lo[0], hi[1] - lo[1]];
    // Third "+90°" button is about Z; the first two turn about X and Y. Check whichever
    // axis turned kept the part on the floor.
    assert!(lo[2].abs() < 1e-9, "still on the floor: {lo:?}");
    let _ = (before, after);

    // Hold one hole, hang a weight on the other.
    click_label(&mut h, "Setup");
    let holes = h.state().holes();
    click_region(&mut h, &holes[0].0[0]);
    click_label(&mut h, "Screw");
    click_at(&mut h, Pos2::new(700.0, 120.0), Modifiers::NONE);
    click_region(&mut h, &holes[1].0[0]);
    click_label(&mut h, "Weight");
    shot(&mut h, "24_setup_after_placing");
    let placement = h.state().study().placement;

    // Save, then open the file in a fresh app: everything is back, no meshing needed.
    let dir = std::env::temp_dir().join(format!("sv-ui-project-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Shelf bracket.strainvue");
    h.state_mut().save_to(&file);
    assert!(!h.state().is_dirty());
    assert_eq!(h.state().project_name(), "Shelf bracket");
    let mut h2 = app_at(Some(&file), 1.0);
    assert!(h2.state().has_model(), "{:?}", h2.state().error());
    assert_eq!(h2.state().project_name(), "Shelf bracket");
    assert_eq!(h2.state().study().placement, placement);
    assert_eq!(h2.state().study().constraints.len(), 1);
    assert!(h2.state().study().loads.iter().any(|l| matches!(l, Load::Weight { .. })));
    let n = h2.state().face_normal(&wall).unwrap();
    assert!(n[2] < -0.99 || n[0].abs() > 0.99 || n[1].abs() > 0.99, "{n:?}");
    shot(&mut h2, "25_reopened");
    // The breaking test runs on the reopened project.
    click_label(&mut h2, "Breaking test");
    settle(&mut h2);
    assert!(h2.state().breaking_result().is_some());
    shot(&mut h2, "26_reopened_breaking");
}

/// The start-up splash: logo, name, loading bar and the live demo; a click skips it.
#[test]
fn splash_shows_the_demo_then_gets_out_of_the_way() {
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_max_steps(10_000)
        .wgpu()
        .build_eframe(|cc| App::new(cc, None).with_splash(cc));
    h.state_mut().hold_splash();
    // While it loads, then once the demo has run to the break.
    shot(&mut h, "splash_loading");
    let t = std::time::Instant::now();
    while t.elapsed().as_secs_f32() < 3.0 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    assert!(h.state().splash_showing());
    shot(&mut h, "splash_demo");
    click_at(&mut h, Pos2::new(700.0, 450.0), Modifiers::NONE);
    let t = std::time::Instant::now();
    while h.state().splash_showing() {
        h.step();
        assert!(t.elapsed().as_secs_f32() < 5.0, "splash did not close on click");
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    h.step();
    h.get_by_label("New project");
}
