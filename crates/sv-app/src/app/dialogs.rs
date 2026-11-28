//! File dialogs that never block a frame.
//!
//! A blocking dialog runs its own event loop inside the frame that opened it. On macOS,
//! anything the window receives meanwhile (a file dragged onto it, say) is handed to
//! winit while winit is still inside that frame, and winit aborts the app. So dialogs
//! open as sheets on the window, and the chosen path comes back on a later frame.

use super::*;
use sv_core::project as proj;
use std::future::Future;
use std::sync::mpsc::{Receiver, channel};
use std::task::{Context, Poll, Wake, Waker};

/// What to do with the path a dialog returns.
pub(super) enum DialogFor {
    Open,
    Import,
    /// Save the project there, then carry on with what the user asked for, if anything.
    Save(Option<project::Pending>),
    ExportPng,
    ExportVtu,
}

pub(super) struct DialogJob {
    what: DialogFor,
    rx: Receiver<Option<PathBuf>>,
}

/// Run a future to completion on the current thread.
fn block_on<F: Future>(f: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(std::sync::Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

impl App {
    /// A dialog is open; new ones, drops and file shortcuts wait until it closes.
    pub(super) fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    /// Show `dialog` (built on this thread, as macOS requires) and handle its answer later.
    pub(super) fn spawn_dialog<F>(&mut self, what: DialogFor, dialog: F, ctx: &egui::Context)
    where
        F: Future<Output = Option<rfd::FileHandle>> + Send + 'static,
    {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let path = block_on(dialog).map(|h| h.path().to_path_buf());
            let _ = tx.send(path);
            ctx.request_repaint();
        });
        self.dialog = Some(DialogJob { what, rx });
    }

    /// Act on a dialog's answer once it arrives.
    pub(super) fn poll_dialog(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.dialog else { return };
        let path = match job.rx.try_recv() {
            Ok(p) => p,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        let Some(job) = self.dialog.take() else { return };
        let Some(path) = path else { return };
        match job.what {
            DialogFor::Open => self.open_path(&path, ctx),
            DialogFor::Import => {
                if !self.in_project {
                    self.new_project();
                }
                self.import_part(&path, ctx);
            }
            DialogFor::Save(then) => {
                let mut path = path;
                if !proj::is_project(&path) {
                    path.set_extension(proj::EXTENSION);
                }
                self.save_to(&path);
                if let Some(what) = then
                    && !self.dirty
                {
                    self.run_pending(what, ctx);
                }
            }
            DialogFor::ExportPng => self.write_png(&path),
            DialogFor::ExportVtu => self.write_vtu(&path),
        }
    }
}
