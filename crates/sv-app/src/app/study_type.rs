//! New projects start by picking what to find out: one kind of study per project.

use super::*;
use crate::theme::{self, TEXT_DIM};
use eframe::egui::{CornerRadius, FontId, RichText};

impl App {
    /// For tests: new projects ask for their type, as in the desktop app.
    #[doc(hidden)]
    pub fn ask_study_type_on_new(&mut self) {
        self.ask_type_on_new = true;
    }
    /// The study-type chooser is open.
    pub fn choosing_study_type(&self) -> bool {
        self.choose_type
    }

    /// The chooser that opens with a new project (the desktop app; tests skip it).
    pub(super) fn study_type_chooser(&mut self, ctx: &egui::Context) {
        if !self.choose_type {
            return;
        }
        let mut pick = None;
        let resp = egui::Modal::new(egui::Id::unique("study_type")).show(ctx, |ui| {
            ui.set_width(640.0);
            ui.label(RichText::new("What do you want to find out?").size(20.0).family(theme::semibold()).color(Color32::WHITE));
            ui.label(RichText::new("A project is one kind of study. The steps adapt to it.").color(TEXT_DIM));
            ui.add_space(12.0);
            for row in super::menu::ANALYSES.chunks(2) {
                ui.horizontal(|ui| {
                    for (a, label, hint) in row {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(312.0, 112.0), Sense::click());
                        let p = ui.painter();
                        let color = super::menu::analysis_color(*a);
                        p.rect_filled(r, CornerRadius::same(8), if resp.hovered() { theme::BG_HOVER } else { theme::BG_ACTIVE });
                        if resp.hovered() {
                            p.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.5, color), egui::StrokeKind::Inside);
                        }
                        let (question, rest) = hint.split_once("? ").unwrap_or((hint, ""));
                        p.circle_filled(r.left_top() + Vec2::new(20.0, 24.0), 5.0, color);
                        p.text(
                            r.left_top() + Vec2::new(34.0, 24.0),
                            egui::Align2::LEFT_CENTER,
                            format!("{question}?"),
                            FontId::new(15.0, theme::semibold()),
                            Color32::WHITE,
                        );
                        p.text(
                            r.right_top() + Vec2::new(-14.0, 24.0),
                            egui::Align2::RIGHT_CENTER,
                            *label,
                            FontId::proportional(12.0),
                            color,
                        );
                        let mut job =
                            egui::text::LayoutJob::simple(rest.to_string(), FontId::proportional(12.5), TEXT_DIM, r.width() - 34.0);
                        job.wrap.max_rows = 3;
                        let g = ui.fonts_mut(|f| f.layout_job(job));
                        ui.painter().galley(r.left_top() + Vec2::new(18.0, 44.0), g, TEXT_DIM);
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{label} study")));
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            pick = Some(*a);
                        }
                    }
                });
                ui.add_space(4.0);
            }
        });
        // Closing it without a pick keeps the default, a stress study.
        if resp.should_close() && pick.is_none() {
            pick = Some(Analysis::Static);
        }
        if let Some(a) = pick {
            self.choose_type = false;
            self.study.study.analysis = a;
            // A new thermal study starts with heat only; the stress from expanding (which
            // also needs supports) is a checkbox away.
            if a == Analysis::Thermal {
                self.study.thermal.stress = false;
            }
            self.history.reset(&self.study);
            self.on_study_changed();
        }
    }
}
