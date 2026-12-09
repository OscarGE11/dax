//! macOS Finder document-open (`application:openURLs:`) bridge for `winit` / `eframe`.
//!
//! On macOS, double-clicking a `.md` file in Finder or choosing *Open With → daX* sends an
//! Apple Event (`kAEOpenDocuments`) to `NSApplication`'s delegate via `application:openURLs:`
//! rather than passing the path through CLI `argv`. Because `winit 0.30`'s
//! `WinitApplicationDelegate` does not implement `application:openURLs:`, AppKit otherwise
//! rejects the file with "daX cannot open files in the Markdown Document format".
//!
//! This module observes `NSApplicationWillFinishLaunchingNotification` (which fires after
//! `winit` assigns its delegate and before AppKit dispatches `kAEOpenDocuments`), adds
//! `application:openURLs:` to the live delegate class, queues incoming local file paths,
//! and wakes `egui::Context` so `DaxApp` opens each file in a Markdown tab.

use std::path::PathBuf;

/// Register the macOS `application:openURLs:` hook before starting the `eframe` event loop.
/// No-op on non-macOS platforms.
pub fn install_open_files_hook() {
    #[cfg(target_os = "macos")]
    macos_impl::install_open_files_hook();
}

/// Provide the live `egui::Context` so incoming Finder open events trigger an immediate repaint.
/// No-op on non-macOS platforms.
pub fn set_repaint_context(ctx: eframe::egui::Context) {
    #[cfg(target_os = "macos")]
    macos_impl::set_repaint_context(ctx);
    #[cfg(not(target_os = "macos"))]
    let _ = ctx;
}

/// Drain any file paths delivered by macOS Finder / LaunchServices since the last poll.
pub fn drain_opened_files() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos_impl::drain_opened_files()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Imp, ProtocolObject, Sel};
    use objc2::{ClassType, DeclaredClass, declare_class, msg_send_id, mutability, sel};
    use objc2_app_kit::{NSApplication, NSApplicationWillFinishLaunchingNotification};
    use objc2_foundation::{
        MainThreadMarker, NSArray, NSNotification, NSNotificationCenter, NSObject, NSURL,
    };

    static PENDING_FILES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static WAKE_CTX: Mutex<Option<eframe::egui::Context>> = Mutex::new(None);
    static DELEGATE_HOOKED: AtomicBool = AtomicBool::new(false);
    static OBSERVER_REGISTERED: AtomicBool = AtomicBool::new(false);

    declare_class!(
        struct DaxLaunchObserver;

        unsafe impl ClassType for DaxLaunchObserver {
            type Super = NSObject;
            type Mutability = mutability::MainThreadOnly;
            const NAME: &'static str = "DaxLaunchObserver";
        }

        impl DeclaredClass for DaxLaunchObserver {}

        unsafe impl DaxLaunchObserver {
            #[method(willFinishLaunching:)]
            fn will_finish_launching(&self, _notification: &NSNotification) {
                unsafe { attach_to_delegate() };
            }
        }
    );

    extern "C" fn application_open_urls(
        _this: &AnyObject,
        _sel: Sel,
        _app: &NSApplication,
        urls: &NSArray<NSURL>,
    ) {
        let mut collected = Vec::new();
        for idx in 0..urls.len() {
            let Some(url) = urls.get(idx) else {
                continue;
            };
            // SAFETY: `NSURL::isFileURL` and `NSURL::path` are standard read-only Foundation getters.
            let is_file = unsafe { url.isFileURL() };
            if !is_file {
                continue;
            }
            if let Some(ns_path) = unsafe { url.path() } {
                let s = ns_path.to_string();
                if !s.is_empty() {
                    collected.push(PathBuf::from(s));
                }
            }
        }

        if collected.is_empty() {
            return;
        }

        if let Ok(mut queue) = PENDING_FILES.lock() {
            queue.extend(collected);
        }
        if let Ok(guard) = WAKE_CTX.lock() {
            if let Some(ctx) = guard.as_ref() {
                ctx.request_repaint();
            }
        }
    }

    /// Attach `application:openURLs:` onto `winit`'s `NSApplicationDelegate` class once.
    unsafe fn attach_to_delegate() {
        if DELEGATE_HOOKED.swap(true, Ordering::SeqCst) {
            return;
        }

        let Some(mtm) = MainThreadMarker::new() else {
            DELEGATE_HOOKED.store(false, Ordering::SeqCst);
            return;
        };

        let app = NSApplication::sharedApplication(mtm);
        let cls_ptr: *mut objc2::ffi::objc_class = if let Some(delegate) = app.delegate() {
            let raw_obj = (&*delegate as *const ProtocolObject<_>).cast::<objc2::ffi::objc_object>();
            objc2::ffi::object_getClass(raw_obj).cast_mut()
        } else if let Some(cls) = AnyClass::get("WinitApplicationDelegate") {
            (cls as *const AnyClass)
                .cast::<objc2::ffi::objc_class>()
                .cast_mut()
        } else {
            DELEGATE_HOOKED.store(false, Ordering::SeqCst);
            return;
        };

        if cls_ptr.is_null() {
            DELEGATE_HOOKED.store(false, Ordering::SeqCst);
            return;
        }

        type OpenUrlsFn = extern "C" fn(&AnyObject, Sel, &NSApplication, &NSArray<NSURL>);
        let imp: Imp = std::mem::transmute::<OpenUrlsFn, Imp>(application_open_urls);
        let sel_ptr = objc2::ffi::sel_registerName(b"application:openURLs:\0".as_ptr().cast());
        let types = b"v@:@@\0".as_ptr().cast();
        let _ = objc2::ffi::class_addMethod(cls_ptr, sel_ptr, Some(imp), types);
    }

    pub fn install_open_files_hook() {
        if OBSERVER_REGISTERED.swap(true, Ordering::SeqCst) {
            return;
        }

        unsafe {
            let observer: Retained<DaxLaunchObserver> =
                msg_send_id![DaxLaunchObserver::class(), new];
            let center = NSNotificationCenter::defaultCenter();
            center.addObserver_selector_name_object(
                &observer,
                sel!(willFinishLaunching:),
                Some(NSApplicationWillFinishLaunchingNotification),
                None,
            );
            // Keep the observer alive for the lifetime of the process.
            std::mem::forget(observer);

            // Also attach immediately if the delegate class is already registered.
            attach_to_delegate();
        }
    }

    pub fn set_repaint_context(ctx: eframe::egui::Context) {
        if let Ok(mut guard) = WAKE_CTX.lock() {
            *guard = Some(ctx);
        }
        unsafe {
            attach_to_delegate();
        }
    }

    pub fn drain_opened_files() -> Vec<PathBuf> {
        if let Ok(mut queue) = PENDING_FILES.lock() {
            std::mem::take(&mut *queue)
        } else {
            Vec::new()
        }
    }
}
