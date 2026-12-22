//! Keeps a maximized window on Windows over the whole free area of the screen when the display
//! scale changes, or when it is moved to a display with another scale. Windows places a
//! maximized window so that its frame, whose width depends on the scale, lies just outside the
//! screen. winit then moves the window itself, by a size and a frame of the scale before: going
//! from 200 % to 100 % it ended 5 pixels past the top left corner, with a strip of the desktop
//! left at the right and the bottom. Maximizing again changes nothing, as it is maximized
//! already, so the window is placed here.

use std::time::{Duration, Instant};

/// How long the window is looked after once its scale changed: Windows and winit move it more
/// than once, the last time about a quarter of a second later.
const WATCH: Duration = Duration::from_millis(1500);
/// How often it is looked at meanwhile, as nothing else may ask for a frame.
const STEP: Duration = Duration::from_millis(100);

/// The scale of the window, and when it last changed.
#[derive(Default)]
pub struct ScaleWatch {
    scale: Option<f32>,
    changed: Option<Instant>,
}

impl ScaleWatch {
    /// Called once a frame: puts a maximized window right after a change of scale.
    pub fn follow(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if !cfg!(windows) || cfg!(test) {
            return;
        }
        let Some(scale) = ctx.input(|i| i.viewport().native_pixels_per_point) else {
            return;
        };
        if self.watching(scale, Instant::now()) {
            imp::fill_screen(frame);
            ctx.request_repaint_after(STEP);
        }
    }

    /// Whether the scale changed only just now. The one the window starts with is no change.
    fn watching(&mut self, scale: f32, now: Instant) -> bool {
        if self
            .scale
            .replace(scale)
            .is_some_and(|before| before != scale)
        {
            self.changed = Some(now);
        }
        self.changed
            .is_some_and(|at| now.duration_since(at) < WATCH)
    }
}

#[cfg(windows)]
mod imp {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsZoomed, SetWindowPos, SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYSIZEFRAME,
        SWP_NOACTIVATE, SWP_NOZORDER,
    };

    /// Places the window as Windows places a maximized one, if it is maximized and elsewhere:
    /// over the free area of its screen, with its frame outside.
    pub fn fill_screen(frame: &eframe::Frame) {
        let Ok(handle) = frame.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let window = handle.hwnd.get() as HWND;
        let mut now = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut screen = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: now,
            rcWork: now,
            dwFlags: 0,
        };
        // SAFETY: plain Win32 calls on the live eframe window, from its UI thread; the
        // structures are this function's own, and `cbSize` is set as GetMonitorInfoW requires.
        unsafe {
            if IsZoomed(window) == 0
                || GetWindowRect(window, &mut now) == 0
                || GetMonitorInfoW(
                    MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                    &mut screen,
                ) == 0
            {
                return;
            }
            let dpi = GetDpiForWindow(window);
            let padding = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            let across = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + padding;
            let down = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + padding;
            let area = screen.rcWork;
            let (left, top) = (area.left - across, area.top - down);
            let (right, bottom) = (area.right + across, area.bottom + down);
            if (now.left, now.top, now.right, now.bottom) != (left, top, right, bottom) {
                SetWindowPos(
                    window,
                    std::ptr::null_mut(),
                    left,
                    top,
                    right - left,
                    bottom - top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn fill_screen(_: &eframe::Frame) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first scale is where the window starts. Each change is followed for a while, and a
    /// second one within that time starts it anew.
    #[test]
    fn a_change_of_scale_is_followed_for_a_while() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut watch = ScaleWatch::default();
        assert!(!watch.watching(2.0, at(0)));
        assert!(!watch.watching(2.0, at(100)));
        assert!(watch.watching(1.0, at(5000)));
        assert!(watch.watching(1.0, at(6400)));
        assert!(!watch.watching(1.0, at(6500)));
        assert!(watch.watching(1.25, at(9000)));
        assert!(watch.watching(1.5, at(10000)));
        assert!(watch.watching(1.5, at(11400)));
        assert!(!watch.watching(1.5, at(11500)));
    }
}
