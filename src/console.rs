//! The console of the shell that started the program, on Windows.
//!
//! A release build is a program with windows, which starts without a console. It writes to the one
//! of the shell that started it, and leaves it once its window is open: from then on `Ctrl+C` at
//! the prompt, or closing the terminal, is not for OxideMerge, which may have unsaved changes.
//!
//! `oxidemerge.com` (`launcher/`) waits for this program where a shell would not. It names an event
//! in [`LAUNCHER_ENV`], which tells it that the window is open.

#[cfg(windows)]
use windows_sys::Win32::System::Console;

/// The event of the launcher that started this program, if one did.
#[cfg(windows)]
const LAUNCHER_ENV: &str = "OXIDEMERGE_LAUNCHER";

/// What the program has of the shell that started it.
#[derive(Clone, Default)]
pub struct Shell {
    /// Its console was joined. A debug build has a console by itself, and keeps it.
    #[cfg(windows)]
    joined: bool,
    #[cfg(windows)]
    launcher: Option<String>,
}

/// Joins the console of the shell that started the program, and takes [`LAUNCHER_ENV`] out of the
/// environment, so the programs this one starts do not inherit it. Called first thing, before any
/// other thread reads the environment.
pub fn join() -> Shell {
    #[cfg(windows)]
    {
        let launcher = std::env::var(LAUNCHER_ENV).ok();
        if std::env::var_os(LAUNCHER_ENV).is_some() {
            std::env::remove_var(LAUNCHER_ENV);
        }
        // SAFETY: takes a constant and changes only which console the process writes to.
        let joined = unsafe { Console::AttachConsole(Console::ATTACH_PARENT_PROCESS) } != 0;
        Shell {
            joined,
            launcher: launcher.filter(|name| name.starts_with("Local\\OxideMerge-")),
        }
    }
    #[cfg(not(windows))]
    Shell::default()
}

impl Shell {
    /// Called when the window is open. `awaited` says that the caller reads the exit code, as it
    /// does for a merge: the launcher then goes on waiting.
    pub fn window_opened(&self, awaited: bool) {
        #[cfg(windows)]
        {
            if self.joined {
                leave();
            }
            if let (Some(name), false) = (&self.launcher, awaited) {
                tell(name);
            }
        }
        #[cfg(not(windows))]
        let _ = awaited;
    }
}

/// Leaves the console. Output that goes to a file or a pipe still does.
#[cfg(windows)]
fn leave() {
    // SAFETY: the handles are only asked about and replaced by none, which Rust writes nothing to.
    unsafe {
        for which in [
            Console::STD_INPUT_HANDLE,
            Console::STD_OUTPUT_HANDLE,
            Console::STD_ERROR_HANDLE,
        ] {
            let mut mode = 0;
            if Console::GetConsoleMode(Console::GetStdHandle(which), &mut mode) != 0 {
                Console::SetStdHandle(which, std::ptr::null_mut());
            }
        }
        Console::FreeConsole();
    }
}

/// Sets the event `name` of the launcher.
#[cfg(windows)]
fn tell(name: &str) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` ends in a zero and outlives the call, and the handle is closed after its use.
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, 0, wide.as_ptr());
        if !event.is_null() {
            SetEvent(event);
            CloseHandle(event);
        }
    }
}
