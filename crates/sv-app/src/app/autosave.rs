//! Autosave and recovery. While a project has unsaved changes, a copy is written in the
//! background to the app's support folder (never over the user's own file). A clean exit,
//! a save, or discarding the changes removes it. A copy still there at the next start means
//! the app quit unexpectedly: the user is asked whether to restore it.

use super::*;
use crate::theme::{self, TEXT_DIM};
use eframe::egui::RichText;
use std::time::{Duration, Instant, SystemTime};

/// How long the setup must stay unchanged before it is autosaved, and the longest gap
/// between autosaves while changes keep coming.
const QUIET: Duration = Duration::from_secs(4);
const MAX_GAP: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Autosave {
    /// This session's copy (created on first write).
    path: Option<PathBuf>,
    /// What was last written (to skip identical writes).
    written: Option<String>,
    /// Setup last seen and since when it has been unchanged.
    seen: Option<(String, Instant)>,
    last_write: Option<Instant>,
    /// Copies left behind by a session that did not exit cleanly: offered for restore.
    pub found: Vec<Recovered>,
    /// Where copies go; `None` = autosave off (tests leave it off unless they ask).
    pub dir: Option<PathBuf>,
}

/// An autosaved project from an earlier session.
#[derive(Clone)]
pub(super) struct Recovered {
    pub file: PathBuf,
    pub name: String,
    pub original: Option<PathBuf>,
    pub when: SystemTime,
}

pub(super) fn default_dir() -> Option<PathBuf> {
    super::recent_file().and_then(|f| f.parent().map(|d| d.join("Autosave")))
}

/// A process with this id is still running (another StrainVue window).
fn alive(pid: u32) -> bool {
    pid == std::process::id()
        || std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

/// Copies left by sessions that are no longer running.
pub(super) fn leftovers(d: &Path) -> Vec<Recovered> {
    let Ok(rd) = std::fs::read_dir(d) else { return Vec::new() };
    let mut out: Vec<Recovered> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| sv_core::project::is_project(p))
        .filter_map(|file| {
            let meta = std::fs::read_to_string(file.with_extension("json")).ok()?;
            let v: serde_json::Value = serde_json::from_str(&meta).ok()?;
            if alive(v["pid"].as_u64()? as u32) {
                return None;
            }
            Some(Recovered {
                name: v["name"].as_str().unwrap_or("Untitled").to_string(),
                original: v["original"].as_str().map(PathBuf::from),
                when: std::fs::metadata(&file).and_then(|m| m.modified()).ok()?,
                file,
            })
        })
        .collect();
    out.sort_by_key(|r| std::cmp::Reverse(r.when));
    out
}

pub(super) fn discard(r: &Recovered) {
    let _ = std::fs::remove_file(&r.file);
    let _ = std::fs::remove_file(r.file.with_extension("json"));
}

fn ago(t: SystemTime) -> String {
    let s = t.elapsed().map_or(0, |d| d.as_secs());
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

impl App {
    /// Turn autosave on, keeping copies in `dir` (the app's support folder by default), and
    /// pick up copies a crashed session left there.
    pub fn enable_autosave(&mut self, dir: Option<PathBuf>) {
        let Some(d) = dir.or_else(default_dir) else { return };
        self.autosave.found = leftovers(&d);
        self.autosave.dir = Some(d);
    }

    /// The autosave copy of the open project, if one has been written.
    pub fn autosave_file(&self) -> Option<PathBuf> {
        self.autosave.path.clone().filter(|p| p.exists())
    }

    /// Projects offered for restore.
    pub fn recoverable(&self) -> Vec<String> {
        self.autosave.found.iter().map(|r| r.name.clone()).collect()
    }

    /// Once per frame: write the autosave copy when there are unsaved changes that have
    /// settled for a moment.
    pub(super) fn autosave_tick(&mut self, ctx: &egui::Context) {
        if !self.in_project || !self.dirty || self.model.is_none() || self.busy() {
            return;
        }
        let key = serde_json::to_string(&self.study).unwrap_or_default();
        let now = Instant::now();
        let since = match &self.autosave.seen {
            Some((k, t)) if *k == key => *t,
            _ => {
                self.autosave.seen = Some((key.clone(), now));
                now
            }
        };
        if self.autosave.written.as_deref() == Some(key.as_str()) {
            return;
        }
        let overdue = self.autosave.last_write.is_none_or(|t| now - t >= MAX_GAP);
        if now - since < QUIET && !overdue {
            ctx.request_repaint_after(QUIET - (now - since));
            return;
        }
        let Some(d) = self.autosave.dir.clone() else { return };
        let _ = std::fs::create_dir_all(&d);
        let path = self
            .autosave
            .path
            .get_or_insert_with(|| d.join(format!("session-{}.{}", std::process::id(), sv_core::project::EXTENSION)))
            .clone();
        let raw = self.model.as_ref().map(|m| m.raw.clone());
        if sv_core::project::save(&path, &self.study, &self.base_dir, raw.as_deref()).is_ok() {
            let meta = serde_json::json!({
                "pid": std::process::id(),
                "name": self.project_name,
                "original": self.project_path.as_ref().map(|p| p.display().to_string()),
            });
            let _ = std::fs::write(path.with_extension("json"), meta.to_string());
            self.autosave.written = Some(key);
            self.autosave.last_write = Some(now);
        }
    }

    /// The changes are saved or thrown away: the copy is no longer needed.
    pub(super) fn autosave_clear(&mut self) {
        if let Some(p) = self.autosave.path.take() {
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_file(p.with_extension("json"));
        }
        self.autosave.written = None;
        self.autosave.seen = None;
        self.autosave.last_write = None;
    }

    /// Bring back an autosaved project: as unsaved changes to its original file, if any.
    fn restore(&mut self, r: Recovered, ctx: &egui::Context) {
        self.open_path(&r.file, ctx);
        // The copy is not a project to list under Recent.
        self.recent.retain(|p| p.canonicalize().ok() != r.file.canonicalize().ok());
        discard(&r);
        if !self.in_project {
            return;
        }
        self.project_name = r.name.clone();
        self.project_path = r.original.filter(|p| p.exists());
        self.dirty = true;
        self.status = format!("Restored {}", r.name);
    }

    /// "Restore unsaved work?" after a session that did not exit cleanly (after the splash).
    pub(super) fn recovery_dialog(&mut self, ctx: &egui::Context) {
        if self.autosave.found.is_empty()
            || self.splash.is_some()
            || self.pending.is_some()
            || (self.in_project && self.dirty)
        {
            return;
        }
        let found = self.autosave.found.clone();
        let mut answer: Option<(usize, bool)> = None;
        let mut discard_all = false;
        egui::Modal::new(egui::Id::unique("recover")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new("Restore unsaved work?").size(14.0).family(theme::semibold()).color(Color32::WHITE));
            ui.add_space(2.0);
            ui.label(
                RichText::new("StrainVue did not close normally. These projects had changes that were not saved.")
                    .color(TEXT_DIM),
            );
            ui.add_space(8.0);
            for (i, r) in found.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&r.name).color(Color32::WHITE));
                        ui.label(RichText::new(format!("Autosaved {}", ago(r.when))).size(11.5).color(TEXT_DIM));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::primary_button(ui, "Restore", true).clicked() {
                            answer = Some((i, true));
                        }
                        if ui.button("Discard").clicked() {
                            answer = Some((i, false));
                        }
                    });
                });
                ui.add_space(4.0);
            }
            if found.len() > 1 {
                ui.separator();
                if ui.button("Discard all").clicked() {
                    discard_all = true;
                }
            }
        });
        if discard_all {
            found.iter().for_each(discard);
            self.autosave.found.clear();
        } else if let Some((i, restore)) = answer {
            let r = self.autosave.found.remove(i);
            if restore {
                // One project open at a time: the rest stay offered until handled.
                self.restore(r, ctx);
            } else {
                discard(&r);
            }
        }
    }
}
