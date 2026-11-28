//! A first-time user's walk through the whole app, one screenshot per step, for review.
//! Run with STRAINVUE_SHOTS=<dir> cargo test -p sv-app --test walkthrough -- --ignored

use eframe::egui::{Event, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::path::{Path, PathBuf};
use sv_app::app::App;

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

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

fn click_at(h: &mut Harness<'static, App>, p: Pos2) {
    h.event(Event::PointerMoved(p));
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.step();
}

fn click_region(h: &mut Harness<'static, App>, region: &str) {
    let p = h.state().screen_point_of(region).unwrap_or_else(|| panic!("{region} not visible"));
    click_at(h, p);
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

#[test]
#[ignore]
fn walkthrough() {
    let mut h = Harness::builder()
        .with_size([1440.0, 900.0])
        .with_pixels_per_point(2.0)
        .with_max_steps(10_000)
        .wgpu()
        .build_eframe(|cc| App::new(cc, None));
    settle(&mut h);
    shot(&mut h, "w01_home");
    let ctx = h.ctx.clone();
    h.state_mut().import(&examples().join("bracket.step"), &ctx);
    settle(&mut h);
    shot(&mut h, "w02_imported");
    click_label(&mut h, "Setup");
    shot(&mut h, "w03_setup");
    let holes = h.state().holes();
    let wall = holes.iter().find(|x| x.1[0].abs() > 0.9).unwrap().0.clone();
    let base = holes.iter().find(|x| x.1[2].abs() > 0.9).unwrap().0.clone();
    click_region(&mut h, &wall[0]);
    shot(&mut h, "w04_hole_clicked");
    click_label(&mut h, "Screw");
    shot(&mut h, "w05_screw");
    click_at(&mut h, Pos2::new(760.0, 140.0));
    click_region(&mut h, &base[0]);
    shot(&mut h, "w06_base_clicked");
    click_label(&mut h, "Weight");
    shot(&mut h, "w07_weight");
    click_label(&mut h, "Material");
    click_label(&mut h, "Steel");
    shot(&mut h, "w08_material");
    click_label(&mut h, "Aluminium");
    click_label(&mut h, "Check");
    settle(&mut h);
    shot(&mut h, "w09_check");
    click_label(&mut h, "Run  ▾");
    h.step();
    h.get_all_by_label_contains("Breaking test").next().unwrap().click();
    h.step();
    h.step();
    settle(&mut h);
    shot(&mut h, "w10_break");
    click_label(&mut h, "Measure");
    shot(&mut h, "w11_measure");
    click_label(&mut h, "Setup");
    click_at(&mut h, Pos2::new(760.0, 140.0));
    shot(&mut h, "w12_setup_nothing_selected");
    // A print: process, printer preset, then a section through the infill.
    click_label(&mut h, "Material");
    click_label(&mut h, "3D print");
    click_label(&mut h, "ASA-CF");
    shot(&mut h, "w12a_asa_cf");
    h.get_all_by_label_contains("Printer:").next().unwrap().click();
    h.step();
    h.step();
    shot(&mut h, "w12b_printers");
    h.get_all_by_label("Bambu Lab P1S").next().unwrap().click();
    h.step();
    h.step();
    shot(&mut h, "w12c_print_settings");
    click_label(&mut h, "Section");
    for _ in 0..4 {
        h.step();
    }
    click_label(&mut h, "Flip");
    for _ in 0..4 {
        h.step();
    }
    shot(&mut h, "w12d_section_infill");
    click_label(&mut h, "Y");
    for _ in 0..4 {
        h.step();
    }
    shot(&mut h, "w12e_section_infill_y");
    click_label(&mut h, "File");
    shot(&mut h, "w13_file_menu");
    click_label(&mut h, "View");
    shot(&mut h, "w14_view_menu");
    click_label(&mut h, "Analysis");
    shot(&mut h, "w15_analysis_menu");
}

/// Screenshots of a real project's load display: STRAINVUE_PROJECT=<file.strainvue>.
/// Selects the first load and shows it shared, then split into one per area.
#[test]
#[ignore]
fn project_loads() {
    let Some(file) = std::env::var_os("STRAINVUE_PROJECT").map(PathBuf::from) else { return };
    let mut h = Harness::builder()
        .with_size([1440.0, 900.0])
        .with_pixels_per_point(2.0)
        .with_max_steps(10_000)
        .wgpu()
        .build_eframe(move |cc| App::new(cc, Some(file.clone())));
    settle(&mut h);
    click_label(&mut h, "Setup");
    // Select the load by clicking one of its faces in the view.
    let face = match &h.state().study().loads[0].selector() {
        Some(sv_core::study::Selector::Groups(g)) => g[0].clone(),
        _ => panic!("load on named faces"),
    };
    click_region(&mut h, &face);
    shot(&mut h, "p1_load_shared");
    click_label(&mut h, "Each");
    shot(&mut h, "p2_load_each");
}
