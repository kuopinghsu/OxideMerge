//! Files and folders of a Perforce depot as they were at a revision, read with `p4 print`
//! into a temporary folder. Only `where`, `files` and `print` are run: nothing is synced,
//! opened or changed in the workspace, and no shell stands between the arguments and `p4`.
//!
//! A revision is what follows a file in Perforce: `#3` or `#head` (file revisions), `@1234`
//! (a changelist), `@label` (a label, a client or a date). A bare number is a changelist and
//! a bare name a label, so `1234` and `@1234` are the same.

use super::git;
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// The most a captured revision may hold, as for the other systems.
const MAX_BYTES: u64 = 8 << 30;
const MAX_FILES: u64 = 500_000;

#[cfg(test)]
thread_local! {
    /// The program run in place of `p4`, for tests without a server.
    pub(crate) static PROGRAM: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

fn command(dir: &Path, args: &[&str]) -> std::process::Command {
    #[cfg(test)]
    if let Some(p) = PROGRAM.with(|p| p.borrow().clone()) {
        let mut cmd = git::tool(&p.display().to_string(), dir);
        cmd.args(args);
        return cmd;
    }
    // Its input is empty (see `git::run_cancellable`), so it cannot wait on a password typed.
    let mut cmd = git::tool("p4", dir);
    cmd.args(args);
    cmd
}

/// What `p4` printed, or why it failed, said plainly when that is a sign-in or a server.
fn run(dir: &Path, args: &[&str], cancel: &AtomicBool) -> Result<Vec<u8>> {
    git::run_cancellable(command(dir, args), cancel).map_err(explain)
}

fn explain(e: anyhow::Error) -> anyhow::Error {
    let text = format!("{e:#}");
    if text.contains("P4PASSWD") || text.contains("please login") || text.contains("expired") {
        e.context("Perforce: not signed in to the server (run p4 login)")
    } else if text.contains("Connect to server failed") || text.contains("TCP connect") {
        e.context("Perforce: the server could not be reached")
    } else {
        e
    }
}

/// `spec` as the revision part of a Perforce file spec: `#…` or `@…`.
pub fn rev_suffix(spec: &str) -> Result<String> {
    let spec = spec.trim();
    let suffix = match spec {
        "" => "#head".to_string(),
        s if s.starts_with('#') || s.starts_with('@') => s.to_string(),
        s if s.bytes().all(|b| b.is_ascii_digit()) => format!("@{s}"),
        s => format!("@{s}"),
    };
    let body = &suffix[1..];
    if body.is_empty()
        || body.starts_with('-')
        || body
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '*' | '%' | '#' | '@'))
        || body.contains("...")
    {
        bail!("invalid Perforce revision: {spec}");
    }
    Ok(suffix)
}

/// A local path or name as Perforce reads it: `@ # % *` written as `%40 %23 %25 %2A`.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '%' => out.push_str("%25"),
            '@' => out.push_str("%40"),
            '#' => out.push_str("%23"),
            '*' => out.push_str("%2A"),
            c => out.push(c),
        }
    }
    out
}

/// A depot name as written on disk: the escapes of [`escape`] undone.
fn unescape(s: &str) -> String {
    s.replace("%40", "@")
        .replace("%23", "#")
        .replace("%2A", "*")
        .replace("%2a", "*")
        .replace("%25", "%")
}

/// The records of `p4 -ztag` output: `... key value` lines, a blank line between records.
fn records(out: &[u8]) -> Vec<HashMap<String, String>> {
    let mut all = Vec::new();
    let mut cur = HashMap::new();
    for line in String::from_utf8_lossy(out).lines() {
        match line.strip_prefix("... ") {
            Some(kv) => {
                let (k, v) = kv.split_once(' ').unwrap_or((kv, ""));
                cur.insert(k.to_string(), v.to_string());
            }
            None if line.trim().is_empty() && !cur.is_empty() => {
                all.push(std::mem::take(&mut cur));
            }
            None => {}
        }
    }
    if !cur.is_empty() {
        all.push(cur);
    }
    all
}

/// Whether `path` names a place in the depot (`//depot/…`) rather than a local file: a
/// `//server/share` path that exists here (Windows) is local.
pub fn is_depot_path(path: &Path) -> bool {
    path.to_string_lossy().starts_with("//") && std::fs::symlink_metadata(path).is_err()
}

/// The depot path of local `path` (with `/...` for a folder), from the workspace mapping.
fn depot_of(path: &Path, folder: bool, cancel: &AtomicBool) -> Result<String> {
    let dir = if folder {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    let mut spec = escape(&path.display().to_string());
    if folder {
        spec.push_str("/...");
    }
    let out = run(dir, &["-ztag", "where", &spec], cancel)?;
    records(&out)
        .into_iter()
        .rev()
        // a line starting `-` maps the path out of the workspace
        .find(|r| !r.contains_key("unmap"))
        .and_then(|r| r.get("depotFile").cloned())
        .with_context(|| format!("{} is not mapped in the Perforce workspace", path.display()))
}

/// Whether one name of a depot path is safe to write under the copy.
fn safe_name(rel: &str) -> bool {
    !rel.is_empty()
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != ".." && !c.contains(['\\', ':', '\0']))
}

/// The folder a command runs in: the file's folder, or the current folder for a depot path.
fn work_dir(path: &Path) -> PathBuf {
    if is_depot_path(path) {
        std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir())
    } else if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or_default()
    }
}

/// What a capture of one side found.
pub struct Copy {
    pub temp: tempfile::TempDir,
    pub copy: PathBuf,
    /// The file is not in that revision (deleted, or not yet added): an empty side.
    pub missing: bool,
    /// Depot files left out: names not valid here.
    pub skipped: Vec<String>,
}

/// Whether `path` is a folder: one here, or in the depot one with files under it at any of
/// `revs`, so that a folder not there yet at one of them is an empty folder on that side, not a
/// file.
pub fn is_folder(path: &Path, revs: &[&str], cancel: &AtomicBool) -> Result<bool> {
    if !is_depot_path(path) {
        return Ok(path.is_dir());
    }
    let dir = work_dir(path);
    for rev in revs {
        let spec = format!("{}/...{}", path.display(), rev_suffix(rev)?);
        if !files(&dir, &spec, cancel)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// File or folder `path` (local in a workspace, or `//depot/…`) as it was at `rev`; `folder`
/// says which (see [`is_folder`]).
pub fn copy_of(path: &Path, rev: &str, folder: bool, cancel: &AtomicBool) -> Result<Copy> {
    let suffix = rev_suffix(rev)?;
    let dir = work_dir(path);
    let depot = is_depot_path(path);
    let name = path
        .file_name()
        .map(|n| unescape(&n.to_string_lossy()))
        .unwrap_or_else(|| "depot".into());
    let temp = tempfile::Builder::new()
        .prefix("oxidemerge-p4-")
        .tempdir()?;
    let copy = temp.path().join(&name);
    let mut skipped = Vec::new();
    if !folder {
        let file = if depot {
            path.display().to_string()
        } else {
            depot_of(path, false, cancel)?
        };
        let Some((listed, file_rev)) = files(&dir, &format!("{file}{suffix}"), cancel)?
            .into_iter()
            .next()
        else {
            std::fs::write(&copy, b"")?;
            return Ok(Copy {
                temp,
                copy,
                missing: true,
                skipped,
            });
        };
        print(&dir, &format!("{listed}#{file_rev}"), &copy, cancel)?;
        return Ok(Copy {
            temp,
            copy,
            missing: false,
            skipped,
        });
    }
    std::fs::create_dir_all(&copy)?;
    let root = if depot {
        format!("{}/...", path.display().to_string().trim_end_matches('/'))
    } else {
        depot_of(path, true, cancel)?
    };
    let prefix = root.trim_end_matches("...").to_string();
    let (mut count, mut bytes) = (0u64, 0u64);
    for (file, file_rev) in files(&dir, &format!("{root}{suffix}"), cancel)? {
        let Some(rel) = file.strip_prefix(&prefix) else {
            continue;
        };
        let rel = unescape(rel);
        if !safe_name(&rel) {
            skipped.push(rel);
            continue;
        }
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("stopped");
        }
        let dest = copy.join(&rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // The very revision listed, so a change submitted meanwhile is not mixed in.
        print(&dir, &format!("{file}#{file_rev}"), &dest, cancel)?;
        count += 1;
        bytes += std::fs::metadata(&dest).map_or(0, |m| m.len());
        if count > MAX_FILES || bytes > MAX_BYTES {
            bail!(
                "stopped after {} GB or {} files; export a smaller revision or folder",
                MAX_BYTES >> 30,
                MAX_FILES
            );
        }
    }
    Ok(Copy {
        temp,
        copy,
        missing: false,
        skipped,
    })
}

/// The files of `spec` there at its revision, each with its revision number: deleted ones
/// are left out. None at all is an empty list, not an error.
fn files(dir: &Path, spec: &str, cancel: &AtomicBool) -> Result<Vec<(String, String)>> {
    let out = match run(dir, &["-ztag", "files", spec], cancel) {
        Ok(out) => out,
        Err(e) => {
            let text = format!("{e:#}");
            if text.contains("no such file") || text.contains("not in label") {
                return Ok(Vec::new());
            }
            return Err(e);
        }
    };
    Ok(records(&out)
        .into_iter()
        .filter(|r| {
            !r.get("action")
                .is_some_and(|a| a.contains("delete") || a == "purge" || a == "archive")
        })
        .filter_map(|r| Some((r.get("depotFile")?.clone(), r.get("rev")?.clone())))
        .collect())
}

/// Writes the file of `spec` to `dest`, bounded like the other systems' exports.
fn print(dir: &Path, spec: &str, dest: &Path, cancel: &AtomicBool) -> Result<()> {
    git::run_to_file(
        command(dir, &["print", "-q", spec]),
        dest,
        MAX_BYTES,
        cancel,
    )
    .map_err(explain)
    .with_context(|| spec.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_are_written_as_perforce_reads_them() {
        assert_eq!(rev_suffix("1234").unwrap(), "@1234");
        assert_eq!(rev_suffix("@1234").unwrap(), "@1234");
        assert_eq!(rev_suffix("#3").unwrap(), "#3");
        assert_eq!(rev_suffix("release-1.0").unwrap(), "@release-1.0");
        assert_eq!(rev_suffix("").unwrap(), "#head");
        for bad in ["-x", "a b", "@", "#*", "@x...", "@a@b", "%"] {
            assert!(rev_suffix(bad).is_err(), "{bad}");
        }
        assert_eq!(escape("a@b#c%d*e"), "a%40b%23c%25d%2Ae");
        assert_eq!(unescape("a%40b%23c%25d%2Ae"), "a@b#c%d*e");
    }

    #[test]
    fn tagged_output_is_read_as_records() {
        let out = b"... depotFile //d/a\n... rev 3\n... action edit\n\n... depotFile //d/b\n... rev 1\n... action delete\n";
        let r = records(out);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0]["rev"], "3");
        assert_eq!(r[1]["action"], "delete");
        assert!(safe_name("a/b.txt"));
        for bad in ["", "../x", "a//b", "a/./b", "c:x", "a\\b"] {
            assert!(!safe_name(bad), "{bad}");
        }
    }
}
