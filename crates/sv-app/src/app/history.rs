//! Undo and redo. The whole setup (`Study`) is snapshotted after each finished edit: a
//! slider drag or a typed number counts as one step once the pointer is released or the
//! field loses focus. Undoing restores the snapshot and redoes only what it needs (moving
//! the part, or meshing again when the part or mesh settings differ).

use super::*;

/// Steps kept.
const DEPTH: usize = 200;

#[derive(Default)]
pub(super) struct History {
    undo: Vec<Study>,
    redo: Vec<Study>,
    /// The last settled state and its serialisation (to notice changes cheaply).
    committed: Option<(String, Study)>,
}

fn key(s: &Study) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

impl History {
    /// Forget everything (a different project or part).
    pub fn reset(&mut self, now: &Study) {
        self.undo.clear();
        self.redo.clear();
        self.committed = Some((key(now), now.clone()));
    }
    /// Take the current state as settled without recording a step (changes the app made
    /// by itself, such as putting a fresh import on the floor).
    pub fn absorb(&mut self, now: &Study) {
        self.committed = Some((key(now), now.clone()));
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

impl App {
    /// End of every frame: once the setup has changed and the edit is finished, record the
    /// state before it as one undo step.
    pub(super) fn history_tick(&mut self, ctx: &egui::Context) {
        if !self.in_project {
            return;
        }
        let editing = ctx.input(|i| i.pointer.any_down()) || ctx.egui_wants_keyboard_input();
        if editing {
            return;
        }
        self.history_commit();
    }

    fn history_commit(&mut self) {
        let now = key(&self.study);
        match &self.history.committed {
            Some((k, _)) if *k == now => {}
            Some(_) => {
                let (_, before) = self.history.committed.take().unwrap();
                self.history.undo.push(before);
                if self.history.undo.len() > DEPTH {
                    self.history.undo.remove(0);
                }
                self.history.redo.clear();
                self.history.committed = Some((now, self.study.clone()));
            }
            None => self.history.committed = Some((now, self.study.clone())),
        }
    }

    pub(super) fn undo(&mut self, ctx: &egui::Context) {
        self.history_commit();
        if let Some(prev) = self.history.undo.pop() {
            let cur = std::mem::replace(&mut self.study, prev);
            self.history.redo.push(cur.clone());
            self.after_history_jump(&cur, ctx);
            self.status = "Undone".into();
        }
    }

    pub(super) fn redo(&mut self, ctx: &egui::Context) {
        self.history_commit();
        if let Some(next) = self.history.redo.pop() {
            let cur = std::mem::replace(&mut self.study, next);
            self.history.undo.push(cur.clone());
            self.after_history_jump(&cur, ctx);
            self.status = "Redone".into();
        }
    }

    /// The setup jumped from `old` to the current one: bring the view and results along.
    fn after_history_jump(&mut self, old: &Study, ctx: &egui::Context) {
        self.history.committed = Some((key(&self.study), self.study.clone()));
        if self.selected.is_some_and(|i| !self.item_exists(i)) {
            self.selected = None;
        }
        self.picking = false;
        self.face_sel.clear();
        self.split_draft = None;
        self.dirty = true;
        let remesh = serde_json::to_string(&old.geometry).ok() != serde_json::to_string(&self.study.geometry).ok()
            || old.mesh.size != self.study.mesh.size
            || old.mesh.merge_gap != self.study.mesh.merge_gap;
        if remesh {
            self.rebuild_model(ctx);
        } else if old.placement != self.study.placement || old.mesh.splits != self.study.mesh.splits {
            self.apply_placement();
        } else {
            self.on_study_changed();
        }
    }
}
