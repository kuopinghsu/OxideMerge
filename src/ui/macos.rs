//! macOS application quitting.

use std::sync::atomic::{AtomicBool, Ordering};

use objc2::runtime::{AnyObject, Sel};
use objc2::{ffi, msg_send, sel};
use objc2_app_kit::NSApplication;
use objc2_foundation::MainThreadMarker;

/// Quitting must go through the window's close first: some tab has unsaved changes, or a
/// synchronization is under way. Kept up to date by the app every frame.
static GUARDED: AtomicBool = AtomicBool::new(false);

pub fn set_guarded(guarded: bool) {
    GUARDED.store(guarded, Ordering::Relaxed);
}

const TERMINATE_CANCEL: usize = 0;
const TERMINATE_NOW: usize = 1;

/// `-applicationShouldTerminate:`: with unsaved changes, a synchronization running or a file of
/// a comparison in parts being written, quitting (⌘Q, the Dock, logging out) closes the window
/// instead, which asks about the changes first or refuses until the work ends.
extern "C" fn should_terminate(_this: &AnyObject, _cmd: Sel, _sender: *mut AnyObject) -> usize {
    if !GUARDED.load(Ordering::Relaxed) {
        return TERMINATE_NOW;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return TERMINATE_NOW;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: plain AppKit messages sent on the main thread, which `mtm` proves.
    unsafe {
        // A hidden app (⌘H) has no visible window; it is shown again to ask.
        let hidden: bool = msg_send![&app, isHidden];
        if hidden {
            let _: () = msg_send![&app, unhide: std::ptr::null::<AnyObject>()];
        }
        let windows: *mut AnyObject = msg_send![&app, windows];
        if windows.is_null() {
            return TERMINATE_NOW;
        }
        let count: usize = msg_send![windows, count];
        for i in 0..count {
            let w: *mut AnyObject = msg_send![windows, objectAtIndex: i];
            let main: bool = msg_send![w, canBecomeMainWindow];
            let mini: bool = msg_send![w, isMiniaturized];
            let visible: bool = msg_send![w, isVisible];
            if !main || !(mini || visible || hidden) {
                continue;
            }
            if mini {
                let _: () = msg_send![w, deminiaturize: std::ptr::null::<AnyObject>()];
            }
            // Asked straight, the window delegate turns the close into the app's prompt;
            // `performClose:` would also beep, as the window does not close at once.
            let delegate: *mut AnyObject = msg_send![w, delegate];
            let asks: bool = !delegate.is_null()
                && msg_send![delegate, respondsToSelector: sel!(windowShouldClose:)];
            if asks {
                let _: bool = msg_send![delegate, windowShouldClose: w];
            } else {
                let _: () = msg_send![w, performClose: std::ptr::null::<AnyObject>()];
            }
            return TERMINATE_CANCEL;
        }
    }
    TERMINATE_NOW
}

/// Has quitting the app ask about unsaved changes, or wait for a synchronization, however it
/// is asked to quit.
pub fn ask_before_quitting() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: the delegate is winit's, alive for the whole run; the method added matches the
    // signature AppKit calls it with ("Q@:@": NSUInteger return, self, _cmd, sender).
    unsafe {
        let delegate: *mut AnyObject = msg_send![&app, delegate];
        if delegate.is_null() {
            return;
        }
        let class = ffi::object_getClass(delegate as *const ffi::objc_object);
        let imp: unsafe extern "C" fn(&AnyObject, Sel, *mut AnyObject) -> usize = should_terminate;
        // Replacing adds the method when the class has none, and takes over one it has.
        ffi::class_replaceMethod(
            class as *mut ffi::objc_class,
            sel!(applicationShouldTerminate:).as_ptr(),
            Some(std::mem::transmute::<
                unsafe extern "C" fn(&AnyObject, Sel, *mut AnyObject) -> usize,
                unsafe extern "C" fn(),
            >(imp)),
            c"Q@:@".as_ptr(),
        );
    }
}
