//! Files the operating system asks the app to open (double-click in Finder, "Open With",
//! dropping on the Dock icon). macOS delivers these as Apple "open documents" events,
//! not as command-line arguments; they are queued here and the app picks them up.

use std::path::PathBuf;
use std::sync::Mutex;

static QUEUE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static WAKE: Mutex<Option<eframe::egui::Context>> = Mutex::new(None);

/// Files waiting to be opened (oldest first).
pub fn take() -> Vec<PathBuf> {
    std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Repaint this context when a file arrives, so it opens without waiting for input.
pub fn set_wake(ctx: &eframe::egui::Context) {
    *WAKE.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx.clone());
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn push(p: PathBuf) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push(p);
    if let Some(ctx) = WAKE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        ctx.request_repaint();
    }
}

/// Start listening. Call once, before the event loop starts.
#[cfg(target_os = "macos")]
pub fn register() {
    mac::register();
}

#[cfg(not(target_os = "macos"))]
pub fn register() {}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{ClassType, define_class, msg_send, sel};
    use objc2_foundation::{NSNotificationCenter, NSString, NSURL};

    const fn four(c: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*c)
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "StrainVueOpenFiles"]
        struct Handler;

        impl Handler {
            /// AppKit installs its own Apple-event handlers before this notification, so
            /// ours goes in here (Apple's documented place) and wins.
            #[unsafe(method(willFinishLaunching:))]
            fn will_finish_launching(&self, _note: &AnyObject) {
                unsafe {
                    let manager: Retained<AnyObject> =
                        msg_send![objc2::class!(NSAppleEventManager), sharedAppleEventManager];
                    let _: () = msg_send![
                        &*manager,
                        setEventHandler: self,
                        andSelector: sel!(openDocuments:withReply:),
                        forEventClass: four(b"aevt"),
                        andEventID: four(b"odoc")
                    ];
                }
            }

            #[unsafe(method(openDocuments:withReply:))]
            fn open_documents(&self, event: &AnyObject, _reply: &AnyObject) {
                unsafe {
                    let list: Option<Retained<AnyObject>> = msg_send![event, paramDescriptorForKeyword: four(b"----")];
                    let Some(list) = list else { return };
                    let n: isize = msg_send![&*list, numberOfItems];
                    let items: Vec<Retained<AnyObject>> = if n == 0 {
                        vec![list]
                    } else {
                        (1..=n).filter_map(|i| msg_send![&*list, descriptorAtIndex: i]).collect()
                    };
                    for item in items {
                        let url: Option<Retained<NSURL>> = msg_send![&*item, fileURLValue];
                        if let Some(path) = url.and_then(|u| u.path()) {
                            super::push(path.to_string().into());
                        }
                    }
                }
            }
        }
    );

    pub fn register() {
        let handler: Retained<Handler> = unsafe { msg_send![Handler::class(), new] };
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &handler,
                sel!(willFinishLaunching:),
                Some(&NSString::from_str("NSApplicationWillFinishLaunchingNotification")),
                None,
            );
        }
        // Lives as long as the app.
        std::mem::forget(handler);
    }
}
