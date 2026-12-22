//! `oxidemerge.com`: starts `oxidemerge.exe`, beside it, from a command line on Windows.
//!
//! A Windows program either has a console or opens windows. `oxidemerge.exe` opens windows, so
//! PowerShell and the `cmd` prompt do not wait for it: `$LASTEXITCODE` keeps its old value and
//! `> file` stays empty. This program has a console, and both find it first when `oxidemerge` is
//! typed, because Windows looks for `.com` before `.exe`. It passes on its arguments, input and
//! output, waits, and ends with the exit code of `oxidemerge.exe`.
//!
//! `oxidemerge.exe` tells through an event, named in `OXIDEMERGE_LAUNCHER`, that its window is
//! open (`src/console.rs`). The prompt then comes back, but only where a shell did not wait for
//! the window without this program either. A batch file, or a tool that runs `oxidemerge` and
//! reads the files it leaves, still waits until the window is closed.

#[cfg(not(windows))]
fn main() {
    eprintln!("oxidemerge.com is for Windows only");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    std::process::exit(windows::run());
}

/// Where the arguments start in a command line, after the name of the program and the spaces
/// that follow it. They are passed on as they are, so that no quote is lost.
#[cfg(any(windows, test))]
fn arguments_start(line: &[u16]) -> usize {
    let blank = |c: &u16| *c == u16::from(b' ') || *c == u16::from(b'\t');
    let quote = u16::from(b'"');
    let mut quoted = false;
    let name = line
        .iter()
        .position(|c| {
            quoted ^= *c == quote;
            !quoted && blank(c)
        })
        .unwrap_or(line.len());
    let spaces = line[name..].iter().take_while(|c| blank(c)).count();
    name + spaces
}

/// Whether the command `line` was typed at the prompt of `cmd`, which then does not wait for a
/// program with windows. `cmd` ends the title of its console with ` - ` and the command typed:
/// this one, or the name of the batch file this one is in.
#[cfg(any(windows, test))]
fn typed_at_prompt(title: &str, line: &str) -> bool {
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = words(line);
    !line.is_empty() && words(title).ends_with(&format!(" - {line}"))
}

#[cfg(windows)]
mod windows {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::ptr::null;
    use windows_sys::Win32::Foundation::{
        CloseHandle, BOOL, FALSE, HANDLE, INVALID_HANDLE_VALUE, TRUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Console::{
        FreeConsole, GetConsoleMode, GetConsoleProcessList, GetConsoleTitleW, GetStdHandle,
        SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Environment::GetCommandLineW;
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects, INFINITE};

    /// The exit code of `oxidemerge.exe`, or 2, its code for a failure, when it does not start.
    pub fn run() -> i32 {
        let program = match std::env::current_exe() {
            Ok(path) => path.with_file_name("oxidemerge.exe"),
            Err(e) => {
                eprintln!("error: {e}");
                return 2;
            }
        };
        let line = command_line();
        let title = console_title();
        // A console opened for this program alone, as Explorer or `Start-Process` does.
        // SAFETY: the list has room for the one process asked about.
        let own_console = unsafe { GetConsoleProcessList([0; 1].as_mut_ptr(), 1) } == 1;

        let name = format!("Local\\OxideMerge-{}", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` ends in a zero and outlives the call.
        let opened = unsafe { CreateEventW(null(), TRUE, FALSE, wide.as_ptr()) };
        // SAFETY: the handler only looks at its argument.
        unsafe { SetConsoleCtrlHandler(Some(on_ctrl), TRUE) };

        let mut command = std::process::Command::new(&program);
        let arguments = &line[super::arguments_start(&line)..];
        if !arguments.is_empty() {
            command.raw_arg(std::ffi::OsString::from_wide(arguments));
        }
        if !opened.is_null() {
            command.env("OXIDEMERGE_LAUNCHER", &name);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => {
                eprintln!("error: could not start {}: {e}", program.display());
                return 2;
            }
        };

        let handles = [child.as_raw_handle() as HANDLE, opened];
        let count = if opened.is_null() { 1 } else { 2 };
        // SAFETY: both handles are open until this function ends.
        let first = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), FALSE, INFINITE) };
        if first == WAIT_OBJECT_0 + 1 {
            if own_console {
                // Nobody typed in it: the empty console goes, and the window stays.
                // SAFETY: nothing is written to the console after this.
                unsafe { FreeConsole() };
            } else if writes_to_console()
                && (super::typed_at_prompt(&title, &String::from_utf16_lossy(&line))
                    || started_by_powershell())
            {
                return 0;
            }
        }
        match child.wait() {
            Ok(status) => status.code().unwrap_or(2),
            Err(e) => {
                eprintln!("error: {e}");
                2
            }
        }
    }

    /// `Ctrl+C` is for `oxidemerge.exe`, whose exit code this program still waits for.
    unsafe extern "system" fn on_ctrl(event: u32) -> BOOL {
        BOOL::from(event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT)
    }

    fn command_line() -> Vec<u16> {
        // SAFETY: Windows keeps this text, which ends in a zero, as long as the program runs.
        unsafe {
            let line = GetCommandLineW();
            let len = (0..).take_while(|&i| *line.add(i) != 0).count();
            std::slice::from_raw_parts(line, len).to_vec()
        }
    }

    fn console_title() -> String {
        let mut title = vec![0; 32_768];
        // SAFETY: the length given is that of the buffer.
        let len = unsafe { GetConsoleTitleW(title.as_mut_ptr(), title.len() as u32) } as usize;
        String::from_utf16_lossy(&title[..len.min(title.len())])
    }

    /// Whether the output goes to the console, not to a file, a pipe or a variable: a shell that
    /// takes the output waits for its end.
    fn writes_to_console() -> bool {
        let mut mode = 0;
        // SAFETY: any handle may be asked about, and a console only fills in `mode`.
        unsafe { GetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), &mut mode) != 0 }
    }

    /// Whether PowerShell started this program: it never waits for a program with windows, at
    /// its prompt or in a script.
    fn started_by_powershell() -> bool {
        let processes = processes();
        let me = std::process::id();
        processes
            .iter()
            .find(|(id, _, _)| *id == me)
            .and_then(|(_, parent, _)| processes.iter().find(|(id, _, _)| id == parent))
            .is_some_and(|(_, _, name)| {
                ["powershell.exe", "pwsh.exe"]
                    .iter()
                    .any(|shell| name.eq_ignore_ascii_case(shell))
            })
    }

    /// The number, the parent's number and the file name of each process.
    fn processes() -> Vec<(u32, u32, String)> {
        let mut found = Vec::new();
        // SAFETY: `entry` has its size set, as the calls ask, and the snapshot is closed after.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return found;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot, &mut entry);
            while more != 0 {
                let name = &entry.szExeFile;
                let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
                found.push((
                    entry.th32ProcessID,
                    entry.th32ParentProcessID,
                    String::from_utf16_lossy(&name[..len]),
                ));
                more = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_are_passed_on_as_they_were_written() {
        for (line, arguments) in [
            ("oxidemerge", ""),
            ("oxidemerge   a b", "a b"),
            (r#""C:\my tools\oxidemerge.com" a "b  c""#, r#"a "b  c""#),
            (
                r#"C:\"my tools"\oxidemerge.com -r "C:\x y""#,
                r#"-r "C:\x y""#,
            ),
            ("oxidemerge\t--cli  a ", "--cli  a "),
            ("oxidemerge  ", ""),
            ("", ""),
        ] {
            let wide: Vec<u16> = line.encode_utf16().collect();
            let rest = String::from_utf16_lossy(&wide[arguments_start(&wide)..]);
            assert_eq!(rest, arguments, "{line}");
        }
    }

    #[test]
    fn a_command_typed_at_the_cmd_prompt_is_told_from_one_in_a_batch_file() {
        let cmd = r"C:\Windows\System32\cmd.exe";
        for (title, line, typed) in [
            (format!("{cmd} - oxidemerge  a b"), "oxidemerge   a b", true),
            (format!("mine - {cmd} - oxidemerge"), "oxidemerge ", true),
            // A batch file, one typed with arguments, and `cmd /c`, which leaves the title.
            (format!("{cmd} - compare.cmd"), "oxidemerge  a b", false),
            (
                format!("{cmd} - my-oxidemerge a b"),
                "oxidemerge a b",
                false,
            ),
            (format!("{cmd} - oxidemerge a"), "oxidemerge a b", false),
            (cmd.to_string(), "oxidemerge a b", false),
            ("Windows PowerShell".to_string(), "oxidemerge a b", false),
            (String::new(), "", false),
            (format!("{cmd} - "), "", false),
        ] {
            assert_eq!(typed_at_prompt(&title, line), typed, "{title:?} {line:?}");
        }
    }
}
