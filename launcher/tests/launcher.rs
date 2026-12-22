//! The launcher beside a stand-in for `oxidemerge.exe`: a copy of `cmd.exe`, whose own options
//! end it with any code. The Windows job of the CI runs it with OxideMerge itself, from
//! PowerShell and `cmd`.
#![cfg(windows)]

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A folder with `oxidemerge.com`, removed at the end.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("oxidemerge launcher {name} {id}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(
            env!("CARGO_BIN_EXE_oxidemerge-launcher"),
            dir.join("oxidemerge.com"),
        )
        .unwrap();
        Dir(dir)
    }

    fn with_stand_in(name: &str) -> Dir {
        let dir = Dir::new(name);
        let cmd = Path::new(&std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
        std::fs::copy(cmd, dir.0.join("oxidemerge.exe")).unwrap();
        dir
    }

    fn run(&self, arguments: &str) -> Output {
        Command::new(self.0.join("oxidemerge.com"))
            .raw_arg(arguments)
            .output()
            .unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_exit_code_the_output_and_the_quotes_of_the_arguments_come_through() {
    let dir = Dir::with_stand_in("code");
    for code in [0, 1, 2, 77] {
        assert_eq!(
            dir.run(&format!("/c exit {code}")).status.code(),
            Some(code)
        );
    }
    let out = dir.run(r#"/c echo "a  b" c&echo wrong>&2"#);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), r#""a  b" c"#);
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "wrong");
}

/// Whoever takes the output reads the result too, so an open window does not end the wait.
#[test]
fn a_caller_that_takes_the_output_waits_for_the_window_to_close() {
    let dir = Dir::with_stand_in("window");
    let out = dir.run(
        "/c powershell -NoProfile -Command \"[Threading.EventWaitHandle]::OpenExisting(\
         $env:OXIDEMERGE_LAUNCHER).Set(); Start-Sleep 1; 'closed'\" & exit 5",
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(5), "{said}");
    assert!(said.contains("True") && said.contains("closed"), "{said}");
}

#[test]
fn a_missing_program_is_named() {
    let out = Dir::new("alone").run("a b");
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("oxidemerge.exe"), "{said}");
}
