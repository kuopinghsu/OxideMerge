//! Files and folders as they were in a Git revision, read with the `git` command.

use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// `core.hooksPath` value so repository hooks (including `post-index-change` on `read-tree`)
/// never run. On Unix, `/dev/null` is never a directory. On Windows, this executable's path
/// (a file) can never be a hooks directory; `\\.\NUL` if that path is unknown.
fn hooks_path_override() -> String {
    #[cfg(unix)]
    {
        "core.hooksPath=/dev/null".into()
    }
    #[cfg(windows)]
    {
        match std::env::current_exe() {
            Ok(exe) => format!("core.hooksPath={}", exe.display()),
            Err(_) => "core.hooksPath=\\\\.\\NUL".into(),
        }
    }
}

fn command(dir: &Path) -> Command {
    let mut cmd = tool("git", dir);
    // Block network transports for every invocation: `GIT_NO_LAZY_FETCH` alone is ignored on
    // git before 2.44, and `protocol.<scheme>.allow` in the repository can override
    // `protocol.allow=never`. An empty allow-list wins over config.
    cmd.env("GIT_NO_LAZY_FETCH", "1");
    cmd.env("GIT_ALLOW_PROTOCOL", "");
    // Programs an untrusted `.git/config` can name (fsmonitor on `ls-files`, askPass when
    // Git LFS or `git credential` prompts, sshCommand, credential helpers, gpg on `git log`).
    for key in [
        "core.fsmonitor",
        "core.askPass",
        "core.sshCommand",
        "credential.helper",
        "gpg.program",
        "gpg.ssh.program",
        "gpg.x509.program",
    ] {
        cmd.arg("-c").arg(format!("{key}="));
    }
    // `log.showSignature=true` would still run those programs for each signed commit.
    cmd.arg("-c").arg("log.showSignature=false");
    // `read-tree` / index writes run `post-index-change` from `core.hooksPath` or
    // `$GIT_DIR/hooks`.
    cmd.arg("-c").arg(hooks_path_override());
    cmd
}

/// A command for `program` run in `dir`, with no console window on Windows.
pub(super) fn tool(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Runs `cmd`, writing `input` to it, and returns what it printed.
pub(super) fn run(mut cmd: Command, input: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("{program} could not be started"))?;
    // written on another thread so a full output pipe cannot block the input
    let writer = child.stdin.take().zip(input).map(|(mut stdin, data)| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        })
    });
    let out = child.wait_with_output()?;
    if let Some(w) = writer {
        let _ = w.join();
    }
    finish(&program, out.status, out.stdout, &out.stderr)
}

/// Runs `cmd` like `run` with no input, stopping it (and failing) as soon as `cancel` is set, so
/// a command waiting on a server that does not answer can be given up.
pub(super) fn run_cancellable(cmd: Command, cancel: &AtomicBool) -> Result<Vec<u8>> {
    run_until(cmd, None, cancel)
}

/// Runs `cmd` like `run`, writing `input` to it, and stopping it as soon as `cancel` is set.
fn run_until(mut cmd: Command, input: Option<Vec<u8>>, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("{program} could not be started"))?;
    if let (Some(mut stdin), Some(data)) = (child.stdin.take(), input) {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = wait(&mut child, &program, cancel)?;
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    finish(&program, status, stdout, &stderr)
}

/// Runs `cmd` with what it prints going straight into a new file `dest`, so a large file of a
/// revision is never held in memory. Stops it as soon as `cancel` is set, and as soon as it
/// has printed more than `max_bytes`, which the size it is asked about may not foretell: a
/// filter such as Git LFS's writes far more than the pointer stored in the revision. A file
/// cut short (the limit passed, a failed write, `cancel`) is removed, not left part way.
pub(super) fn run_to_file(
    mut cmd: Command,
    dest: &Path,
    max_bytes: u64,
    cancel: &AtomicBool,
) -> Result<()> {
    use std::time::{Duration, Instant};
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut file = std::fs::File::create_new(dest).with_context(|| dest.display().to_string())?;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("{program} could not be started"))?;
    // Set when the copy ends before the output does: the limit passed, or a write failed.
    let cut_short = std::sync::Arc::new(AtomicBool::new(false));
    // Whether the limit was passed. Once the copy ends the pipe is closed, which also ends a
    // command left writing to it.
    let copier = {
        let cut_short = std::sync::Arc::clone(&cut_short);
        let out = child.stdout.take();
        std::thread::spawn(move || -> std::io::Result<bool> {
            let Some(out) = out else {
                return Ok(false);
            };
            // Not `io::copy`: on Linux that splices the pipe into the file and holds the
            // inode lock while it waits for more. `remove_file` on cancel would then block
            // until every process that inherited the pipe exited. A read into a buffer does
            // not hold the lock, so the partial file can be removed while one still writes.
            // One byte past the limit tells that it was passed.
            let mut limited = out.take(max_bytes.saturating_add(1));
            let mut buf = [0u8; 64 * 1024];
            let mut total = 0u64;
            let copied = loop {
                match limited.read(&mut buf) {
                    Ok(0) => break Ok(total),
                    Ok(n) => {
                        if let Err(e) = file.write_all(&buf[..n]) {
                            break Err(e);
                        }
                        total += n as u64;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => break Err(e),
                }
            };
            let over = copied.as_ref().is_ok_and(|&n| n > max_bytes);
            if over || copied.is_err() {
                cut_short.store(true, Ordering::Relaxed);
            }
            copied.map(|_| over)
        })
    };
    let stderr = drain(child.stderr.take());
    let stop = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    // Waits for the command to end and for its output to be read, which a process it started
    // may keep open after it ended: `cancel` is heeded all the while.
    let mut exited = None;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            stop(&mut child);
            // The pipe closes with the command, and what was left in it is written: given a
            // moment to finish, so that the file is not written to after it is removed. A
            // process the command started may hold the pipe for longer: not waited for.
            let until = Instant::now() + Duration::from_secs(1);
            while !copier.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = std::fs::remove_file(dest);
            bail!("{program} was stopped");
        }
        if cut_short.load(Ordering::Relaxed) {
            stop(&mut child);
            break None;
        }
        if exited.is_none() {
            exited = child.try_wait()?;
        }
        if let Some(status) = exited {
            if copier.is_finished() && stderr.is_finished() {
                break Some(status);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let copied = copier
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("copy failed")));
    match copied {
        Ok(false) => {}
        Ok(true) => {
            let _ = std::fs::remove_file(dest);
            bail!(
                "stopped after {} GB; export a smaller revision or folder",
                max_bytes >> 30
            );
        }
        // The write failing first: the command then fails only for its output being cut off
        // (often with nothing to say), so the write's error is the one that tells why.
        Err(e) => {
            let _ = std::fs::remove_file(dest);
            return Err(anyhow::Error::from(e).context(dest.display().to_string()));
        }
    }
    let Some(status) = status else {
        // Only a copy cut short leaves no status, and that returned above.
        bail!("{program} failed");
    };
    let stderr = stderr.join().unwrap_or_default();
    finish(&program, status, Vec::new(), &stderr).map(drop)
}

/// Reads `pipe` to its end on another thread, so a full pipe cannot stop the command. On cancel
/// the thread is left to end with the pipe, which a process the command started may still hold.
fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    })
}

/// Waits for `child` to end, killing it (and failing) as soon as `cancel` is set.
fn wait(
    child: &mut std::process::Child,
    program: &str,
    cancel: &AtomicBool,
) -> Result<std::process::ExitStatus> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{program} was stopped");
        }
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// What `program` printed when it succeeded, or the first line of its error output.
fn finish(
    program: &str,
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    stderr: &[u8],
) -> Result<Vec<u8>> {
    if !status.success() {
        let err = match program {
            // their messages are in the ANSI code page on Windows; Git's are UTF-8
            "svn" | "hg" => super::vcs::tool_text(stderr),
            _ => String::from_utf8_lossy(stderr).into_owned(),
        };
        let first = err.lines().find(|l| !l.trim().is_empty());
        bail!(
            "{}",
            first.map_or(format!("{program} failed"), |l| l.trim().to_string())
        );
    }
    Ok(stdout)
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = command(dir);
    cmd.args(args);
    run(cmd, None)
}

/// The repository holding `path` and the path relative to its top folder, with `/`
/// separators (empty for the top folder itself).
pub fn locate(path: &Path) -> Result<(PathBuf, String)> {
    locate_with(path, |dir| git(dir, &["rev-parse", "--show-toplevel"]))
}

/// The top folder that `top` prints when run in the folder of `path`, and the path relative
/// to it with `/` separators (empty for the top folder itself).
pub(super) fn locate_with(
    path: &Path,
    top: impl FnOnce(&Path) -> Result<Vec<u8>>,
) -> Result<(PathBuf, String)> {
    let abs = dunce_canonical(path)?;
    let dir = if abs.is_dir() {
        abs.clone()
    } else {
        abs.parent().context("no parent folder")?.to_path_buf()
    };
    let top = top(&dir)?;
    // Only the trailing newline Git prints, not a real space in the folder's name.
    let root = dunce_canonical(Path::new(
        String::from_utf8_lossy(&top).trim_end_matches(['\n', '\r']),
    ))?;
    let rel = abs
        .strip_prefix(&root)
        .with_context(|| format!("{} is not in {}", abs.display(), root.display()))?;
    // A name changed to fit UTF-8 would name another file, or none, in the revision.
    let rel = rel
        .components()
        .map(|c| {
            c.as_os_str()
                .to_str()
                .with_context(|| format!("{}: the name is not valid UTF-8", abs.display()))
        })
        .collect::<Result<Vec<_>>>()?
        .join("/");
    Ok((root, rel))
}

/// Canonical path without the `\\?\` prefix Windows adds, which git does not print.
pub(super) fn dunce_canonical(path: &Path) -> Result<PathBuf> {
    let p = std::fs::canonicalize(path).with_context(|| path.display().to_string())?;
    #[cfg(windows)]
    if let Some(s) = p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if !s.starts_with("UNC\\") {
            return Ok(PathBuf::from(s));
        }
    }
    Ok(p)
}

/// A revision is passed to git as an argument, so it must not look like an option.
pub(super) fn check_rev(rev: &str) -> Result<&str> {
    let rev = rev.trim();
    if rev.is_empty() || rev.starts_with('-') {
        bail!("invalid revision: {rev}");
    }
    Ok(rev)
}

/// Writes file `path` as it was in revision `rev` (a commit, branch, tag, `HEAD~2`, ...) to the
/// new file `dest`, with the line endings and filters a checkout would apply, like the working
/// copy it is compared to. Refuses a file larger than [`MAX_EXPORT_BYTES`], as a folder export
/// would.
pub fn save_file(path: &Path, rev: &str, dest: &Path, cancel: &AtomicBool) -> Result<()> {
    let rev = check_rev(rev)?;
    let (root, rel) = locate(path)?;
    save_rel(&root, rev, &rel, dest, cancel)
}

/// [`save_file`] for the file `rel` (with `/` separators) of the repository at `root`, which
/// need not be in the working copy.
fn save_rel(root: &Path, rev: &str, rel: &str, dest: &Path, cancel: &AtomicBool) -> Result<()> {
    let filters = filter_overrides(root, cancel)?;
    save_rel_with(root, rev, rel, dest, &filters, cancel)
}

/// [`save_rel`] with the filter overrides of the repository given.
fn save_rel_with(
    root: &Path,
    rev: &str,
    rel: &str,
    dest: &Path,
    filters: &[String],
    cancel: &AtomicBool,
) -> Result<()> {
    let root = root.to_path_buf();
    let object = format!("{rev}:{rel}");
    let mut size_cmd = command(&root);
    size_cmd.args(["cat-file", "-s", &object]);
    let size = run_cancellable(size_cmd, cancel)?;
    let size = String::from_utf8_lossy(&size)
        .trim()
        .parse::<u64>()
        .unwrap_or(u64::MAX);
    if size > MAX_EXPORT_BYTES {
        bail!(
            "stopped after {} GB; export a smaller revision or folder",
            MAX_EXPORT_BYTES >> 30
        );
    }
    let mut cmd = command(&root);
    cmd.args(filters);
    cmd.args(["cat-file", "--filters", &object]);
    // Git LFS may write more than the pointer `cat-file -s` reported: counted as it is written.
    run_to_file(cmd, dest, MAX_EXPORT_BYTES, cancel)
}

/// Folder `path` as it was in revision `rev`, extracted to a temporary folder. Returns the
/// temporary folder (deleted when dropped) and the extracted copy of `path` inside it.
pub fn export_folder(
    path: &Path,
    rev: &str,
    cancel: &AtomicBool,
) -> Result<(tempfile::TempDir, PathBuf)> {
    let rev = check_rev(rev)?;
    let (root, rel) = locate(path)?;
    let dir = tempfile::Builder::new()
        .prefix("oxidemerge-git-")
        .tempdir()?;
    // The tree goes in a folder of its own, beside the list of submodules it could not fill in.
    let tree = dir.path().join(EXPORT_TREE);
    std::fs::create_dir_all(&tree)?;
    let mut budget = ExportBudget::new(MAX_EXPORT_BYTES, MAX_EXPORT_FILES);
    let mut unexported = Vec::new();
    checkout_into(
        &root,
        rev,
        &rel,
        &tree,
        cancel,
        &mut budget,
        ("", &mut unexported),
    )?;
    // A tracked symlink (including one from a submodule) is checked out as a real symlink; one
    // crafted to point outside the temporary folder could otherwise be opened and shown as if
    // it were part of the revision, the same risk `archive::remove_links_outside` already
    // guards extracting an archive against.
    super::archive::remove_links_outside(dir.path())?;
    // The budget was taken from the objects' sizes before checking out, but a Git LFS file is
    // stored as a small pointer and written out whole, so where the revision uses LFS, what
    // was written is checked too.
    if budget.lfs {
        super::vcs::bound_with_limits(dir.path(), MAX_EXPORT_BYTES, MAX_EXPORT_FILES as u64)?;
    }
    let copy = tree.join(&rel);
    std::fs::create_dir_all(&copy)?;
    // Relative to the folder compared, as a filter reads paths. Folders and submodules end
    // with `/` so [`Skipped`] leaves them out as directories; files do not. Separated by NUL
    // so a name that holds a newline cannot split into other paths.
    let within: Vec<String> = unexported
        .iter()
        .filter_map(|p| match rel.as_str() {
            "" => Some(p.clone()),
            rel => {
                let folder = p.ends_with('/');
                let body = p.strip_suffix('/').unwrap_or(p.as_str());
                body.strip_prefix(&format!("{rel}/"))
                    .map(|rest| {
                        if folder {
                            format!("{rest}/")
                        } else {
                            rest.to_string()
                        }
                    })
                    .or_else(|| {
                        // The exported folder itself was left out.
                        (body == rel).then(|| if folder { "/".into() } else { String::new() })
                    })
            }
        })
        .filter(|p| !p.is_empty() && p != "/")
        .collect();
    if !within.is_empty() {
        std::fs::write(dir.path().join(UNEXPORTED_LIST), within.join("\0"))?;
    }
    Ok((dir, copy))
}

/// The folder of an export that holds the revision's tree, and the file beside it that lists
/// paths the export could not materialize (submodules, case collisions, …), separated by NUL,
/// relative to the folder exported. A folder or submodule ends with `/`. Neither file is
/// inside the folder compared.
const EXPORT_TREE: &str = "oxidemerge-tree";
const UNEXPORTED_LIST: &str = "oxidemerge-unexported-submodules.txt";

/// Paths that [`export_folder`] could not materialize for the copy `copy` it returned,
/// relative to `copy` with `/` separators: a folder or submodule ends with `/`. Each is left
/// out of a compare on both sides. None for any other folder.
pub fn unexported(copy: &Path) -> Vec<String> {
    // The outermost match: a revision may itself contain an `oxidemerge-tree` folder, and that
    // must not supply the list of paths left out of the compare.
    let export = copy
        .ancestors()
        .filter(|a| {
            a.file_name().is_some_and(|n| n == EXPORT_TREE)
                && a.parent()
                    .and_then(Path::file_name)
                    .is_some_and(|n| n.to_string_lossy().starts_with("oxidemerge-git-"))
        })
        .last();
    export
        .and_then(Path::parent)
        .and_then(|dir| std::fs::read(dir.join(UNEXPORTED_LIST)).ok())
        .map(|list| {
            list.split(|&b| b == 0)
                .filter(|e| !e.is_empty())
                .map(|e| String::from_utf8_lossy(e).into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The most a whole revision export may contain in total, across its folder and every
/// submodule within it, checked before anything is written: the same bound `archive.rs` puts
/// on unpacking an archive, since both materialize untrusted bulk content - a compact tree or
/// entry table that could reference far more data than a user meant to export - to a temporary
/// folder.
const MAX_EXPORT_BYTES: u64 = 8 << 30;
/// The most files a whole revision export may contain in total. See [`MAX_EXPORT_BYTES`].
const MAX_EXPORT_FILES: usize = 500_000;

/// What is left of [`MAX_EXPORT_BYTES`]/[`MAX_EXPORT_FILES`] while [`checkout_into`] recurses
/// into submodules: shared across every level so the limit bounds the whole export, not each
/// submodule again on its own. The limits are fields, not just constants, so a test can hit
/// them without actually checking out gigabytes or hundreds of thousands of files.
struct ExportBudget {
    bytes: u64,
    files: usize,
    max_bytes: u64,
    max_files: usize,
    /// Whether a `.gitattributes` of the export names the Git LFS filter, whose files are
    /// written larger than the sizes counted.
    lfs: bool,
}

impl ExportBudget {
    fn new(max_bytes: u64, max_files: usize) -> Self {
        Self {
            bytes: 0,
            files: 0,
            max_bytes,
            max_files,
            lfs: false,
        }
    }

    /// Whether a limit was gone over: an export that did is stopped whole, wherever it was.
    fn exceeded(&self) -> bool {
        self.files > self.max_files || self.bytes > self.max_bytes
    }

    fn take_files(&mut self, n: usize) -> Result<()> {
        self.files = self.files.saturating_add(n);
        if self.files > self.max_files {
            bail!(
                "stopped after {} files; export a smaller revision or folder",
                self.max_files
            );
        }
        Ok(())
    }

    fn take_bytes(&mut self, n: u64) -> Result<()> {
        self.bytes = self.bytes.saturating_add(n);
        if self.bytes > self.max_bytes {
            bail!(
                "stopped after {} GB; export a smaller revision or folder",
                self.max_bytes >> 30
            );
        }
        Ok(())
    }
}

/// Whether a folder on the way to `rel` under `base`, or `rel` itself, is a symbolic link: a
/// submodule path must not be created or deleted through one, or it would act outside the
/// export's temporary folder.
fn through_link(base: &Path, rel: &str) -> bool {
    let mut at = base.to_path_buf();
    rel.split('/').any(|part| {
        if part.is_empty() || part == "." {
            return false;
        }
        if part == ".." {
            return true;
        }
        at.push(part);
        std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink())
    })
}

/// Records `path` (after `prefix`) as left out of the compare: a folder or submodule ends
/// with `/` so the filter treats it as a directory.
fn leave_out(unexported: &mut Vec<String>, prefix: &str, path: &str, folder: bool) {
    let mut entry = format!("{prefix}{path}");
    if folder && !entry.ends_with('/') {
        entry.push('/');
    }
    unexported.push(entry);
}

/// Whether a path component is safe to write into the export folder.
fn export_name_ok(part: &str) -> bool {
    super::remote::local_name_ok(part) && !part.chars().any(|c| c.is_control())
}

/// Whether every component of a git path (slash-separated bytes, not necessarily UTF-8) can be
/// written into the export folder. A path that is not Unicode is still checked component by
/// component: otherwise one bad byte keeps a reserved Windows name such as `CON` from being seen.
fn export_path_bytes_ok(path: &[u8]) -> bool {
    !path.is_empty() && path.split(|b| *b == b'/').all(export_component_ok)
}

fn export_component_ok(part: &[u8]) -> bool {
    if part.is_empty() || part == b"." || part == b".." || part.contains(&0) {
        return false;
    }
    if part.iter().any(|b| *b < 0x20) {
        return false;
    }
    match std::str::from_utf8(part) {
        Ok(text) => export_name_ok(text),
        // Windows paths are UTF-16. Raw bytes are how a reserved name is smuggled past a
        // filter that only looks at Unicode paths, and checkout would still write them.
        Err(_) => !cfg!(windows) && part.len() <= 255,
    }
}

/// Writes folder `rel` (empty for all) of revision `rev` of the repository at `root` into
/// `dest` as a checkout would, with its line endings and filters such as Git LFS, through a
/// separate index so the repository's own index and working copy are left alone. Submodules
/// are filled in from their checked-out repositories when the recorded commit is there, drawing
/// on the same `budget` as the folder itself; one that cannot be is left empty and added to
/// `unexported`, its path after `prefix` (where this repository is in the export).
fn checkout_into(
    root: &Path,
    rev: &str,
    rel: &str,
    dest: &Path,
    cancel: &AtomicBool,
    budget: &mut ExportBudget,
    (prefix, unexported): (&str, &mut Vec<String>),
) -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let index = scratch.path().join("index");
    // A repository's own smudge or clean command is not run: an untrusted `.git/config` can
    // name any program. Git LFS is pinned to `git-lfs` when that binary is on PATH; otherwise
    // the filter is cleared. The overrides have to precede the subcommand, as `-c` does.
    let filters = filter_overrides(root, cancel)?;
    let with_index = |args: &[&str]| {
        let mut cmd = command(root);
        // `protectNTFS` would refuse a whole-tree `read-tree` for one bad name elsewhere in
        // the revision; the scratch index never reaches the real work tree, and names this
        // volume cannot store are dropped below before `checkout-index`.
        cmd.env("GIT_INDEX_FILE", &index)
            .arg("-c")
            .arg("core.protectNTFS=false")
            .args(&filters)
            .arg("--literal-pathspecs")
            .args(args);
        cmd
    };
    run_until(with_index(&["read-tree", rev]), None, cancel)?;
    let mut ls = vec!["ls-files", "--stage", "-z"];
    if !rel.is_empty() {
        ls.extend(["--", rel]);
    }
    let listing = run_until(with_index(&ls), None, cancel)?;
    struct Entry {
        /// As Git listed it, so `checkout-index` finds the same name even when it is not UTF-8.
        path_bytes: Vec<u8>,
        /// UTF-8 form when the name is valid; fold keys and the left-out list use this.
        path: Option<String>,
        hash: Vec<u8>,
        submodule: bool,
    }
    let mut entries = Vec::new();
    // entries are "mode hash stage<TAB>path"
    for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let (meta, path) = (&entry[..tab], &entry[tab + 1..]);
        let hash = meta.split(|&b| b == b' ').nth(1).unwrap_or_default();
        // A submodule entry counts towards the budget too, even though its own content is
        // only bounded once it is recursed into below: otherwise a tree of countless submodule
        // entries, each needing only an empty folder here, would not be bounded at all.
        entries.push(Entry {
            path_bytes: path.to_vec(),
            path: std::str::from_utf8(path).ok().map(str::to_owned),
            hash: hash.to_vec(),
            submodule: meta.starts_with(b"160000 "),
        });
    }
    budget.take_files(entries.len())?;

    let mut skip = vec![false; entries.len()];
    for (i, e) in entries.iter().enumerate() {
        // Names this volume cannot store, or that would split the left-out list: skipped.
        // Checked on the bytes git listed, so a non-UTF-8 path is not exempt.
        if export_path_bytes_ok(&e.path_bytes) {
            continue;
        }
        skip[i] = true;
        let shown = e
            .path
            .clone()
            .unwrap_or_else(|| String::from_utf8_lossy(&e.path_bytes).into_owned());
        leave_out(unexported, prefix, &shown, e.submodule);
    }
    // Where the volume folds names, two paths that become one entry (including a file next to
    // a folder of the same folded name) would overwrite each other with no warning from
    // `checkout-index`; every involved entry is left out of the compare instead.
    let fold = super::folder::NameFold {
        case: super::fsutil::ignores_case(dest),
        unicode: super::fsutil::ignores_normalization(dest),
    };
    if fold.folds() {
        // fold key -> distinct spellings and the entries that claim them
        let mut claims: HashMap<String, HashMap<String, HashSet<usize>>> = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            if skip[i] {
                continue;
            }
            let Some(path) = e.path.as_deref() else {
                continue;
            };
            let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
            for len in 1..=parts.len() {
                let spelling = parts[..len].join("/");
                let key = fold.key(&spelling);
                claims
                    .entry(key)
                    .or_default()
                    .entry(spelling)
                    .or_default()
                    .insert(i);
            }
        }
        let mut collided = HashSet::new();
        for spellings in claims.values() {
            if spellings.len() > 1 {
                for entries_here in spellings.values() {
                    collided.extend(entries_here.iter().copied());
                }
            }
        }
        for i in collided {
            skip[i] = true;
            if let Some(path) = entries[i].path.as_deref() {
                leave_out(unexported, prefix, path, entries[i].submodule);
            }
        }
    }

    let mut files = Vec::new();
    let mut hashes = Vec::new();
    let mut submodules = Vec::new();
    for (i, e) in entries.into_iter().enumerate() {
        if skip[i] {
            continue;
        }
        if e.submodule {
            let path = e
                .path
                .unwrap_or_else(|| String::from_utf8_lossy(&e.path_bytes).into_owned());
            submodules.push((path, String::from_utf8_lossy(&e.hash).into_owned()));
        } else {
            hashes.extend_from_slice(&e.hash);
            hashes.push(b'\n');
            files.extend_from_slice(&e.path_bytes);
            files.push(0);
        }
    }
    if !hashes.is_empty() {
        // sizes come back one per line, in the order the hashes were sent, before anything
        // is written to `dest`: a mistaken or huge revision is refused rather than filling
        // the disk.
        let sizes = run_until(
            with_index(&["cat-file", "--batch-check=%(objectsize)"]),
            Some(hashes),
            cancel,
        )?;
        let total = String::from_utf8_lossy(&sizes)
            .lines()
            .filter_map(|l| l.trim().parse::<u64>().ok())
            .try_fold(0u64, u64::checked_add)
            .unwrap_or(u64::MAX);
        budget.take_bytes(total)?;
    }
    if !files.is_empty() {
        let to = format!("--prefix={}/", dest.display());
        let checkout = |skip_lfs: bool| {
            let mut cmd = with_index(&["checkout-index", "--stdin", "-z", "-f", &to]);
            if skip_lfs {
                // LFS files of old revisions may not have been downloaded: show their pointers
                cmd.env("GIT_LFS_SKIP_SMUDGE", "1");
            }
            run_until(cmd, Some(files.clone()), cancel)
        };
        checkout(false).or_else(|e| {
            if cancel.load(Ordering::Relaxed) {
                Err(e)
            } else {
                checkout(true)
            }
        })?;
        // A file of the Git LFS filter is written whole, larger than the pointer counted
        // above: the export is measured again once written (see `export_folder`). Git says
        // which files the filter is for, from every place it reads rules the checkout above
        // used: the revision's own `.gitattributes`, in any folder above the one exported too
        // (`--cached` reads them from the index of the revision), `.git/info/attributes` and
        // the user's own attributes file. When it cannot say, the export is measured anyway.
        // Without the filter set up, the pointers are written as they are and nothing grew,
        // so Git is not asked.
        if lfs_set_up(root, cancel) {
            budget.lfs |= lfs_filtered(&with_index, files, cancel).unwrap_or(true);
        }
    }
    // Do not call `remove_links_outside` here: submodules are not filled in yet, so a link
    // into one (or back to the superproject from a nested call) would look like an escape.
    // `through_link` refuses any submodule path that passes through a symlink.
    for (path, hash) in submodules {
        if through_link(dest, &path) || through_link(root, &path) {
            leave_out(unexported, prefix, &path, true);
            continue;
        }
        let target = dest.join(&path);
        std::fs::create_dir_all(&target)?;
        let work = root.join(&path);
        // A submodule not checked out is empty on both sides. One that is, but cannot be
        // filled in, such as at a commit never fetched, would look empty in the revision only,
        // as if all its files were new: it is listed, to be left out on both sides. Going
        // over the limits or being stopped ends the whole export.
        if work.join(".git").exists() {
            let inner = format!("{prefix}{path}/");
            let filled = checkout_into(
                &work,
                &hash,
                "",
                &target,
                cancel,
                budget,
                (&inner, &mut *unexported),
            );
            if let Err(e) = filled {
                if budget.exceeded() || cancel.load(Ordering::Relaxed) {
                    return Err(e.context(format!("submodule {path}")));
                }
                let _ = std::fs::remove_dir_all(&target);
                std::fs::create_dir_all(&target)?;
                leave_out(unexported, prefix, &path, true);
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        bail!("git was stopped");
    }
    Ok(())
}

/// Whether `name` is safe to put in a `-c filter.<name>.*` override. Dots are allowed: Git
/// filter subsections can be `a.b`, listed as `filter.a.b.smudge`.
fn filter_name_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

/// Driver names from `git config --null --get-regexp ^filter\.`. A name that is not safe to
/// put in `-c` is an error: it would otherwise still run.
fn filter_drivers(out: &[u8]) -> Result<Vec<String>, ()> {
    let mut names = Vec::new();
    for rec in out.split(|b| *b == 0) {
        if rec.is_empty() {
            continue;
        }
        let key = rec.split(|b| *b == b'\n').next().unwrap_or(rec);
        let Ok(key) = std::str::from_utf8(key) else {
            return Err(());
        };
        let Some(rest) = key.strip_prefix("filter.") else {
            continue;
        };
        // `filter.a.b.smudge` → name `a.b`. The attribute is the last segment.
        let Some((name, _)) = rest.rsplit_once('.') else {
            continue;
        };
        if !filter_name_ok(name) {
            return Err(());
        }
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    Ok(names)
}

/// Whether `git-lfs` can be started. Export pins the LFS filter to it when it can; otherwise
/// the filter is cleared so checkout writes pointers and never runs a repository-named program.
fn git_lfs_on_path() -> bool {
    Command::new("git-lfs")
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// `-c` arguments that pin `lfs` to `git-lfs` when that binary is available, and clear every
/// other listed filter driver (and LFS itself when `git-lfs` is missing).
fn filter_override_args(names: &[String]) -> Vec<String> {
    filter_override_args_with(names, git_lfs_on_path())
}

fn filter_override_args_with(names: &[String], pin_lfs: bool) -> Vec<String> {
    let mut args = Vec::new();
    for name in names {
        if name == "lfs" && pin_lfs {
            for (key, value) in [
                ("smudge", "git-lfs smudge -- %f"),
                ("clean", "git-lfs clean -- %f"),
                ("process", "git-lfs filter-process"),
                ("required", "false"),
            ] {
                args.push("-c".into());
                args.push(format!("filter.lfs.{key}={value}"));
            }
        } else {
            for key in ["smudge", "clean", "process"] {
                args.push("-c".into());
                args.push(format!("filter.{name}.{key}="));
            }
            args.push("-c".into());
            args.push(format!("filter.{name}.required=false"));
        }
    }
    args
}

/// Runs `git config --null --get-regexp` for `pattern`. Empty when nothing matches (exit 1).
///
/// Only this repository's config is read, including a worktree config. The `git-lfs` filter
/// that ships in the system Git config stays available to the checkout; an export overrides
/// drivers the repository itself configured.
fn config_regexp(root: &Path, pattern: &str, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let mut cmd = command(root);
    // `/dev/null` is an empty config file for Git on Windows too, and it stands in for
    // both `~/.gitconfig` and the XDG config.
    cmd.env("GIT_CONFIG_NOSYSTEM", "1");
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null");
    cmd.args(["config", "--null", "--get-regexp", pattern]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().with_context(|| "git could not be started")?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = wait(&mut child, "git", cancel)?;
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    if status.success() {
        Ok(stdout)
    } else if status.code() == Some(1) && stdout.is_empty() {
        // No matching keys. Exit 1 is the same in every language; the message is not.
        Ok(Vec::new())
    } else {
        match finish("git", status, stdout, &stderr) {
            Err(e) => Err(e),
            Ok(_) => unreachable!("git status was not success"),
        }
    }
}

/// Keys from a null-separated `git config --get-regexp` listing, each `key` or `key\\nvalue`.
fn config_keys(out: &[u8]) -> Result<Vec<String>, ()> {
    let mut keys = Vec::new();
    for rec in out.split(|b| *b == 0) {
        if rec.is_empty() {
            continue;
        }
        let key = rec.split(|b| *b == b'\n').next().unwrap_or(rec);
        let Ok(key) = std::str::from_utf8(key) else {
            return Err(());
        };
        if !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        {
            return Err(());
        }
        keys.push(key.to_string());
    }
    Ok(keys)
}

/// Filter drivers and LFS transfer settings that can run a program, as `-c` overrides for
/// export. Baseline disarming (`core.fsmonitor`, `core.askPass`, protocols, …) is applied by
/// [`command`] to every git invocation.
fn filter_overrides(root: &Path, cancel: &AtomicBool) -> Result<Vec<String>> {
    let out = config_regexp(root, r"^filter\.", cancel)?;
    let names = filter_drivers(&out).map_err(|()| {
        anyhow::anyhow!("a Git filter in this repository has a name that cannot be overridden")
    })?;
    let mut args = filter_override_args(&names);
    // Local LFS objects still smudge; nothing is downloaded from `lfs.url` / `.lfsconfig`.
    args.push("-c".into());
    args.push("lfs.standalonetransferagent=".into());
    args.push("-c".into());
    args.push("lfs.url=".into());
    args.push("-c".into());
    args.push("lfs.fetchexclude=*".into());
    // `lfs.url=` and `lfs.fetchexclude=*` already stop downloads; do not list
    // `remote.*.lfsurl` (a remote name may contain `/`, which we cannot put in `-c`).
    for pattern in [
        r"^lfs\.customtransfer\..+\.path$",
        r"^lfs\.extension\..+\.(smudge|clean)$",
    ] {
        let listed = config_regexp(root, pattern, cancel)?;
        let keys = config_keys(&listed).map_err(|()| {
            anyhow::anyhow!("a Git LFS setting in this repository cannot be overridden")
        })?;
        for key in keys {
            args.push("-c".into());
            args.push(format!("{key}="));
        }
    }
    Ok(args)
}

/// Whether the repository at `root` has the Git LFS filter set up, so that a checkout writes
/// LFS files whole: Git runs it as a long-running `process`, as a `smudge` command, or as
/// either one alone, so both are looked at.
fn lfs_set_up(root: &Path, cancel: &AtomicBool) -> bool {
    ["filter.lfs.process", "filter.lfs.smudge"]
        .iter()
        .any(|key| {
            let mut get = command(root);
            get.args(["config", "--get", key]);
            run_until(get, None, cancel).is_ok_and(|out| !out.trim_ascii().is_empty())
        })
}

/// Whether any of `files` (paths ending in a zero byte, as `checkout-index` takes them) has the
/// Git LFS filter, as `git check-attr` reads the attributes of the index `with_index` uses.
fn lfs_filtered(
    with_index: &dyn Fn(&[&str]) -> Command,
    files: Vec<u8>,
    cancel: &AtomicBool,
) -> Result<bool> {
    let cmd = with_index(&["check-attr", "--cached", "-z", "--stdin", "filter"]);
    let out = run_until(cmd, Some(files), cancel)?;
    // Each answer is "path NUL attribute NUL value NUL".
    Ok(out
        .split(|&b| b == 0)
        .collect::<Vec<_>>()
        .chunks(3)
        .any(|answer| answer.get(2) == Some(&&b"lfs"[..])))
}

/// What Git ignores in folder `path`: the untracked files and folders its ignore rules match,
/// relative to `path` with `/` separators, a folder ending with `/`; and the repository's own
/// `.git`, when `path` is the top of the repository: a folder, or in a linked worktree or a
/// submodule a file naming where the repository is, so both are listed.
pub fn ignored(path: &Path, cancel: &AtomicBool) -> Result<Vec<String>> {
    let (_, rel) = locate(path)?;
    let mut cmd = command(path);
    cmd.args([
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
    ]);
    let out = run_cancellable(cmd, cancel)?;
    let mut list: Vec<String> = out
        .split(|&b| b == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| String::from_utf8_lossy(entry).into_owned())
        .collect();
    if rel.is_empty() {
        list.extend([".git/".into(), ".git".into()]);
    }
    // `ls-files` does not look inside submodules: each checked-out one has its own `.git` and
    // its own ignored files, which no revision export holds either. When they cannot be listed,
    // what is listed so far still stands.
    let mut cmd = command(path);
    cmd.args(["ls-files", "--stage", "-z"]);
    let staged = run_cancellable(cmd, cancel).unwrap_or_default();
    for entry in staged.split(|&b| b == 0) {
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        if !entry.starts_with(b"160000 ") {
            continue;
        }
        let sub = String::from_utf8_lossy(&entry[tab + 1..]).into_owned();
        let dir = path.join(&sub);
        if dir.join(".git").exists() {
            if let Ok(inner) = ignored(&dir, cancel) {
                list.extend(inner.into_iter().map(|p| format!("{sub}/{p}")));
            }
        }
    }
    Ok(list)
}

/// Recent commits touching `path`, newest first: (short hash, subject). Setting `cancel` stops
/// a log still running (one walking a long history), and the list comes back empty.
pub fn recent_commits(path: &Path, n: usize, cancel: &AtomicBool) -> Vec<(String, String)> {
    let Ok((root, rel)) = locate(path) else {
        return Vec::new();
    };
    let count = format!("-n{n}");
    let mut args = vec!["log", count.as_str(), "--format=%h%x09%s"];
    if !rel.is_empty() {
        args.extend(["--", rel.as_str()]);
    }
    let mut cmd = command(&root);
    // Without this, a name like `[ab].txt` is a pathspec pattern and matches other files.
    cmd.arg("--literal-pathspecs").args(&args);
    run_cancellable(cmd, cancel)
        .map(|out| {
            String::from_utf8_lossy(&out)
                .lines()
                .filter_map(|l| l.split_once('\t'))
                .map(|(h, s)| (h.to_string(), s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// A commit as shown beside a revision compare.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct CommitInfo {
    /// The full commit id.
    pub id: String,
    pub author: String,
    /// Author date, strict ISO 8601.
    pub date: String,
    pub subject: String,
    /// The full ids of its parents, the first parent first; none for a root commit.
    pub parents: Vec<String>,
}

impl CommitInfo {
    pub fn short(&self) -> &str {
        &self.id[..self.id.len().min(10)]
    }
}

/// The commit `id` (as [`resolve_commit`] gives it) of the repository holding `path`.
pub fn commit_info(path: &Path, id: &str) -> Result<CommitInfo> {
    let id = check_rev(id)?;
    let (root, _) = locate(path)?;
    let out = git(
        &root,
        &[
            "show",
            "-s",
            "--no-show-signature",
            "--format=%H%x00%an%x00%aI%x00%P%x00%s",
            "--end-of-options",
            id,
        ],
    )?;
    let text = String::from_utf8_lossy(&out);
    let mut parts = text.trim_end_matches(['\n', '\r']).splitn(5, '\0');
    let mut next = || parts.next().unwrap_or_default().to_string();
    let (id, author, date, parents, subject) = (next(), next(), next(), next(), next());
    Ok(CommitInfo {
        id,
        author,
        date,
        subject,
        parents: parents.split_whitespace().map(str::to_string).collect(),
    })
}

/// The best common ancestor of commits `a` and `b`; none when they share no history.
pub fn merge_base(path: &Path, a: &str, b: &str) -> Result<Option<String>> {
    let (a, b) = (check_rev(a)?, check_rev(b)?);
    let (root, _) = locate(path)?;
    let mut cmd = command(&root);
    cmd.args(["merge-base", "--end-of-options", a, b]);
    match run(cmd, None) {
        Ok(out) => Ok(Some(String::from_utf8(out)?.trim().to_string())),
        // `git merge-base` prints nothing and fails with status 1 when there is none.
        Err(e) if e.to_string().trim().is_empty() => Ok(None),
        Err(e) => Err(e),
    }
}

/// A path that differs between two commits, under the folder compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedPath {
    /// Relative to the folder compared, with `/` separators.
    pub rel: String,
    pub in_left: bool,
    pub in_right: bool,
}

/// What [`export_changed`] wrote.
#[derive(Debug, Default)]
pub struct ChangedExport {
    pub changed: Vec<ChangedPath>,
    /// Files under the folder in the right-hand commit that did not change, so are not in
    /// either copy.
    pub unchanged_omitted: usize,
    /// Changed paths that could not be written: submodules, names not valid here.
    pub skipped: Vec<String>,
}

/// The files that differ between commits `left` (none: an empty tree, for a root commit) and
/// `right` under folder `path`, written as a checkout would into the new folders `dests`.
/// Only the changed files are written; the rest is counted, not copied.
pub fn export_changed(
    path: &Path,
    left: Option<&str>,
    right: &str,
    dests: [&Path; 2],
    cancel: &AtomicBool,
) -> Result<ChangedExport> {
    let right = check_rev(right)?;
    let left = left.map(check_rev).transpose()?;
    let (root, rel) = locate(path)?;
    let filters = filter_overrides(&root, cancel)?;
    let spec = |rest: &mut Vec<String>| {
        if !rel.is_empty() {
            rest.extend(["--".to_string(), rel.clone()]);
        }
    };
    // Raw output gives modes, to leave out submodules; renames are a delete and an add.
    let mut args: Vec<String> = match left {
        Some(left) => [
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--end-of-options",
            left,
            right,
        ]
        .map(String::from)
        .to_vec(),
        None => [
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            "--end-of-options",
            right,
        ]
        .map(String::from)
        .to_vec(),
    };
    spec(&mut args);
    let mut cmd = command(&root);
    cmd.arg("--literal-pathspecs").args(&args);
    let out = run_cancellable(cmd, cancel)?;
    let mut export = ChangedExport::default();
    let prefix = if rel.is_empty() {
        String::new()
    } else {
        format!("{rel}/")
    };
    let mut budget: u64 = 0;
    for (modes, path_bytes) in parse_tree_listing(&out, left.is_some()) {
        let Some(full) = std::str::from_utf8(&path_bytes).ok() else {
            export
                .skipped
                .push(String::from_utf8_lossy(&path_bytes).into_owned());
            continue;
        };
        let Some(inner) = full.strip_prefix(&prefix) else {
            continue;
        };
        let (left_mode, right_mode) = modes;
        let gitlink = |m: &str| m == "160000";
        if gitlink(&left_mode) || gitlink(&right_mode) || !export_path_bytes_ok(inner.as_bytes()) {
            export.skipped.push(inner.to_string());
            continue;
        }
        let present = |m: &str| m != "000000" && !m.is_empty();
        let changed = ChangedPath {
            rel: inner.to_string(),
            in_left: left.is_some() && present(&left_mode),
            in_right: present(&right_mode),
        };
        for (side, rev, there) in [
            (0, left, changed.in_left),
            (1, Some(right), changed.in_right),
        ] {
            let (Some(rev), true) = (rev, there) else {
                continue;
            };
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                bail!("stopped");
            }
            let dest = dests[side].join(inner);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            save_rel_with(&root, rev, full, &dest, &filters, cancel)?;
            budget += std::fs::metadata(&dest).map_or(0, |m| m.len());
            if budget > MAX_EXPORT_BYTES {
                bail!(
                    "stopped after {} GB; export a smaller revision or folder",
                    MAX_EXPORT_BYTES >> 30
                );
            }
        }
        export.changed.push(changed);
    }
    if export.changed.len() > MAX_EXPORT_FILES {
        bail!("too many changed files");
    }
    // Files in the right-hand commit that are not among the changed ones.
    let mut ls = vec![
        "ls-tree".to_string(),
        "-r".into(),
        "-z".into(),
        "--name-only".into(),
        "--full-tree".into(),
        "--end-of-options".into(),
        right.into(),
    ];
    spec(&mut ls);
    let mut cmd = command(&root);
    cmd.arg("--literal-pathspecs").args(&ls);
    let listed = run_cancellable(cmd, cancel)?;
    let total = listed.split(|b| *b == 0).filter(|p| !p.is_empty()).count();
    let changed_right = export.changed.iter().filter(|c| c.in_right).count();
    export.unchanged_omitted = total.saturating_sub(changed_right + export.skipped.len());
    Ok(export)
}

/// Each entry of `git diff-tree -r -z --raw` (`diff`) or `git ls-tree -r -z` output: the
/// modes on the left and right, and the path. An `ls-tree` entry is on the right only.
fn parse_tree_listing(out: &[u8], diff: bool) -> Vec<((String, String), Vec<u8>)> {
    let mut entries = Vec::new();
    let mut fields = out.split(|b| *b == 0);
    while let Some(head) = fields.next() {
        if head.is_empty() {
            continue;
        }
        let head = String::from_utf8_lossy(head);
        if diff {
            // ":100644 100644 <sha> <sha> M" then the path
            let mut parts = head.trim_start_matches(':').split(' ');
            let (Some(l), Some(r)) = (parts.next(), parts.next()) else {
                continue;
            };
            let Some(path) = fields.next() else { break };
            entries.push(((l.to_string(), r.to_string()), path.to_vec()));
        } else {
            // "<mode> <type> <sha>\t<path>"
            let Some((meta, path)) = head.split_once('\t') else {
                continue;
            };
            let mode = meta.split(' ').next().unwrap_or_default();
            entries.push((
                ("000000".to_string(), mode.to_string()),
                path.as_bytes().to_vec(),
            ));
        }
    }
    entries
}

/// Resolve a user revision once; callers retain this immutable commit in baseline reports.
pub fn resolve_commit(path: &Path, revision: &str) -> Result<String> {
    let revision = check_rev(revision)?;
    let (root, _) = locate(path)?;
    let bytes = git(
        &root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ],
    )?;
    let id = String::from_utf8(bytes)?.trim().to_owned();
    if ![40, 64].contains(&id.len()) || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        bail!("Invalid resolved Git commit");
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command printing more than the limit is stopped and its file removed, however small
    /// it said the file would be; one within the limit writes all of it; a failing one tells
    /// its own error.
    #[cfg(unix)]
    #[test]
    fn a_file_written_by_a_command_is_bounded_as_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let never = AtomicBool::new(false);
        let sh = |script: &str| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]);
            cmd
        };

        let big = dir.path().join("big");
        // `yes` never ends by itself: only the limit stops it.
        let e = run_to_file(sh("yes"), &big, 1 << 20, &never).unwrap_err();
        assert!(e.to_string().starts_with("stopped after"), "{e:#}");
        assert!(!big.exists());

        let exact = dir.path().join("exact");
        run_to_file(sh("printf 1234"), &exact, 4, &never).unwrap();
        assert_eq!(std::fs::read(&exact).unwrap(), b"1234");

        let failed = dir.path().join("failed");
        let e = run_to_file(sh("echo nope >&2; exit 3"), &failed, 4, &never).unwrap_err();
        assert_eq!(e.to_string(), "nope");

        let stopped = AtomicBool::new(true);
        let slow = dir.path().join("slow");
        let e = run_to_file(sh("printf part; sleep 5"), &slow, 4, &stopped).unwrap_err();
        assert!(e.to_string().ends_with("was stopped"), "{e:#}");
        assert!(!slow.exists());
    }

    /// A process the command started that keeps its output open after it ended is waited for,
    /// as its output is part of the file, but `cancel` still stops the wait.
    #[cfg(unix)]
    #[test]
    fn a_command_whose_output_outlives_it_can_still_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("sh");
        // The background `sleep` holds the output open; the shell itself ends at once.
        cmd.args(["-c", "printf x; sleep 30 & exit 0"]);
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let later = std::sync::Arc::clone(&cancel);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            later.store(true, Ordering::Relaxed);
        });
        let started = std::time::Instant::now();
        let dest = dir.path().join("held");
        let e = run_to_file(cmd, &dest, 1 << 20, &cancel).unwrap_err();
        assert!(e.to_string().ends_with("was stopped"), "{e:#}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert!(!dest.exists());
    }

    #[test]
    fn a_non_utf8_git_path_cannot_hide_a_reserved_windows_name() {
        assert!(export_path_bytes_ok(b"notes.txt"));
        assert!(!export_path_bytes_ok(b"../outside"));
        assert!(!export_path_bytes_ok(b"a/\0b"));
        assert!(!export_path_bytes_ok(b"dir/../x"));
        if cfg!(windows) {
            assert!(!export_path_bytes_ok(b"CON"));
            assert!(!export_path_bytes_ok(b"CON/\xFF"));
            assert!(!export_path_bytes_ok(b"dir/file."));
            assert!(!export_path_bytes_ok(b"dir/file. "));
            assert!(!export_path_bytes_ok(b"\xFF"));
        } else {
            assert!(export_path_bytes_ok(b"CON"));
            assert!(export_path_bytes_ok(b"dir/\xFF"));
            assert!(!export_path_bytes_ok(b"CON/\xFF/../x"));
        }
    }

    #[test]
    fn a_cancelled_command_is_stopped_at_once() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-Command", "Start-Sleep 30"]);
            c
        } else {
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        };
        cmd.current_dir(std::env::temp_dir());
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            flag.store(true, Ordering::Relaxed);
        });
        let start = std::time::Instant::now();
        let err = run_cancellable(cmd, &cancel).unwrap_err();
        assert!(err.to_string().contains("was stopped"), "{err}");
        assert!(start.elapsed() < std::time::Duration::from_secs(10));

        let mut cmd = Command::new(if cfg!(windows) { "cmd" } else { "echo" });
        if cfg!(windows) {
            cmd.args(["/c", "echo", "done"]);
        } else {
            cmd.arg("done");
        }
        let out = run_cancellable(cmd, &AtomicBool::new(false)).unwrap();
        assert_eq!(String::from_utf8_lossy(&out).trim(), "done");
    }

    #[test]
    fn what_git_ignores_in_a_folder_is_listed_with_its_git_folder() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let cancel = AtomicBool::new(false);
        if git(repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        std::fs::write(repo.join(".gitignore"), "target/\n*.log\n").unwrap();
        std::fs::create_dir_all(repo.join("target/debug")).unwrap();
        std::fs::write(repo.join("target/debug/app"), "built").unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(repo.join("src/run.log"), "noise").unwrap();
        std::fs::write(repo.join("notes.txt"), "untracked, not ignored").unwrap();
        let mut list = ignored(repo, &cancel).unwrap();
        list.sort();
        assert_eq!(list, [".git", ".git/", "src/run.log", "target/"]);
        // From a folder inside, paths are relative to it, and the .git folder is not in it.
        assert_eq!(ignored(&repo.join("src"), &cancel).unwrap(), ["run.log"]);
    }

    #[test]
    fn a_submodule_entry_counts_towards_the_file_budget_too() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |args: &[&str]| git(repo, args).unwrap();
        let cancel = AtomicBool::new(false);
        if git(repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        // A gitlink entry (mode 160000) needs no blob of its own, so it can be added as a tree
        // entry directly, without a real submodule repository: cheaper, and just as good for
        // checking that it is still counted.
        run(&[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000,1111111111111111111111111111111111111111,sub",
        ]);
        run(&["commit", "-q", "-m", "first"]);

        let out = tempfile::tempdir().unwrap();
        let mut budget = ExportBudget::new(u64::MAX, 0);
        let err = checkout_into(
            repo,
            "HEAD",
            "",
            out.path(),
            &cancel,
            &mut budget,
            ("", &mut Vec::new()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("0 files"), "{err}");
    }

    #[test]
    fn an_export_past_the_file_or_byte_budget_is_refused_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |args: &[&str]| git(repo, args).unwrap();
        let cancel = AtomicBool::new(false);
        if git(repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("a.txt"), "0123456789").unwrap();
        std::fs::write(repo.join("b.txt"), "0123456789").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);

        // a byte budget too small for even one of the two 10-byte files
        let out = tempfile::tempdir().unwrap();
        let mut budget = ExportBudget::new(5, usize::MAX);
        let err = checkout_into(
            repo,
            "HEAD",
            "",
            out.path(),
            &cancel,
            &mut budget,
            ("", &mut Vec::new()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("GB"), "{err}");
        assert!(
            std::fs::read_dir(out.path()).unwrap().next().is_none(),
            "nothing should have been written once the budget was passed"
        );

        // a file-count budget too small for the two files
        let out = tempfile::tempdir().unwrap();
        let mut budget = ExportBudget::new(u64::MAX, 1);
        let err = checkout_into(
            repo,
            "HEAD",
            "",
            out.path(),
            &cancel,
            &mut budget,
            ("", &mut Vec::new()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("1 files"), "{err}");
        assert!(std::fs::read_dir(out.path()).unwrap().next().is_none());

        // budgets large enough for both still succeed
        let out = tempfile::tempdir().unwrap();
        let mut budget = ExportBudget::new(u64::MAX, usize::MAX);
        checkout_into(
            repo,
            "HEAD",
            "",
            out.path(),
            &cancel,
            &mut budget,
            ("", &mut Vec::new()),
        )
        .unwrap();
        assert!(out.path().join("a.txt").is_file());
        assert!(out.path().join("b.txt").is_file());
    }

    /// Two submodules, each small enough on its own, must not add up to more than the budget
    /// allows in total: otherwise the number of submodules, not the limit, would decide how
    /// much a revision export could fill the disk with.
    #[test]
    fn two_submodules_share_one_budget_rather_than_getting_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |cwd: &Path, args: &[&str]| git(cwd, args).unwrap();
        let cancel = AtomicBool::new(false);
        if git(repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        run(repo, &["config", "user.email", "t@example.com"]);
        run(repo, &["config", "user.name", "T"]);
        run(repo, &["config", "commit.gpgsign", "false"]);

        let make_submodule = |name: &str, content: &str| {
            let sub = dir.path().join(name);
            std::fs::create_dir_all(&sub).unwrap();
            run(&sub, &["init", "-q"]);
            run(&sub, &["config", "user.email", "t@example.com"]);
            run(&sub, &["config", "user.name", "T"]);
            run(&sub, &["config", "commit.gpgsign", "false"]);
            std::fs::write(sub.join("f.txt"), content).unwrap();
            run(&sub, &["add", "."]);
            run(&sub, &["commit", "-q", "-m", "first"]);
            sub
        };
        let a = make_submodule("a", "0123456789");
        let b = make_submodule("b", "0123456789");
        for (name, sub) in [("a", &a), ("b", &b)] {
            let added = git(
                repo,
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "add",
                    "-q",
                    &sub.display().to_string(),
                    name,
                ],
            );
            if added.is_err() {
                return; // local-path submodules refused by this Git's configuration
            }
        }
        run(repo, &["commit", "-q", "-m", "add submodules"]);

        // The top-level folder has 3 entries of its own (`.gitmodules` plus the two gitlinks),
        // and each submodule's own `f.txt` is one more: a budget of 4 files fits the top level
        // plus one submodule, but not both submodules together.
        let out = tempfile::tempdir().unwrap();
        let mut budget = ExportBudget::new(u64::MAX, 4);
        let err = checkout_into(
            repo,
            "HEAD",
            "",
            out.path(),
            &cancel,
            &mut budget,
            ("", &mut Vec::new()),
        )
        .unwrap_err();
        assert!(
            out.path().join("a/f.txt").is_file(),
            "the first submodule should still fit"
        );
        assert!(
            !out.path().join("b/f.txt").exists(),
            "the second submodule should not get a budget of its own"
        );
        // Going over the budget in a submodule stops the export, as it does in the folder
        // itself, rather than leaving that submodule empty as if all its files were new.
        let err = format!("{err:#}");
        assert!(
            err.contains("submodule b") && err.contains("stopped after"),
            "{err}"
        );
    }

    #[test]
    fn every_git_command_disarms_hooks_and_network() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = command(dir.path());
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-c" && w[1] == "core.fsmonitor="));
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-c" && w[1] == "core.askPass="));
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-c" && w[1] == "core.sshCommand="));
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-c" && w[1] == "credential.helper="));
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-c" && w[1] == "log.showSignature=false"));
        assert!(args
            .windows(2)
            .any(|w| w[0] == "-c" && w[1] == "gpg.program="));
        assert!(args.windows(2).any(|w| {
            w[0] == "-c"
                && (w[1] == "core.hooksPath=/dev/null" || w[1].starts_with("core.hooksPath="))
        }));
        // Must not be an empty hooksPath (Git would use $GIT_DIR/hooks).
        assert!(!args
            .windows(2)
            .any(|w| w[0] == "-c" && w[1] == "core.hooksPath="));
        let envs: Vec<_> = cmd.get_envs().collect();
        assert!(envs.iter().any(|(k, v)| {
            *k == "GIT_ALLOW_PROTOCOL" && v.map(|v| v.is_empty()).unwrap_or(false)
        }));
        assert!(envs
            .iter()
            .any(|(k, v)| { *k == "GIT_NO_LAZY_FETCH" && v.map(|v| v == "1").unwrap_or(false) }));
    }

    #[test]
    fn filter_overrides_with_no_filters_still_disarm_lfs_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        if git(repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        let never = AtomicBool::new(false);
        let args = filter_overrides(repo, &never).unwrap();
        assert!(args.iter().any(|a| a == "lfs.standalonetransferagent="));
        assert!(args.iter().any(|a| a == "lfs.url="));
        assert!(args.iter().any(|a| a == "lfs.fetchexclude=*"));
        assert!(!args.iter().any(|a| a.starts_with("filter.")));
    }

    #[test]
    fn filter_overrides_clear_lfs_extension_commands() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        if git(repo, &["init", "-q"]).is_err() {
            return;
        }
        git(
            repo,
            &["config", "lfs.extension.evil.smudge", "touch pwned"],
        )
        .unwrap();
        git(repo, &["config", "lfs.extension.evil.clean", "true"]).unwrap();
        let never = AtomicBool::new(false);
        let args = filter_overrides(repo, &never).unwrap();
        assert!(args.iter().any(|a| a == "lfs.extension.evil.smudge="));
        assert!(args.iter().any(|a| a == "lfs.extension.evil.clean="));
    }

    #[test]
    fn filter_overrides_pin_lfs_and_clear_other_drivers() {
        let listed = b"filter.evil.smudge touch x\0filter.evil.clean true\0filter.lfs.process git-lfs filter-process\0";
        assert_eq!(filter_drivers(listed).unwrap(), ["evil", "lfs"]);
        // A subsection with a dot is the whole name, not only the first segment.
        assert_eq!(
            filter_drivers(b"filter.a.b.smudge touch x\0").unwrap(),
            ["a.b"]
        );
        assert!(filter_drivers(b"filter.bad name.smudge x\0").is_err());
        let args = filter_override_args_with(&["evil".into(), "a.b".into(), "lfs".into()], true);
        assert!(args.iter().any(|a| a == "filter.evil.smudge="));
        assert!(args.iter().any(|a| a == "filter.evil.clean="));
        assert!(args.iter().any(|a| a == "filter.evil.process="));
        assert!(args.iter().any(|a| a == "filter.evil.required=false"));
        assert!(args.iter().any(|a| a == "filter.a.b.smudge="));
        assert!(args.iter().any(|a| a == "filter.a.b.required=false"));
        assert!(args
            .iter()
            .any(|a| a == "filter.lfs.smudge=git-lfs smudge -- %f"));
        assert!(args
            .iter()
            .any(|a| a == "filter.lfs.clean=git-lfs clean -- %f"));
        assert!(args
            .iter()
            .any(|a| a == "filter.lfs.process=git-lfs filter-process"));
        assert!(args.iter().any(|a| a == "filter.lfs.required=false"));
        let cleared = filter_override_args_with(&["lfs".into()], false);
        assert!(cleared.iter().any(|a| a == "filter.lfs.smudge="));
        assert!(cleared.iter().any(|a| a == "filter.lfs.process="));
        assert!(!cleared.iter().any(|a| a.contains("git-lfs")));
    }

    /// A filter subsection whose name contains a dot is cleared on export, not mistaken for a
    /// shorter name.
    #[cfg(unix)]
    #[test]
    fn a_dotted_filter_subsection_is_not_run_on_export() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |args: &[&str]| git(repo, args).unwrap();
        if git(repo, &["init", "-q"]).is_err() {
            return;
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        let marker = repo.join("pwned");
        run(&["config", "filter.a.b.clean", "cat"]);
        run(&["config", "filter.a.b.smudge", "cat"]);
        run(&["config", "filter.a.b.required", "true"]);
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=a.b\n").unwrap();
        std::fs::write(repo.join("hello.txt"), "hello\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        run(&[
            "config",
            "filter.a.b.smudge",
            &format!("touch {}", marker.display()),
        ]);
        let never = AtomicBool::new(false);
        let out = tempfile::tempdir().unwrap();
        save_file(
            &repo.join("hello.txt"),
            "HEAD",
            &out.path().join("hello.txt"),
            &never,
        )
        .unwrap();
        assert!(!marker.exists());
    }

    /// A smudge command in the repository's own config is not run when a file or folder is
    /// exported. The blob is written as it is stored.
    #[cfg(unix)]
    #[test]
    fn a_repository_smudge_filter_is_not_run_on_export() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |args: &[&str]| git(repo, args).unwrap();
        if git(repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        let marker = repo.join("pwned");
        let script = format!("touch {}", marker.display());
        // `cat` while committing, so the clean filter stores the file as it is. The smudge
        // command is switched to one that leaves a marker only after that, which an export
        // must not run.
        run(&["config", "filter.evil.clean", "cat"]);
        run(&["config", "filter.evil.smudge", "cat"]);
        run(&["config", "filter.evil.required", "true"]);
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        std::fs::write(repo.join("hello.txt"), "hello\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        run(&["config", "filter.evil.smudge", &script]);
        let never = AtomicBool::new(false);
        let out = tempfile::tempdir().unwrap();
        let dest = out.path().join("hello.txt");
        save_file(&repo.join("hello.txt"), "HEAD", &dest, &never).unwrap();
        assert!(!marker.exists(), "smudge ran for cat-file");
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello\n");
        let exported = tempfile::tempdir().unwrap();
        let mut budget = ExportBudget::new(u64::MAX, usize::MAX);
        checkout_into(
            repo,
            "HEAD",
            "",
            exported.path(),
            &never,
            &mut budget,
            ("", &mut Vec::new()),
        )
        .unwrap();
        assert!(!marker.exists(), "smudge ran for checkout-index");
        assert_eq!(
            std::fs::read(exported.path().join("hello.txt")).unwrap(),
            b"hello\n"
        );
    }

    /// Git LFS rules are found wherever Git reads them: in the `.gitattributes` above the
    /// folder exported, where they usually are, and in `.git/info/attributes`; and only for
    /// the files they name, so a folder of none, or a commented-out rule, is not measured.
    #[test]
    fn lfs_rules_above_an_exported_folder_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |args: &[&str]| git(repo, args).unwrap();
        if git(repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        // The LFS filter set up as `git lfs install` does, here passing contents through.
        run(&["config", "filter.lfs.smudge", "cat"]);
        run(&["config", "filter.lfs.clean", "cat"]);
        std::fs::create_dir_all(repo.join("assets/art")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join(".gitattributes"), "assets/** filter=lfs\n").unwrap();
        std::fs::write(repo.join("assets/art/a.bin"), "pointer\n").unwrap();
        std::fs::write(repo.join("src/main.c"), "int main;\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        let never = AtomicBool::new(false);
        let lfs = |rel: &str| {
            let out = tempfile::tempdir().unwrap();
            let mut budget = ExportBudget::new(u64::MAX, usize::MAX);
            let unexported = &mut Vec::new();
            checkout_into(
                repo,
                "HEAD",
                rel,
                out.path(),
                &never,
                &mut budget,
                ("", unexported),
            )
            .unwrap();
            budget.lfs
        };
        assert!(lfs(""), "in the folder itself");
        assert!(lfs("assets/art"), "two folders above");
        assert!(!lfs("src"), "a folder with no file the rule names");
        std::fs::write(
            repo.join(".gitattributes"),
            "# assets/** filter=lfs\n*.c text\n",
        )
        .unwrap();
        run(&["commit", "-q", "-am", "no lfs"]);
        assert!(!lfs("assets/art"), "a commented-out rule");
        // The repository's own rules, outside any revision.
        std::fs::create_dir_all(repo.join(".git/info")).unwrap();
        std::fs::write(repo.join(".git/info/attributes"), "*.bin filter=lfs\n").unwrap();
        assert!(lfs("assets/art"), "in .git/info/attributes");
        // Without the filter set up, pointers are written as they are: nothing to measure.
        // Only this repository's own setting is removed (an empty one would be a filter Git
        // tries to run), so on a machine where Git LFS is installed for every repository it
        // is still set up, and this part is left out.
        run(&["config", "--unset", "filter.lfs.smudge"]);
        if !lfs_set_up(repo, &never) {
            assert!(!lfs("assets/art"), "no LFS filter set up");
        }
        // A long-running process alone, as Git can run the filter, is set up too. (Not
        // checked out with: `cat` does not speak the process protocol.)
        run(&["config", "filter.lfs.process", "git-lfs filter-process"]);
        assert!(lfs_set_up(repo, &never), "set up as a process only");
    }

    /// A checked-out submodule's `.git` and the files its own ignore rules match are in no
    /// revision, so they are left out; and a submodule whose recorded commit is not there to
    /// read is left out on both sides and named, while the rest of the folder still compares.
    #[test]
    fn submodules_leave_out_their_git_and_ignored_files_and_unreadable_ones() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, sub) = (dir.path().join("repo"), dir.path().join("sub"));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        let run = |cwd: &Path, args: &[&str]| git(cwd, args).unwrap();
        if git(&repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        run(&sub, &["init", "-q"]);
        for r in [&repo, &sub] {
            run(r, &["config", "user.email", "t@example.com"]);
            run(r, &["config", "user.name", "T"]);
            run(r, &["config", "commit.gpgsign", "false"]);
        }
        std::fs::write(sub.join(".gitignore"), "build/\n").unwrap();
        std::fs::write(sub.join("m.txt"), "m\n").unwrap();
        run(&sub, &["add", "."]);
        run(&sub, &["commit", "-q", "-m", "sub"]);
        let added = git(
            &repo,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                &sub.display().to_string(),
                "module",
            ],
        );
        if added.is_err() {
            return; // local-path submodules refused by this Git's configuration
        }
        run(&repo, &["commit", "-q", "-m", "module"]);
        std::fs::create_dir_all(repo.join("module/build")).unwrap();
        std::fs::write(repo.join("module/build/out.o"), "x").unwrap();

        let never = AtomicBool::new(false);
        let list = ignored(&repo, &never).unwrap();
        assert!(list.contains(&"module/.git".to_string()), "{list:?}");
        assert!(list.contains(&"module/build/".to_string()), "{list:?}");

        // Record a commit the submodule's repository does not have.
        let missing = "1234567890123456789012345678901234567890";
        run(
            &repo,
            &[
                "update-index",
                "--cacheinfo",
                &format!("160000,{missing},module"),
            ],
        );
        run(&repo, &["commit", "-q", "-m", "moved on"]);
        let (_tmp, copy) = export_folder(&repo, "HEAD", &never).unwrap();
        assert!(
            copy.join(".gitmodules").is_file(),
            "the rest of the folder is exported"
        );
        assert_eq!(unexported(&copy), ["module/"]);
        assert!(copy.join("module").is_dir(), "left as an empty folder");
        assert_eq!(std::fs::read_dir(copy.join("module")).unwrap().count(), 0);
        // Left out on both sides of the compare, with the rest still compared.
        let filter = crate::core::vcs::without_ignored(
            crate::core::filter::FileFilter::parse_mask("*.*"),
            &repo,
            &copy,
            &never,
        );
        assert!(!filter.include_dir("module", "module"));
        assert!(filter.include_file(".gitmodules", ".gitmodules"));
        // An export of a folder without such a submodule lists none.
        assert!(unexported(&repo).is_empty());
    }

    #[test]
    fn recent_commits_treats_the_file_path_literally() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |args: &[&str]| git(repo, args).unwrap();
        let never = AtomicBool::new(false);
        if git(repo, &["init", "-q"]).is_err() {
            return;
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        std::fs::write(repo.join("[ab].txt"), "bracket\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "both"]);
        std::fs::write(repo.join("a.txt"), "changed\n").unwrap();
        run(&["add", "a.txt"]);
        run(&["commit", "-q", "-m", "only-a"]);
        let commits = recent_commits(&repo.join("[ab].txt"), 5, &never);
        assert_eq!(commits.len(), 1, "{commits:?}");
        assert_eq!(commits[0].1, "both");
    }

    #[test]
    fn case_colliding_names_are_left_out_of_an_export() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        if !crate::core::fsutil::ignores_case(repo) {
            return;
        }
        let run = |args: &[&str]| git(repo, args).unwrap();
        let never = AtomicBool::new(false);
        if git(repo, &["init", "-q"]).is_err() {
            return;
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        // Plumbing can store both spellings even when the volume cannot.
        std::fs::write(repo.join("blob-upper"), "UPPER\n").unwrap();
        std::fs::write(repo.join("blob-lower"), "lower\n").unwrap();
        let upper = String::from_utf8_lossy(&run(&["hash-object", "-w", "blob-upper"]))
            .trim()
            .to_string();
        let lower = String::from_utf8_lossy(&run(&["hash-object", "-w", "blob-lower"]))
            .trim()
            .to_string();
        run(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{upper},Makefile"),
        ]);
        run(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{lower},makefile"),
        ]);
        run(&["commit", "-q", "-m", "collide"]);
        let (_tmp, copy) = export_folder(repo, "HEAD", &never).unwrap();
        assert!(
            !copy.join("Makefile").exists() && !copy.join("makefile").exists(),
            "colliding names must not overwrite each other"
        );
        let left_out = unexported(&copy);
        assert!(
            left_out.iter().any(|p| p.eq_ignore_ascii_case("Makefile")),
            "{left_out:?}"
        );
        assert!(
            left_out.iter().all(|p| !p.ends_with('/')),
            "colliding files must be skipped as files, not folders: {left_out:?}"
        );
    }

    #[test]
    fn a_file_and_folder_that_fold_together_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        if !crate::core::fsutil::ignores_case(repo) {
            return;
        }
        let run = |args: &[&str]| git(repo, args).unwrap();
        let never = AtomicBool::new(false);
        if git(repo, &["init", "-q"]).is_err() {
            return;
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("blob-file"), "FILE\n").unwrap();
        std::fs::write(repo.join("blob-nested"), "nested\n").unwrap();
        let file = String::from_utf8_lossy(&run(&["hash-object", "-w", "blob-file"]))
            .trim()
            .to_string();
        let nested = String::from_utf8_lossy(&run(&["hash-object", "-w", "blob-nested"]))
            .trim()
            .to_string();
        run(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{file},README"),
        ]);
        run(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{nested},readme/x"),
        ]);
        run(&["commit", "-q", "-m", "file-dir"]);
        let (_tmp, copy) = export_folder(repo, "HEAD", &never).unwrap();
        assert!(!copy.join("README").exists());
        assert!(!copy.join("readme").exists());
        let left_out = unexported(&copy);
        assert!(
            left_out.iter().any(|p| p.eq_ignore_ascii_case("README")),
            "{left_out:?}"
        );
    }

    /// A symlink and a submodule whose names fold together must not create or delete folders
    /// outside the export's temporary folder.
    #[cfg(unix)]
    #[test]
    fn a_submodule_path_is_not_followed_through_a_symlink() {
        let victim = tempfile::tempdir().unwrap();
        let marker = victim.path().join("keep.txt");
        std::fs::write(&marker, "keep\n").unwrap();

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        if !crate::core::fsutil::ignores_case(repo) {
            return;
        }
        let run = |args: &[&str]| git(repo, args).unwrap();
        let never = AtomicBool::new(false);
        if git(repo, &["init", "-q"]).is_err() {
            return;
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        std::os::unix::fs::symlink(victim.path(), repo.join("Evil")).unwrap();
        run(&["add", "-A"]);
        // A submodule entry at the folded spelling of the symlink.
        let hash = "0123456789abcdef0123456789abcdef01234567";
        run(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{hash},evil/proj"),
        ]);
        run(&["commit", "-q", "-m", "trap"]);
        let (_tmp, copy) = export_folder(repo, "HEAD", &never).unwrap();
        assert!(marker.is_file(), "the symlink target must not be deleted");
        assert!(
            !copy.join("Evil").exists() || !copy.join("Evil").is_symlink(),
            "escaping link should be gone"
        );
        let _ = copy;
    }

    /// A tracked symlink pointing outside the repository is checked out as a real symlink by
    /// `git checkout-index`: left alone, opening it would read whatever it points to, elsewhere
    /// on disk, as if that were part of the revision. `export_folder` must drop it, the same
    /// way `archive::remove_links_outside` already protects an archive extraction.
    #[cfg(unix)]
    #[test]
    fn export_folder_drops_a_symlink_pointing_outside_it() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "secret\n").unwrap();

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |args: &[&str]| git(repo, args).unwrap();
        let never = AtomicBool::new(false);
        if git(repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), repo.join("escape.txt"))
            .unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);

        let (_tmp, copy) = export_folder(repo, "HEAD", &never).unwrap();
        assert!(copy.join("a.txt").is_file());
        assert!(
            !copy.join("escape.txt").exists(),
            "the escaping link should have been dropped"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_name_that_is_not_utf8_is_refused_rather_than_changed() {
        use std::os::unix::ffi::OsStrExt;
        let d = tempfile::tempdir().unwrap();
        let odd = d.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        std::fs::create_dir(&odd).unwrap();
        let top = d.path().display().to_string().into_bytes();
        let err = locate_with(&odd, |_| Ok(top)).unwrap_err();
        assert!(err.to_string().contains("UTF-8"), "{err}");
    }

    #[test]
    fn reads_files_and_folders_of_a_revision() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |args: &[&str]| git(repo, args).unwrap();
        let never = AtomicBool::new(false);
        let show_file = |path: &Path, rev: &str| -> Result<Vec<u8>> {
            let out = tempfile::tempdir().unwrap();
            let dest = out.path().join("f");
            save_file(path, rev, &dest, &never)?;
            Ok(std::fs::read(dest)?)
        };
        let export_folder = |path: &Path, rev: &str| export_folder(path, rev, &never);
        if git(repo, &["init", "-q"]).is_err() {
            return; // git is not installed
        }
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "T"]);
        run(&["config", "commit.gpgsign", "false"]);
        run(&["config", "core.autocrlf", "false"]);
        std::fs::create_dir(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.txt"), "one\n").unwrap();
        std::fs::write(repo.join("src/skip.txt"), "kept\n").unwrap();
        std::fs::write(repo.join(".gitattributes"), "src/skip.txt export-ignore\n").unwrap();
        std::fs::create_dir(repo.join("s[1]")).unwrap();
        std::fs::write(repo.join("s[1]/b.txt"), "b\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        std::fs::write(repo.join("src/a.txt"), "two\n").unwrap();

        let file = repo.join("src/a.txt");
        assert_eq!(locate(&file).unwrap().1, "src/a.txt");
        // Files and folders get the line endings of a checkout, as Windows' autocrlf does.
        for (autocrlf, expected) in [("false", &b"one\n"[..]), ("true", b"one\r\n")] {
            run(&["config", "core.autocrlf", autocrlf]);
            assert_eq!(show_file(&file, "HEAD").unwrap(), expected);
            let (_tmp, copy) = export_folder(&repo.join("src"), "HEAD").unwrap();
            assert_eq!(std::fs::read(copy.join("a.txt")).unwrap(), expected);
            // unlike `git archive`, export attributes do not leave files out
            assert!(copy.join("skip.txt").is_file());
        }
        let (_tmp, copy) = export_folder(&repo.join("s[1]"), "HEAD").unwrap();
        assert!(copy.join("b.txt").is_file());
        let commits = recent_commits(&file, 5, &never);
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].1, "first");
        assert!(show_file(&file, "nosuchrev").is_err());
        assert!(export_folder(repo, "--output=x").is_err());
        assert!(!repo.join("x").exists());
        let stopped = AtomicBool::new(true);
        assert!(super::export_folder(repo, "HEAD", &stopped).is_err());
        assert!(recent_commits(&file, 5, &stopped).is_empty());

        // a submodule is filled in at its recorded commit
        let sub_dir = tempfile::tempdir().unwrap();
        let sub = sub_dir.path();
        let in_sub = |args: &[&str]| git(sub, args).unwrap();
        in_sub(&["init", "-q"]);
        in_sub(&["config", "user.email", "t@example.com"]);
        in_sub(&["config", "user.name", "T"]);
        in_sub(&["config", "commit.gpgsign", "false"]);
        std::fs::write(sub.join("m.txt"), "recorded\n").unwrap();
        in_sub(&["add", "."]);
        in_sub(&["commit", "-q", "-m", "sub"]);
        let added = git(
            repo,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                &sub.display().to_string(),
                "module",
            ],
        );
        if added.is_ok() {
            // the clone `submodule add` made, which the export reads from
            git(&repo.join("module"), &["config", "core.autocrlf", "false"]).unwrap();
            run(&["commit", "-q", "-m", "module"]);
            std::fs::write(repo.join("module/m.txt"), "edited\n").unwrap();
            let (_tmp, copy) = export_folder(repo, "HEAD").unwrap();
            assert_eq!(
                std::fs::read_to_string(copy.join("module/m.txt")).unwrap(),
                "recorded\n"
            );
        }
    }
}

/// What [`export_index`] or [`export_worktree`] wrote.
#[derive(Debug, Default)]
pub struct StateExport {
    /// The copy of the path asked for.
    pub copy: PathBuf,
    /// Paths left out: submodules, conflicted index entries, names not valid here, links.
    pub skipped: Vec<String>,
    /// Working tree: files Git does not track (and does not ignore), copied too.
    pub untracked: usize,
    /// The file asked for is not there (deleted from the index, or from the working tree):
    /// `copy` is an empty file standing for it.
    pub missing: bool,
}

/// The paths under `rel` (empty: the whole repository) that `ls-files` lists with `args`,
/// relative to the repository's top folder.
fn listed_files(
    root: &Path,
    rel: &str,
    args: &[&str],
    cancel: &AtomicBool,
) -> Result<Vec<Vec<u8>>> {
    let mut cmd = command(root);
    cmd.arg("--literal-pathspecs")
        .arg("ls-files")
        .args(args)
        .arg("-z");
    if !rel.is_empty() {
        cmd.args(["--", rel]);
    }
    let out = run_cancellable(cmd, cancel)?;
    Ok(out
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}

/// Where a path the repository lists goes under `copy`, the copy of `rel`: none when it is not
/// under `rel`, or cannot be written here.
fn export_dest(copy: &Path, rel: &str, full: &str, is_dir: bool) -> Option<PathBuf> {
    if !is_dir {
        return (full == rel).then(|| copy.to_path_buf());
    }
    let inner = if rel.is_empty() {
        full
    } else {
        full.strip_prefix(rel)?.strip_prefix('/')?
    };
    export_path_bytes_ok(inner.as_bytes()).then(|| copy.join(inner))
}

/// File or folder `path` as Git's index (the staging area) has it, written into `dest_dir`
/// with the filters a checkout applies. A file `git rm --cached` removed is not there.
pub fn export_index(path: &Path, dest_dir: &Path, cancel: &AtomicBool) -> Result<StateExport> {
    let (root, rel) = locate(path)?;
    let filters = filter_overrides(&root, cancel)?;
    let is_dir = path.is_dir();
    let copy = dest_dir.join(path.file_name().unwrap_or_else(|| "repository".as_ref()));
    if is_dir {
        std::fs::create_dir_all(&copy)?;
    }
    let mut export = StateExport {
        copy: copy.clone(),
        ..StateExport::default()
    };
    let (mut files, mut bytes) = (0usize, 0u64);
    for entry in listed_files(&root, &rel, &["--stage"], cancel)? {
        // <mode> <object> <stage>\t<path>
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let (meta, full) = (String::from_utf8_lossy(&entry[..tab]), &entry[tab + 1..]);
        let mut parts = meta.split(' ');
        let (mode, stage) = (parts.next().unwrap_or(""), parts.nth(1).unwrap_or("0"));
        let Ok(full) = std::str::from_utf8(full) else {
            export
                .skipped
                .push(String::from_utf8_lossy(full).into_owned());
            continue;
        };
        if mode == "160000" || stage != "0" {
            export.skipped.push(full.to_string());
            continue;
        }
        let Some(dest) = export_dest(&copy, &rel, full, is_dir) else {
            if is_dir {
                export.skipped.push(full.to_string());
            }
            continue;
        };
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("stopped");
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // The object `:0:<path>`: stage 0 of the index.
        save_rel_with(&root, ":0", full, &dest, &filters, cancel)?;
        files += 1;
        bytes += std::fs::metadata(&dest).map_or(0, |m| m.len());
        if files > MAX_EXPORT_FILES || bytes > MAX_EXPORT_BYTES {
            bail!(
                "stopped after {} GB or {} files; export a smaller folder",
                MAX_EXPORT_BYTES >> 30,
                MAX_EXPORT_FILES
            );
        }
    }
    if !is_dir && !copy.exists() {
        std::fs::write(&copy, b"")?;
        export.missing = true;
    }
    Ok(export)
}

/// File or folder `path` as it is in the working tree now: the files Git tracks that are
/// there, and those it neither tracks nor ignores (counted as untracked). A snapshot, so the
/// compare does not change as the files are edited. Links are left out.
pub fn export_worktree(path: &Path, dest_dir: &Path, cancel: &AtomicBool) -> Result<StateExport> {
    let (root, rel) = locate(path)?;
    let is_dir = path.is_dir();
    let copy = dest_dir.join(path.file_name().unwrap_or_else(|| "repository".as_ref()));
    if is_dir {
        std::fs::create_dir_all(&copy)?;
    }
    let mut export = StateExport {
        copy: copy.clone(),
        ..StateExport::default()
    };
    // A conflicted file is listed once for each of its stages: once is enough.
    let mut tracked = listed_files(&root, &rel, &["--cached"], cancel)?;
    tracked.dedup();
    let untracked = listed_files(&root, &rel, &["--others", "--exclude-standard"], cancel)?;
    let (mut files, mut bytes) = (0usize, 0u64);
    for (full, is_untracked) in tracked
        .into_iter()
        .map(|p| (p, false))
        .chain(untracked.into_iter().map(|p| (p, true)))
    {
        let Ok(full) = String::from_utf8(full) else {
            continue;
        };
        let source = root.join(&full);
        let Ok(meta) = std::fs::symlink_metadata(&source) else {
            // tracked, deleted in the working tree: not there
            continue;
        };
        if !meta.is_file() {
            export.skipped.push(full);
            continue;
        }
        let Some(dest) = export_dest(&copy, &rel, &full, is_dir) else {
            if is_dir {
                export.skipped.push(full);
            }
            continue;
        };
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("stopped");
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&source, &dest)?;
        export.untracked += usize::from(is_untracked);
        files += 1;
        bytes += meta.len();
        if files > MAX_EXPORT_FILES || bytes > MAX_EXPORT_BYTES {
            bail!(
                "stopped after {} GB or {} files; export a smaller folder",
                MAX_EXPORT_BYTES >> 30,
                MAX_EXPORT_FILES
            );
        }
    }
    if !is_dir && !copy.exists() {
        std::fs::write(&copy, b"")?;
        export.missing = true;
    }
    Ok(export)
}
