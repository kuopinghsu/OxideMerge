//! Where the mouse pointer is over the window, asked of the system. While files are dragged in
//! from another program the window hears nothing of the pointer (winit reports no position for a
//! drag, and egui forgets the pointer once it leaves the window), so where they are dropped is
//! asked for here.

/// The pointer's position in egui points over this app's window, or `None` when it is over none
/// of them, or the system can't tell (Linux, and the tests, which move egui's pointer instead).
pub fn pointer(ctx: &egui::Context) -> Option<egui::Pos2> {
    if cfg!(test) {
        return None;
    }
    imp::pointer(ctx)
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{MainThreadMarker, NSPoint, NSRect};

    pub fn pointer(ctx: &egui::Context) -> Option<egui::Pos2> {
        let mtm = MainThreadMarker::new()?;
        let app = NSApplication::sharedApplication(mtm);
        // SAFETY: plain AppKit messages sent on the main thread, which `mtm` proves; the window
        // list is read while the app holds it.
        let (x, y) = unsafe {
            // In screen coordinates, from the bottom left of the main screen.
            let at: NSPoint = msg_send![class!(NSEvent), mouseLocation];
            // Front to back, so the window drawn over another is the one the pointer is in.
            let windows: *mut AnyObject = msg_send![&app, orderedWindows];
            if windows.is_null() {
                return None;
            }
            let count: usize = msg_send![windows, count];
            let mut found = None;
            for i in 0..count {
                let w: *mut AnyObject = msg_send![windows, objectAtIndex: i];
                let visible: bool = msg_send![w, isVisible];
                if !visible {
                    continue;
                }
                let frame: NSRect = msg_send![w, frame];
                let content: NSRect = msg_send![w, contentRectForFrameRect: frame];
                let inside = |r: NSRect| {
                    at.x >= r.origin.x
                        && at.x <= r.origin.x + r.size.width
                        && at.y >= r.origin.y
                        && at.y <= r.origin.y + r.size.height
                };
                if inside(frame) {
                    // From the content's top left, y downwards, as egui counts.
                    found = Some((
                        at.x - content.origin.x,
                        content.origin.y + content.size.height - at.y,
                    ));
                    break;
                }
            }
            found?
        };
        // AppKit points are egui's before its zoom.
        let zoom = ctx.zoom_factor();
        Some(egui::pos2(x as f32 / zoom, y as f32 / zoom))
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetCursorPos, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT,
    };

    pub fn pointer(ctx: &egui::Context) -> Option<egui::Pos2> {
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: plain Win32 calls with a point of our own, and a window handle the system
        // gave back, checked for null and for being this process's before it is used.
        unsafe {
            if GetCursorPos(&mut at) == 0 {
                return None;
            }
            let child = WindowFromPoint(at);
            if child.is_null() {
                return None;
            }
            let window = GetAncestor(child, GA_ROOT);
            if window.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, &mut pid);
            if pid != GetCurrentProcessId() || ScreenToClient(window, &mut at) == 0 {
                return None;
            }
        }
        // Client pixels, which egui divides by its pixels per point.
        let ppp = ctx.pixels_per_point();
        Some(egui::pos2(at.x as f32 / ppp, at.y as f32 / ppp))
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    pub fn pointer(_ctx: &egui::Context) -> Option<egui::Pos2> {
        None
    }
}
