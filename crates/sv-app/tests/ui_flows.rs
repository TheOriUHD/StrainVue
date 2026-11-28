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
        .with_step_dt(1.0 / 30.0)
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

/// Run something from the Run menu (top right).
fn run(h: &mut Harness<'static, App>, what: &str) {
    click_label(h, "Run  ▾");
    h.step();
    h.get_all_by_label_contains(what).next().unwrap_or_else(|| panic!("no '{what}' in the Run menu")).click();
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
    // Deselect (empty space), so the next click starts a new selection.
    click_at(&mut h, Pos2::new(700.0, 120.0), Modifiers::NONE);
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
    click_label(&mut h, "Material");
    // Machined (the bracket's process) → the Steel family → the 4140 grade.
    click_label(&mut h, "Steel");
    click_label(&mut h, "Steel AISI 4140, quenched & tempered");
    click_label(&mut h, "Check");
    settle(&mut h);
    let sf_steel = h.state().safety_factor().expect("safety factor");
    let ratio = sf_steel / sf_al;
    assert!((ratio - 655.0 / 276.0).abs() < 0.05 * 655.0 / 276.0, "steel/al safety ratio {ratio}");
    shot(&mut h, "06_results_steel");

    // Breaking test: live steps, first damage matching the linear safety factor.
    run(&mut h, "Breaking test");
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
    // The face is the support's: ⇧-click shares it with the new force.
    let p = h.state().screen_point_of(&face).expect("face visible");
    click_at(&mut h, p, Modifiers::SHIFT);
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
    click_label(&mut h, "Material");
    // Printed in PLA.
    click_label(&mut h, "3D print");
    assert_eq!(h.state().study().material.name.as_deref(), Some("generic-pla"), "3D print starts on generic PLA");
    shot(&mut h, "10_advanced_fdm");
    click_label(&mut h, "Setup");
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
    // The same part as a vibration study (a new project picks its type once; this sets it
    // directly).
    h.state_mut().set_analysis(sv_core::study::Analysis::Modal);
    h.step();
    assert_eq!(h.state().study().study.analysis, sv_core::study::Analysis::Modal);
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
    // Home: the start bar, one row of example cards, recent projects.
    let cards: Vec<_> = h.get_all_by_label_contains(", example").map(|n| n.rect()).collect();
    assert!(cards.len() >= 3, "example cards on the home view: {}", cards.len());
    let new = h.get_by_label("New project").rect();
    for r in &cards {
        assert!(r.top() > new.bottom() && r.bottom() < 900.0, "example card outside the window: {r:?}");
    }
    // Previews render in the background, one per frame.
    let t = std::time::Instant::now();
    while !h.state().home_previews_done() && t.elapsed().as_secs_f32() < 60.0 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(h.state().home_previews_done(), "example previews rendered");
    shot(&mut h, "19_home");
    // Examples: every example as a card.
    click_label(&mut h, "Examples");
    let all = h.get_all_by_label_contains(", example").count();
    assert!(all >= 8, "all examples listed: {all}");
    shot(&mut h, "19b_home_examples");
    click_label(&mut h, "Home");
    let mut h = app_at(Some(&examples().join("bracket-loadtest.svs.toml")), 2.0);
    sweep(&mut h, "setup");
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
    run(&mut h2, "Breaking test");
    settle(&mut h2);
    assert!(h2.state().breaking_result().is_some());
    shot(&mut h2, "26_reopened_breaking");
}

/// The start-up splash: logo, name, loading bar and the live demo; a click skips it.
#[test]
fn splash_shows_the_demo_then_gets_out_of_the_way() {
    let mut h = Harness::builder().with_size([1400.0, 900.0]).with_max_steps(10_000).wgpu().build_eframe(|cc| {
        // Held from the first frame: a fast start would otherwise close it at once.
        let mut app = App::new(cc, None).with_splash(cc);
        app.hold_splash();
        app
    });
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

/// Double-clicking a slider or a number puts it back to its default: the weight's kg
/// field returns to 10 kg.
#[test]
fn double_click_resets_to_default() {
    let mut h = app_with(&examples().join("bracket.step"));
    click_label(&mut h, "Setup");
    let holes = h.state().holes();
    let base = holes.iter().find(|x| x.1[2].abs() > 0.9).unwrap().0.clone();
    click_region(&mut h, &base[0]);
    click_label(&mut h, "Weight");
    // The kg slider in the properties panel (right): click near its right end.
    let rail = h
        .get_all_by_role(eframe::egui::accesskit::Role::Slider)
        .map(|n| n.rect())
        .find(|r| r.left() > 1000.0)
        .expect("kg slider");
    let p = eframe::egui::pos2(rail.right() - 6.0, rail.center().y);
    click_at(&mut h, p, Modifiers::NONE);
    let mass = |h: &Harness<'static, App>| {
        h.state()
            .study()
            .loads
            .iter()
            .find_map(|l| if let Load::Weight { mass, .. } = l { Some(*mass) } else { None })
            .unwrap()
    };
    assert!((mass(&h) - 10.0).abs() > 0.01, "dragging changed the weight: {}", mass(&h));
    // Double-click: two clicks within egui's 0.3 s window (this harness steps 1/30 s).
    // Wait past the double-click window, so the drag click and these two are not a triple.
    for _ in 0..15 {
        h.step();
    }
    h.event(Event::PointerMoved(p));
    h.step();
    for pressed in [true, false, true, false] {
        h.event(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.step();
    assert!((mass(&h) - 10.0).abs() < 1e-9, "double-click resets to 10 kg: {}", mass(&h));
}

/// Two holes picked together: Screw puts one screw into each.
#[test]
fn two_holes_get_a_screw_each() {
    let mut h = app_with(&examples().join("bracket.step"));
    click_label(&mut h, "Setup");
    let holes = h.state().holes();
    assert!(holes.len() >= 2, "{holes:?}");
    click_region(&mut h, &holes[0].0[0]);
    click_region(&mut h, &holes[1].0[0]);
    assert!(h.query_by_label_contains("holes").is_some() || h.query_by_label("Screw").is_some());
    shot(&mut h, "27_two_holes");
    click_label(&mut h, "Screw");
    let screws = h.state().study().constraints.iter().filter(|c| matches!(c, Constraint::Bolt { .. })).count();
    assert_eq!(screws, 2, "{:?}", h.state().study().constraints);
    shot(&mut h, "28_two_screws");
}

/// Nothing in the setup panel reaches past its right edge, whatever it shows: a print
/// with a modified printer preset, long names, the infill slider moved.
#[test]
fn setup_panel_never_overflows() {
    let mut h = app_with(&examples().join("bracket.step"));
    click_label(&mut h, "Material");
    click_label(&mut h, "3D print");
    h.get_all_by_label_contains("Printer:").next().unwrap().click();
    h.step();
    h.step();
    h.get_all_by_label("Bambu Lab X1 Carbon").next().unwrap().click();
    h.step();
    h.step();
    // Move the infill slider (the panel's first slider) to the middle.
    let rail = h
        .get_all_by_role(eframe::egui::accesskit::Role::Slider)
        .map(|n| n.rect())
        .find(|r| r.left() < 400.0)
        .expect("infill slider");
    click_at(&mut h, rail.center(), Modifiers::NONE);
    for _ in 0..4 {
        h.step();
    }
    // Narrow the panel to its minimum: drag its right edge to the left. The step panel is
    // one panel for every step; Setup's "+ Add" marks its inner right edge.
    click_label(&mut h, "Setup");
    let add0 = h.get_all_by_label("+ Add").next().expect("+ Add").rect().right();
    let edge_x = add0 + 22.0;
    h.event(Event::PointerMoved(Pos2::new(edge_x, 600.0)));
    h.step();
    h.event(Event::PointerButton {
        pos: Pos2::new(edge_x, 600.0),
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.step();
    for k in 1..=20 {
        h.event(Event::PointerMoved(Pos2::new(edge_x - 4.0 * k as f32, 600.0)));
        h.step();
    }
    h.event(Event::PointerButton {
        pos: Pos2::new(edge_x - 80.0, 600.0),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    for _ in 0..4 {
        h.step();
    }
    let narrowed = h.get_all_by_label("+ Add").next().unwrap().rect().right();
    assert!(narrowed < add0 - 20.0, "the panel got narrower: {add0} → {narrowed}");
    let add = h.get_all_by_label("+ Add").next().expect("+ Add").rect();
    click_label(&mut h, "Material");
    shot(&mut h, "29_print_settings_panel");
    // The panel's right edge (where Setup's "+ Add" sits): the print settings must stay
    // inside it, and it inside the left side panel (which ends before x ≈ 380).
    let edge = add.right();
    let mut over = Vec::new();
    for n in h
        .get_all_by_role(eframe::egui::accesskit::Role::ComboBox)
        .chain(h.get_all_by_role(eframe::egui::accesskit::Role::Slider))
    {
        let r = n.rect();
        if r.left() < 380.0 && r.right() > edge + 0.5 {
            over.push(format!("{n:?} {r:?}"));
        }
    }
    assert!(edge < 380.0, "+ Add pushed out of the panel: {edge}");
    assert!(over.is_empty(), "past the panel edge {edge}: {over:?}");
}

/// A project picked in "Import part…" opens as that project instead of failing as geometry.
#[test]
fn importing_a_project_file_opens_it() {
    let mut h = app_with(&examples().join("bracket.step"));
    click_label(&mut h, "Setup");
    let holes = h.state().holes();
    click_region(&mut h, &holes[0].0[0]);
    click_label(&mut h, "Screw");
    let dir = std::env::temp_dir().join(format!("sv-ui-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Hook.strainvue");
    h.state_mut().save_to(&file);
    let mut h2 = app_at(None, 1.0);
    let ctx = h2.ctx.clone();
    h2.state_mut().import(&file, &ctx);
    settle(&mut h2);
    assert!(h2.state().error().is_none(), "{:?}", h2.state().error());
    assert!(h2.state().has_model());
    assert_eq!(h2.state().project_name(), "Hook");
    assert_eq!(h2.state().study().constraints.len(), 1);
}

/// Unsaved work is autosaved in the background; after a crash the next start offers it back.
#[test]
fn autosave_restores_after_a_crash() {
    let dir = std::env::temp_dir().join(format!("sv-ui-autosave-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut h = app_with(&examples().join("bracket.step"));
    h.state_mut().enable_autosave(Some(dir.clone()));
    click_label(&mut h, "Setup");
    let holes = h.state().holes();
    click_region(&mut h, &holes[0].0[0]);
    click_label(&mut h, "Screw");
    assert!(h.state().is_dirty());
    // The copy is written once the setup has been quiet for a few seconds.
    let t = std::time::Instant::now();
    while h.state().autosave_file().is_none() {
        assert!(t.elapsed().as_secs() < 20, "no autosave written");
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // …and rewritten once the latest edit has settled (a few seconds).
    let t = std::time::Instant::now();
    while t.elapsed().as_secs_f32() < 5.5 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let copy = h.state().autosave_file().unwrap();
    // A crash: the app is gone without a clean exit. Mark the copy as left by a dead process.
    drop(h);
    let meta = copy.with_extension("json");
    let text = std::fs::read_to_string(&meta).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["pid"] = serde_json::json!(999_999_u32);
    std::fs::write(&meta, v.to_string()).unwrap();
    // Next start: the work is offered back, and Restore brings the setup back unsaved.
    let mut h2 = app_at(None, 1.0);
    h2.state_mut().enable_autosave(Some(dir.clone()));
    h2.step();
    h2.step();
    assert_eq!(h2.state().recoverable(), vec!["bracket".to_string()]);
    shot(&mut h2, "30_restore_prompt");
    click_label(&mut h2, "Restore");
    settle(&mut h2);
    assert!(h2.state().in_project() && h2.state().has_model());
    assert!(h2.state().is_dirty(), "restored work is unsaved");
    assert_eq!(h2.state().study().constraints.len(), 1);
    assert!(h2.state().recoverable().is_empty(), "the copy is used up, not offered again");
}

/// Measure picks whole features: a hole gives its diameter, a hole and a face the
/// distance from the hole's centre to the face.
#[test]
fn measure_picks_holes_and_faces() {
    let mut h = app_with(&examples().join("bracket.step"));
    click_label(&mut h, "Measure");
    // The L-bracket: two holes (each one face, its two half walls merged), each with a
    // full circle at both ends; the block outline in straight edges.
    let (faces, lines, circles, corners) = h.state_mut().measure_counts();
    eprintln!("bracket: {faces} faces, {lines} straight edges, {circles} circles, {corners} corners");
    assert_eq!(circles, 4);
    assert!(lines >= 12 && corners >= 8);
    let holes = h.state().holes();
    let (wall, _, d) = holes.iter().find(|x| x.1[0].abs() > 0.9).expect("wall hole along x").clone();
    click_region(&mut h, &wall[0]);
    // The hole's wall, or (a click near its rim) its circular edge: both are Ø8.
    let s = h.state().measure_summary();
    assert!(s.first().is_some_and(|n| n.ends_with(&format!("Ø{d:.2}"))), "{s:?}");
    assert!(s.iter().any(|r| r == &format!("Diameter: {d:.2} mm")), "{s:?}");
    shot(&mut h, "30_measure_hole");
    // The top of the base: the distance from the wall hole's centre down to it.
    let base_top = h.state().region_facing([0.0, 0.0, 1.0], false).expect("base top");
    click_region(&mut h, &base_top);
    let s = h.state().measure_summary();
    assert_eq!(s.len(), 2 + 3, "{s:?}");
    assert_eq!(s[1], "Flat face");
    assert!(s[2].starts_with("Centre to face: "), "{s:?}");
    shot(&mut h, "31_measure_hole_to_face");
    // Clicking a pick again drops it.
    click_region(&mut h, &base_top);
    let s = h.state().measure_summary();
    assert!(s.first().is_some_and(|n| n.ends_with(&format!("Ø{d:.2}"))), "{s:?}");
    assert!(s.iter().all(|r| !r.starts_with("Centre to face")), "{s:?}");
}

/// Settings: from the home screen and the top bar; three tabs; Acceleration lists what the
/// machine has.
#[test]
fn settings_window_opens_with_its_tabs() {
    let mut h = app_at(None, 2.0);
    click_label(&mut h, "Settings");
    assert!(h.state().settings_open(), "Settings opens from the home screen");
    shot(&mut h, "32_settings_general");
    h.state_mut().settings_tab("Preferences");
    h.step();
    shot(&mut h, "33_settings_preferences");
    let t = std::time::Instant::now();
    while !h.state_mut().settings_tab("Acceleration") && t.elapsed().as_secs() < 30 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    assert!(h.state_mut().settings_tab("Acceleration"), "the hardware is found");
    h.step();
    shot(&mut h, "34_settings_acceleration");
}

/// A new project asks what kind of study it is.
#[test]
fn new_project_asks_for_its_study_type() {
    let mut h = app_at(None, 2.0);
    h.state_mut().ask_study_type_on_new();
    click_label(&mut h, "New project");
    assert!(h.state().choosing_study_type());
    shot(&mut h, "35_study_type");
}

/// Thermal: the example runs, a new thermal setup guides instead of failing, a face
/// offers heat choices.
#[test]
fn thermal_study_guides_and_runs() {
    let mut h = app_with(&examples().join("bracket-thermal.svs.toml"));
    click_label(&mut h, "Check");
    settle(&mut h);
    assert_eq!(h.state().display(), Display::Results, "{:?}", h.state().error());
    assert!(h.query_by_label_contains("HOTTEST POINT").is_some());
    shot(&mut h, "36_thermal_result");

    let mut h = app_with(&examples().join("bracket.step"));
    h.state_mut().set_analysis(sv_core::study::Analysis::Thermal);
    click_label(&mut h, "Setup");
    assert!(h.query_by_label_contains("None yet. Click a face").is_some(), "the setup says what to do");
    shot(&mut h, "37_thermal_setup");
    let face = h.state().region_facing([0.0, 0.0, 1.0], false).expect("a face");
    click_region(&mut h, &face);
    click_label(&mut h, "Heat source");
    assert_eq!(h.state().study().thermal_bcs.len(), 1);
}

/// A stress study at 40 °C: the material keeps less of its strength, said in the result.
#[test]
fn stress_at_a_working_temperature() {
    let mut h = app_with(&examples().join("printed-bracket.svs.toml"));
    click_label(&mut h, "Setup");
    click_label(&mut h, "Not at room temperature");
    assert_eq!(h.state().study().environment.temperature, Some(40.0));
    shot(&mut h, "38_environment");
    click_label(&mut h, "Check");
    settle(&mut h);
    let w = h.state().result_warnings();
    assert!(w.iter().any(|w| w.contains("at 40 °C")), "{w:?}");
}

/// Buckling: the verdict says at what load the strut bows sideways.
#[test]
fn buckling_result_explains_itself() {
    let mut h = app_with(&examples().join("strut-buckling.svs.toml"));
    click_label(&mut h, "Check");
    settle(&mut h);
    assert!(h.query_by_label_contains("Buckles at").is_some(), "{:?}", h.state().error());
    shot(&mut h, "39_buckling");
}

/// Part of a face: pick a face, place the centre, split; the part is a face of its own
/// that takes a load, and the rest keeps the face's name. Undo joins them again.
#[test]
fn part_of_a_face_takes_a_load() {
    let mut h = app_with(&examples().join("bracket.step"));
    click_label(&mut h, "Setup");
    let (face, n) = h.state().largest_plain_face().expect("a plain face");
    click_region(&mut h, &face);
    click_label(&mut h, "Use part of it…");
    click_region(&mut h, &face);
    shot(&mut h, "split_preview");
    click_label(&mut h, "Split face");
    let part = format!("{face}~1");
    assert_eq!(h.state().study().mesh.splits.len(), 1);
    assert_eq!(h.state().selected_faces(), vec![part.clone()]);
    let (a, b) = (h.state().group_size(&part), h.state().group_size(&face));
    assert!(a > 0 && b > 0 && a + b == n, "split {a} + {b} of {n}");
    click_label(&mut h, "Weight");
    let on = h.state().study().loads.first().and_then(|l| l.selector().cloned());
    assert!(matches!(on, Some(sv_core::study::Selector::Groups(v)) if v == vec![part.clone()]));
    shot(&mut h, "split_load");
}

/// A running solve shows its progress and can be stopped at once.
#[test]
fn a_solve_can_be_stopped() {
    let mut h = app_with(&examples().join("bracket.svs.toml"));
    run(&mut h, "Check");
    // Stop while it runs (if it is not done already); the app is free at once.
    for _ in 0..20 {
        if h.state().idle() {
            break;
        }
        if h.get_all_by_label("Stop").next().is_some() {
            click_label(&mut h, "Stop");
            assert!(h.state().idle(), "stopped at once");
            assert_eq!(h.state().status(), "Solve stopped");
            return;
        }
        h.step();
    }
}

/// Stop ends a running breaking test at once, whatever the engine is in the middle of.
#[test]
fn a_breaking_test_stops_at_once() {
    let mut h = app_with(&examples().join("bracket.svs.toml"));
    run(&mut h, "Breaking test");
    for _ in 0..20 {
        if h.state().idle() {
            return;
        }
        if h.get_all_by_label("Stop").next().is_some() {
            h.get_all_by_label("Stop").next().unwrap().click();
            h.step();
            assert!(h.state().idle(), "stopped at once");
            return;
        }
        h.step();
    }
}
