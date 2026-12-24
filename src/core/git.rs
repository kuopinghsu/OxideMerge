//! Files and folders as they were in a Git revision, read with the `git` command.

use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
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

/// `git` run in `dir`, which takes the names it is given as they are. As it is set up on macOS, it
/// changes how the accents in them are written, and does not find a name that it has otherwise.
fn command(dir: &Path) -> Command {
    let mut cmd = command_on_disk(dir);
    if cfg!(target_os = "macos") {
        cmd.arg("-c").arg("core.precomposeunicode=false");
    }
    cmd
}

/// [`command`] for listing what is in folders on the disk, where names have to be written as Git
/// has them.
fn command_on_disk(dir: &Path) -> Command {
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
pub(super) fn wait(
    child: &mut std::process::Child,
    program: &str,
    cancel: &AtomicBool,
) -> Result<std::process::ExitStatus> {
    // Looked at often at first: most commands end within milliseconds, and a compare of a
    // revision runs several in a row, each waited for. Then every 20 ms, as quickly as a stop
    // is noticed.
    let mut pause = std::time::Duration::from_millis(1);
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{program} was stopped");
        }
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(std::time::Duration::from_millis(20));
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
    locate_in(path, None)
}

/// [`locate`], with the path as revision `rev` writes it when it is there.
fn locate_in(path: &Path, rev: Option<&str>) -> Result<(PathBuf, String)> {
    let (root, rel) = locate_with(path, top_folder)?;
    let rel = match cfg!(target_os = "macos") && !rel.is_ascii() {
        true => written_in_git(&root, rel, rev),
        false => rel,
    };
    Ok((root, rel))
}

/// Whether folder `path` has its accents written in another way in commit `left` than in `right`.
pub fn written_apart(path: &Path, left: &str, right: &str) -> Result<bool> {
    let [left, right] = [left, right].map(|rev| locate_in(path, Some(rev)));
    Ok(left?.1 != right?.1)
}

/// The path `rel` of the disk as the repository at `root` writes it, for a file system that takes
/// the ways to write an accent for the same. In `rev` first.
fn written_in_git(root: &Path, rel: String, rev: Option<&str>) -> String {
    use super::fsutil::{compose, decompose};
    let composed = compose(&rel).into_owned();
    let mut ways = vec![rel.clone(), composed.clone(), decompose(&rel).into_owned()];
    ways.dedup();
    let commit = |rev| ["ls-tree", "-z", "--name-only", "--full-tree", rev, "--"];
    let index = ["ls-files", "-z", "--cached", "--"];
    // One that Git does not have yet is written as Git lists it.
    let new = ["ls-files", "-z", "--others", "--directory", "--"];
    let mut lists = vec![(&index[..], false)];
    let [asked, head] = [rev.map(commit), Some(commit("HEAD"))];
    lists.extend(head.iter().map(|list| (&list[..], false)));
    lists.push((&new, true));
    lists.splice(0..0, asked.iter().map(|list| (&list[..], false)));
    for (list, new) in lists {
        let mut cmd = match new {
            true => command_on_disk(root),
            false => command(root),
        };
        cmd.arg("--literal-pathspecs").args(list).args(&ways);
        let listed = run(cmd, None).unwrap_or_default();
        let has = |way: &&String| {
            let names = listed.split(|&b| b == 0);
            let mut rest = names.filter_map(|name| name.strip_prefix(way.as_bytes()));
            rest.any(|rest| rest.is_empty() || rest[0] == b'/')
        };
        if let Some(way) = ways.iter().find(has) {
            return way.clone();
        }
    }
    // What Git makes of it.
    composed
}

/// What `git rev-parse --show-toplevel` prints in `dir`. One compare of a revision asks this
/// several times for the same folder, and each start of Git costs tens of milliseconds on
/// Windows, so an answer is kept for a short while: as long as the top folder still holds its
/// `.git` and no `.git` has appeared in a folder between `dir` and it, a new repository there.
fn top_folder(dir: &Path) -> Result<Vec<u8>> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    const KEEP: Duration = Duration::from_secs(30);
    static TOPS: Mutex<Vec<(PathBuf, Vec<u8>, Instant)>> = Mutex::new(Vec::new());
    let still_true = |top: &[u8]| {
        let top = Path::new(
            std::str::from_utf8(top)
                .unwrap_or_default()
                .trim_end_matches(['\n', '\r']),
        );
        if top.as_os_str().is_empty() || !top.join(".git").exists() {
            return false;
        }
        for folder in dir.ancestors() {
            if folder == top {
                return true;
            }
            if folder.join(".git").exists() {
                return false;
            }
        }
        false
    };
    {
        let mut tops = TOPS.lock().unwrap_or_else(|e| e.into_inner());
        tops.retain(|(_, _, at)| at.elapsed() < KEEP);
        if let Some((_, top, _)) = tops.iter().find(|(d, _, _)| d == dir) {
            if still_true(top) {
                return Ok(top.clone());
            }
        }
    }
    let top = git(dir, &["rev-parse", "--show-toplevel"])?;
    let mut tops = TOPS.lock().unwrap_or_else(|e| e.into_inner());
    tops.retain(|(d, _, _)| d != dir);
    tops.push((dir.to_path_buf(), top.clone(), Instant::now()));
    Ok(top)
}

/// The top folder that `top` prints when run in the folder of `path`, and the path relative
/// to it with `/` separators (empty for the top folder itself).
pub(super) fn locate_with(
    path: &Path,
    top: impl FnOnce(&Path) -> Result<Vec<u8>>,
) -> Result<(PathBuf, String)> {
    let abs = canonical_path(path)?;
    let dir = if abs.is_dir() {
        abs.clone()
    } else {
        // The file, or a folder above it, may already be gone from the working copy.
        existing_dir(abs.parent().context("no parent folder")?)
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

/// Canonical path without the `\\?\` prefix Windows adds, which git does not print, and with
/// this computer's own share of a drive as the drive.
pub(crate) fn dunce_canonical(path: &Path) -> Result<PathBuf> {
    let p = std::fs::canonicalize(path).with_context(|| path.display().to_string())?;
    let p = super::fsutil::without_own_share(p);
    #[cfg(windows)]
    if let Some(s) = p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if !s.starts_with("UNC\\") {
            return Ok(PathBuf::from(s));
        }
    }
    Ok(p)
}

/// `path` as Git, and a list of paths, writes it. A `\` is part of a name except on Windows.
pub(super) fn with_slashes(path: &Path) -> String {
    let path = path.to_string_lossy();
    match cfg!(windows) {
        true => path.replace('\\', "/"),
        false => path.into_owned(),
    }
}

/// Absolute path of `path` without following a final symlink to a file (so an index
/// symlink keeps its own name). A symlink to a folder is still followed.
pub fn canonical_path(path: &Path) -> Result<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            let target_dir = std::fs::metadata(path).is_ok_and(|t| t.is_dir());
            if target_dir {
                return dunce_canonical(path);
            }
            let name = path.file_name().context("no file name")?;
            let parent = match path.parent().filter(|p| !p.as_os_str().is_empty()) {
                Some(p) => dunce_canonical(p)?,
                None => dunce_canonical(Path::new("."))?,
            };
            let name = spelled(&parent, name);
            Ok(parent.join(name))
        }
        Ok(_) => dunce_canonical(path),
        // A two-revision compare names a file that may already be gone from the working
        // copy. Keep its name and resolve the nearest folder that is still there.
        Err(_) => {
            let name = path.file_name().context("no file name")?;
            let parent = match path.parent().filter(|p| !p.as_os_str().is_empty()) {
                Some(p) => canonical_path(p)?,
                None => dunce_canonical(Path::new("."))?,
            };
            Ok(parent.join(name))
        }
    }
}

/// The name of the entry of `folder` that `name` finds, which is spelled in another way where a
/// file system takes capitals and small letters, or two ways to write an accent, for the same.
fn spelled(folder: &Path, name: &std::ffi::OsStr) -> std::ffi::OsString {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let names: Vec<_> = entries.map(|entry| entry.file_name()).collect();
    if names.iter().any(|entry| entry == name) {
        return name.into();
    }
    let fold = super::folder::NameFold {
        case: true,
        unicode: true,
    };
    let key = |name: &std::ffi::OsStr| fold.key(&name.to_string_lossy());
    let found = names.into_iter().find(|entry| key(entry) == key(name));
    found.unwrap_or_else(|| name.into())
}

/// Whether `path` is present as a directory entry, including a dangling symlink.
pub(crate) fn entry_present(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// `path` if it is still on disk, otherwise the nearest folder above it that is.
pub(crate) fn existing_dir(path: &Path) -> PathBuf {
    let mut dir = path.to_path_buf();
    loop {
        if dir.as_os_str().is_empty() {
            return PathBuf::from(".");
        }
        if entry_present(&dir) {
            return dir;
        }
        dir = match dir.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            Some(_) => return PathBuf::from("."),
            None => return dir,
        };
    }
}

/// Whether `path` is a tree in revision `rev`. A folder gone from the working copy is
/// still a folder in the revisions that have it.
pub fn tree_in_rev(path: &Path, rev: &str, cancel: &AtomicBool) -> Result<bool> {
    let rev = check_rev(rev)?;
    let (root, rel) = locate_in(path, Some(rev))?;
    if rel.is_empty() {
        return Ok(true);
    }
    let object = format!("{rev}:{rel}");
    let mut cmd = command(&root);
    cmd.args(["cat-file", "-t", &object]);
    match run_cancellable(cmd, cancel) {
        Ok(out) => Ok(String::from_utf8_lossy(&out).trim() == "tree"),
        Err(e) if cancel.load(Ordering::Relaxed) => Err(e),
        Err(_) => Ok(false),
    }
}

/// Whether the index lists files under `path` (a folder), as opposed to `path` itself.
pub fn index_has_folder(path: &Path, cancel: &AtomicBool) -> Result<bool> {
    let (root, rel) = locate(path)?;
    if rel.is_empty() {
        return Ok(true);
    }
    let listed = listed_files(&root, &rel, &["--stage"], cancel)?;
    let prefix = format!("{rel}/");
    Ok(listed.iter().any(|entry| {
        let full = entry
            .iter()
            .position(|&b| b == b'\t')
            .map(|i| &entry[i + 1..])
            .unwrap_or(entry);
        full != rel.as_bytes() && full.starts_with(prefix.as_bytes())
    }))
}

/// Whether the index lists `path` itself (a file, symlink, or unmerged file), as opposed to
/// files under it.
pub fn index_has_file(path: &Path, cancel: &AtomicBool) -> Result<bool> {
    let (root, rel) = locate(path)?;
    if rel.is_empty() {
        return Ok(false);
    }
    let listed = listed_files(&root, &rel, &["--stage"], cancel)?;
    Ok(listed.iter().any(|entry| {
        let full = entry
            .iter()
            .position(|&b| b == b'\t')
            .map(|i| &entry[i + 1..])
            .unwrap_or(entry);
        full == rel.as_bytes()
    }))
}

/// Whether a Git state capture of `path` is a folder: one on disk, or, when it is gone,
/// one the index or `HEAD` still has as a tree.
pub fn state_is_folder(path: &Path, cancel: &AtomicBool) -> Result<bool> {
    if path.is_dir() {
        return Ok(true);
    }
    if entry_present(path) {
        return Ok(false);
    }
    if index_has_folder(path, cancel)? {
        return Ok(true);
    }
    tree_in_rev(path, "HEAD", cancel)
}

/// A revision is passed to git as an argument, so it must not look like an option.
pub(super) fn check_rev(rev: &str) -> Result<&str> {
    let rev = rev.trim();
    if rev.is_empty() || rev.starts_with('-') {
        bail!("invalid revision: {rev}");
    }
    Ok(rev)
}

/// Whether file `path` is present in revision `rev` (a blob or a symlink), without writing it.
pub fn path_in_rev(path: &Path, rev: &str, cancel: &AtomicBool) -> Result<bool> {
    let rev = check_rev(rev)?;
    let (root, rel) = locate_in(path, Some(rev))?;
    let object = format!("{rev}:{rel}");
    let mut cmd = command(&root);
    cmd.args(["cat-file", "-e", &object]);
    match run_cancellable(cmd, cancel) {
        Ok(_) => Ok(true),
        Err(e) if cancel.load(Ordering::Relaxed) => Err(e),
        // Exit 128 for a missing path; the revision is already resolved by the caller.
        Err(_) => Ok(false),
    }
}

/// Whether commit `commit` has a file at `rel` in `folder`, a folder in a working copy, or a
/// submodule there or above it, of which it has only the name. Names that the file system takes for
/// the same are the same.
pub fn file_in_commit(
    folder: &Path,
    rel: &Path,
    commit: &str,
    cancel: &AtomicBool,
) -> Result<bool> {
    let (root, base) = locate(folder)?;
    let fold = super::folder::NameFold::of(std::slice::from_ref(&root));
    let names: Vec<_> = rel.components().map(|c| c.as_os_str()).collect();
    let mut folders = vec![base];
    for (n, name) in names.iter().enumerate() {
        let key = fold.key(&name.to_string_lossy());
        let mut inner = Vec::new();
        for folder in &folders {
            let mut cmd = command(&root);
            cmd.args(["--literal-pathspecs", "ls-tree", "-z", "--full-tree"]);
            cmd.args(["--end-of-options", check_rev(commit)?]);
            if !folder.is_empty() {
                cmd.args(["--", &format!("{folder}/")]);
            }
            for entry in run_cancellable(cmd, cancel)?.split(|&b| b == 0) {
                let entry = String::from_utf8_lossy(entry);
                let Some((about, at)) = entry.split_once('\t') else {
                    continue;
                };
                if at.rsplit('/').next().map(|name| fold.key(name)) != Some(key.clone()) {
                    continue;
                }
                match about.split(' ').nth(1) {
                    Some("commit") => return Ok(true),
                    Some("blob") if n + 1 == names.len() => return Ok(true),
                    Some("tree") => inner.push(at.to_owned()),
                    _ => {}
                }
            }
        }
        folders = inner;
    }
    Ok(false)
}

/// Writes file `path` as it was in revision `rev` (a commit, branch, tag, `HEAD~2`, ...) to the
/// new file `dest`, with the line endings and filters a checkout would apply, like the working
/// copy it is compared to. Refuses a file larger than [`MAX_EXPORT_BYTES`], as a folder export
/// would.
pub fn save_file(path: &Path, rev: &str, dest: &Path, cancel: &AtomicBool) -> Result<()> {
    let rev = check_rev(rev)?;
    let (root, rel) = locate_in(path, Some(rev))?;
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
    export_tree(path, rev, None, cancel)
}

/// What a copy of a folder that has only the changed files of it is of.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Changed {
    /// What may not be the same in the copy and in the folder, on either side, relative to the
    /// folder with `/` separators: files, and folders with all that is in them.
    pub paths: Vec<String>,
    /// The files known to be the same, so not in the copy, likewise.
    pub unchanged: Vec<String>,
}

/// [`export_folder`] with only the files that the working tree does not have as `rev` does, and
/// what those lead to when they are links.
pub(super) fn export_changed_since(
    path: &Path,
    rev: &str,
    cancel: &AtomicBool,
) -> Result<(tempfile::TempDir, PathBuf, Changed)> {
    let mut changed = Changed::default();
    let (dir, copy) = export_tree(path, rev, Some(&mut changed), cancel)?;
    Ok((dir, copy, changed))
}

/// `path`, a path of the repository, relative to the folder `rel` of it; nothing for one that is
/// not in the folder, or is the folder. What ends with `/` still does.
pub(super) fn within_folder(rel: &str, path: &str) -> Option<String> {
    let inner = match rel.is_empty() {
        true => path,
        false => path.strip_prefix(rel)?.strip_prefix('/')?,
    };
    (!inner.is_empty() && inner != "/").then(|| inner.to_owned())
}

fn export_tree(
    path: &Path,
    rev: &str,
    mut changed: Option<&mut Changed>,
    cancel: &AtomicBool,
) -> Result<(tempfile::TempDir, PathBuf)> {
    let rev = check_rev(rev)?;
    let (root, rel) = locate_in(path, Some(rev))?;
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
        ("", &mut unexported, changed.as_deref_mut()),
    )?;
    if let Some(changed) = changed {
        for paths in [&mut changed.paths, &mut changed.unchanged] {
            let within = paths.iter().filter_map(|p| within_folder(&rel, p));
            *paths = within.collect();
        }
    }
    // A tracked symlink (including one from a submodule) is checked out as a real symlink; one
    // crafted to point outside the temporary folder could otherwise be opened and shown as if
    // it were part of the revision, the same risk `archive::remove_links_outside` already
    // guards extracting an archive against.
    for (gone, _) in super::archive::remove_links_outside(dir.path())? {
        if let Ok(gone) = gone.strip_prefix(EXPORT_TREE) {
            unexported.push(with_slashes(gone));
        }
    }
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
    let within = unexported.iter().filter_map(|p| within_folder(&rel, p));
    let within: Vec<String> = within.collect();
    note_unexported(dir.path(), &within)?;
    Ok((dir, copy))
}

/// Writes the list of `paths` that an export in the temporary folder `dir` could not
/// materialize, relative to the folder exported, for [`unexported`] to read.
pub(super) fn note_unexported(dir: &Path, paths: &[String]) -> Result<()> {
    if !paths.is_empty() {
        std::fs::write(dir.join(UNEXPORTED_LIST), paths.join("\0"))?;
    }
    Ok(())
}

/// Writes what the links in the list of [`note_unexported`] held, for [`unexported_links`].
pub(super) fn note_links(dir: &Path, links: &[(String, String)]) -> Result<()> {
    if !links.is_empty() {
        let fields = links.iter().flat_map(|(name, target)| [&name[..], target]);
        let fields: Vec<&str> = fields.collect();
        std::fs::write(dir.join(UNEXPORTED_LINKS), fields.join("\0"))?;
    }
    Ok(())
}

/// The folder of an export that holds the revision's tree, and the file beside it that lists
/// paths the export could not materialize (submodules, case collisions, links that lead out of
/// it, …), separated by NUL, relative to the folder exported. A folder or submodule ends with
/// `/`. Neither is inside the folder compared.
const EXPORT_TREE: &str = "oxidemerge-tree";
pub(super) const UNEXPORTED_LIST: &str = "oxidemerge-unexported-submodules.txt";
/// The links among them, each name followed by what the link held.
pub(super) const UNEXPORTED_LINKS: &str = "oxidemerge-unexported-links.txt";

/// Paths that [`export_folder`], or the export of another version control system, could not
/// materialize for the copy `copy` it returned, relative to `copy` with `/` separators: a folder
/// or submodule ends with `/`. Each is left out of a compare on both sides. None for any other
/// folder.
pub fn unexported(copy: &Path) -> Vec<String> {
    export_notes(copy, UNEXPORTED_LIST)
}

/// What tells those of [`unexported`] from another state of them: where a link led, the revision of a
/// subrepository, or after a line end what the version control system knows a file by. Git's own
/// exports do not tell, as [`differing`] compares them.
pub fn unexported_links(copy: &Path) -> std::collections::BTreeMap<String, String> {
    let fields = export_notes(copy, UNEXPORTED_LINKS);
    let (links, _) = fields.as_chunks::<2>();
    links
        .iter()
        .cloned()
        .map(<(String, String)>::from)
        .collect()
}

/// Whether `rel`, a path in the folder compared, is what `name` of [`unexported`] stands for, or
/// is in it: with a submodule, all that it holds was left out.
pub fn left_out_has(name: &str, rel: &Path) -> bool {
    let fold = super::folder::NameFold::USUAL;
    let [name, rel] = [fold.key(name), fold.key(&with_slashes(rel))];
    name == rel || name.ends_with('/') && format!("{rel}/").starts_with(&name)
}

/// The temporary folder of the export that `copy` is of, or is in, which has the notes of it.
pub(super) fn export_dir(copy: &Path) -> Option<&Path> {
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
    let other = |a: &&Path| {
        let name = a.file_name().map(|n| n.to_string_lossy());
        name.is_some_and(|n| n.starts_with("oxidemerge-svn-") || n.starts_with("oxidemerge-hg-"))
    };
    export
        .and_then(Path::parent)
        .or_else(|| copy.ancestors().filter(other).last())
}

/// The fields of the file `list` beside the export that `copy` is of, or is in.
pub(super) fn export_notes(copy: &Path, list: &str) -> Vec<String> {
    export_dir(copy)
        .and_then(|dir| std::fs::read(dir.join(list)).ok())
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
pub(crate) fn through_link(base: &Path, rel: &str) -> bool {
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
pub(super) fn export_path_bytes_ok(path: &[u8]) -> bool {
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
        // filter that only looks at Unicode paths, and checkout would still write them. macOS
        // refuses to make such a file, which would end the whole export. Linux makes it, but a
        // folder with such a name in it cannot be listed, which would end the whole compare.
        Err(_) => false,
    }
}

/// Writes folder `rel` (empty for all) of revision `rev` of the repository at `root` into
/// `dest` as a checkout would, with its line endings and filters such as Git LFS, through a
/// separate index so the repository's own index and working copy are left alone. Submodules
/// are filled in from their checked-out repositories when the recorded commit is there, drawing
/// on the same `budget` as the folder itself; one that cannot be is left empty and added to
/// `unexported`, its path after `prefix` (where this repository is in the export). With
/// `changed`, only the files that the working tree has otherwise, or not at all, are written, and
/// those and the new ones are added to it.
fn checkout_into(
    root: &Path,
    rev: &str,
    rel: &str,
    dest: &Path,
    cancel: &AtomicBool,
    budget: &mut ExportBudget,
    (prefix, unexported, mut changed): (&str, &mut Vec<String>, Option<&mut Changed>),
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
    // One listing with the modes, objects and sizes, instead of `ls-files` and then
    // `cat-file --batch-check` for the sizes: every start of Git costs tens of milliseconds on
    // Windows. It lists what `read-tree` below puts in the scratch index.
    let mut ls = vec!["ls-tree", "-r", "-z", "-l", "--full-tree", rev];
    if !rel.is_empty() {
        ls.extend(["--", rel]);
    }
    let (listing, since) = std::thread::scope(|s| {
        let since = changed.is_some();
        let since = since.then(|| s.spawn(|| changed_since(root, rev, rel, cancel)));
        let listing = run_until(with_index(&ls), None, cancel);
        let since = since.map(|since| since.join().expect("Git is only read"));
        (listing, since)
    });
    let (listing, since) = (listing?, since.transpose()?);
    struct Entry {
        /// As Git listed it, so `checkout-index` finds the same name even when it is not UTF-8.
        path_bytes: Vec<u8>,
        /// UTF-8 form when the name is valid; fold keys and the left-out list use this.
        path: Option<String>,
        hash: Vec<u8>,
        mode: Vec<u8>,
        /// The size of the object as stored; none for a submodule.
        size: Option<u64>,
        submodule: bool,
    }
    let mut entries = Vec::new();
    // entries are "mode type object size<TAB>path", the size padded with spaces
    for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let (meta, path) = (&entry[..tab], &entry[tab + 1..]);
        let mut fields = meta.split(|&b| b == b' ').filter(|f| !f.is_empty());
        let mode = fields.next().unwrap_or_default();
        let hash = fields.nth(1).unwrap_or_default();
        let size = fields
            .next()
            .and_then(|s| std::str::from_utf8(s).ok())
            .and_then(|s| s.parse::<u64>().ok());
        // A submodule entry counts towards the budget too, even though its own content is
        // only bounded once it is recursed into below: otherwise a tree of countless submodule
        // entries, each needing only an empty folder here, would not be bounded at all.
        entries.push(Entry {
            path_bytes: path.to_vec(),
            path: std::str::from_utf8(path).ok().map(str::to_owned),
            hash: hash.to_vec(),
            mode: mode.to_vec(),
            size,
            submodule: mode == b"160000",
        });
    }
    // Whether each is to be written, or a submodule to be looked into.
    let wanted: Vec<bool> = (entries.iter())
        .map(|e| match &since {
            Some(since) if !e.submodule => match &e.path {
                Some(path) => since.contains(path),
                None => since.contains(&*String::from_utf8_lossy(&e.path_bytes)),
            },
            _ => true,
        })
        .collect();
    budget.take_files(wanted.iter().filter(|wanted| **wanted).count())?;

    let mut skip = vec![false; entries.len()];
    for (i, e) in entries.iter().enumerate() {
        if !wanted[i] {
            continue;
        }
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
        let apart = wanted.contains(&true) && {
            let paths = entries.iter().filter_map(|e| e.path.as_deref());
            any_fold_together(fold, paths)
        };
        for (i, e) in entries.iter().enumerate().filter(|_| apart) {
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
            // Those that are the same in the working tree are not written, nor compared.
            let mut here = spellings.values().flatten();
            if spellings.len() > 1 && here.any(|&i| wanted[i]) {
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

    if let (Some(changed), Some(since)) = (changed.as_deref_mut(), &since) {
        let submodules = entries.iter().filter(|e| e.submodule);
        let submodules: HashSet<&str> = submodules.filter_map(|e| e.path.as_deref()).collect();
        // A submodule at another commit is looked into below.
        let paths = since.iter().filter(|p| !submodules.contains(p.as_str()));
        changed.paths.extend(paths.map(|p| format!("{prefix}{p}")));
        let same = entries.iter().enumerate();
        let same = same.filter(|(i, _)| !wanted[*i] && !skip[*i]);
        let same = same.map(|(_, e)| match &e.path {
            Some(path) => format!("{prefix}{path}"),
            None => format!("{prefix}{}", String::from_utf8_lossy(&e.path_bytes)),
        });
        changed.unchanged.extend(same);
    }

    let mut blobs = Vec::new();
    // Those that did not change.
    let mut same = Vec::new();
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
            let blob = Blob {
                path: e.path_bytes,
                hash: e.hash,
                mode: e.mode,
                // A size Git did not give is counted as too large, so the export is refused.
                size: e.size.unwrap_or(u64::MAX),
            };
            match wanted[i] {
                true => blobs.push(blob),
                false => same.push(blob),
            }
        }
    }
    let mut indexed = false;
    let mut write = |blobs: Vec<Blob>, budget: &mut ExportBudget| -> Result<()> {
        if blobs.is_empty() {
            return Ok(());
        }
        if !indexed {
            run_until(with_index(&["read-tree", rev]), None, cancel)?;
            indexed = true;
        }
        // The sizes are counted before anything is written to `dest`: a mistaken or huge
        // revision is refused rather than filling the disk.
        let sizes = blobs.iter().map(|b| b.size);
        budget.take_bytes(sizes.fold(0, u64::saturating_add))?;
        let mut files = Vec::new();
        for b in &blobs {
            files.extend_from_slice(&b.path);
            files.push(0);
        }
        // A file of the Git LFS filter is written whole, larger than the pointer counted
        // above: the export is measured again once written (see `export_folder`). Git says
        // which files the filter is for, from every place it reads rules the checkout below
        // uses: the revision's own `.gitattributes`, in any folder above the one exported too
        // (`--cached` reads them from the index of the revision), `.git/info/attributes` and
        // the user's own attributes file. When it cannot say, the export is measured anyway,
        // and every file is checked out by Git. Without the filter set up, the pointers are
        // written as they are and nothing grew, so Git is not asked.
        let lfs = if lfs_set_up(root, cancel) {
            lfs_paths(&with_index, files.clone(), cancel).ok()
        } else {
            Some(HashSet::new())
        };
        budget.lfs |= lfs.as_ref().is_none_or(|paths| !paths.is_empty());
        // Regular files are streamed from one `git cat-file`, written here and kept for the
        // compare that follows (see `export_cache`); symbolic links, LFS files and very large
        // files are left to `checkout-index`, as is everything when the stream fails.
        let (streamed, rest): (Vec<Blob>, Vec<Blob>) = blobs.into_iter().partition(|b| {
            lfs.as_ref()
                .is_some_and(|lfs| b.streamable() && !lfs.contains(&b.path))
        });
        let mut left = Vec::new();
        let streamed_ok = streamed.is_empty()
            || match stream_files(&with_index, dest, &streamed, cancel) {
                Ok(()) => true,
                Err(e) if cancel.load(Ordering::Relaxed) => return Err(e),
                Err(_) => {
                    super::export_cache::forget_under(dest);
                    false
                }
            };
        for b in rest.iter().chain(if streamed_ok {
            [].iter()
        } else {
            streamed.iter()
        }) {
            left.extend_from_slice(&b.path);
            left.push(0);
        }
        if !left.is_empty() {
            let to = format!("--prefix={}/", dest.display());
            let checkout = |skip_lfs: bool| {
                let mut cmd = with_index(&["checkout-index", "--stdin", "-z", "-f", &to]);
                if skip_lfs {
                    // LFS files of old revisions may not have been downloaded: show their
                    // pointers
                    cmd.env("GIT_LFS_SKIP_SMUDGE", "1");
                }
                run_until(cmd, Some(left.clone()), cancel)
            };
            checkout(false).or_else(|e| {
                if cancel.load(Ordering::Relaxed) {
                    Err(e)
                } else {
                    checkout(true)
                }
            })?;
        }
        Ok(())
    };
    let mut links = link_paths(&blobs);
    write(blobs, budget)?;
    // A compare follows a link to what it leads to, which may not have changed itself.
    while !links.is_empty() && !same.is_empty() {
        let led = links.iter().filter_map(|link| link_leads_to(dest, link));
        let led: Vec<String> = led.collect();
        let on_the_way = |b: &Blob| {
            let path = String::from_utf8_lossy(&b.path);
            led.iter().any(|to| leads_through(to, &path))
        };
        let (more, rest): (Vec<Blob>, Vec<Blob>) = same.into_iter().partition(on_the_way);
        same = rest;
        links = link_paths(&more);
        budget.take_files(more.len())?;
        write(more, budget)?;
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
        // One that is not checked out would look empty at every commit, and one that cannot be
        // filled in, such as at a commit never fetched, only in the revision, as if all its files
        // were new: each is listed, to be left out on both sides. Going over the limits or being
        // stopped ends the whole export.
        if !work.join(".git").exists() {
            leave_out(unexported, prefix, &path, true);
        } else {
            let inner = format!("{prefix}{path}/");
            let filled = checkout_into(
                &work,
                &hash,
                "",
                &target,
                cancel,
                budget,
                (&inner, &mut *unexported, changed.as_deref_mut()),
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

/// The paths of the links among `blobs`.
fn link_paths(blobs: &[Blob]) -> Vec<Vec<u8>> {
    let links = blobs.iter().filter(|b| b.mode == b"120000");
    links.map(|b| b.path.clone()).collect()
}

/// Where the link at `path` in the folder `dest` leads, relative to that folder, when it is in it
/// and nothing is there. Not for a link that is written as a file with its text.
fn link_leads_to(dest: &Path, path: &[u8]) -> Option<String> {
    let link = dest.join(std::str::from_utf8(path).ok()?);
    missing_target(dest, &link)
}

/// Where `link` in the folder `dest` leads, relative to that folder with `/` separators, when it is
/// in it and nothing is there.
pub(super) fn missing_target(dest: &Path, link: &Path) -> Option<String> {
    let target = std::fs::read_link(link).ok()?;
    if target.is_absolute() || std::fs::metadata(link).is_ok() {
        return None;
    }
    let at = resolve_under(dest, link.parent()?, &target)?;
    Some(with_slashes(at.strip_prefix(dest).ok()?))
}

/// Whether what a link leads to, `to`, is `path`, or is reached by way of it, or has it inside.
pub(super) fn leads_through(to: &str, path: &str) -> bool {
    let inside = |inner: &str, outer: &str| {
        let rest = inner.strip_prefix(outer);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    to.is_empty() || inside(path, to) || inside(to, path)
}

/// Whether the file system of folder `dest` takes two of `paths`, or of the folders they are in,
/// for the same.
pub(super) fn fold_together<'a>(dest: &Path, paths: impl Iterator<Item = &'a str>) -> bool {
    let fold = super::folder::NameFold {
        case: super::fsutil::ignores_case(dest),
        unicode: super::fsutil::ignores_normalization(dest),
    };
    fold.folds() && any_fold_together(fold, paths)
}

/// Whether two of `paths`, or of the folders they are in, are written differently but are the same
/// to `fold`. Paths of one folder one after the other are looked at quickest.
fn any_fold_together<'a>(
    fold: super::folder::NameFold,
    paths: impl Iterator<Item = &'a str>,
) -> bool {
    let mut seen: HashMap<String, &str> = HashMap::new();
    let mut last = "";
    for path in paths {
        let folder = path.rfind('/').map_or("", |at| &path[..at]);
        let ends = path.match_indices('/').map(|(at, _)| at);
        // The folders of the path before are known.
        let new = ends.filter(|_| folder != last).chain([path.len()]);
        for end in new {
            let spelling = &path[..end];
            if *seen.entry(fold.key(spelling)).or_insert(spelling) != spelling {
                return true;
            }
        }
        last = folder;
    }
    false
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
    // Asked once a run: `git-lfs version` starts Git itself three times, which costs about
    // 150 ms on Windows, and what is on PATH does not change while OxideMerge runs.
    static ON_PATH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON_PATH.get_or_init(|| {
        tool("git-lfs", Path::new("."))
            .arg("version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// `-c` arguments that pin `lfs` to `git-lfs` when that binary is available, and clear every
/// other listed filter driver (and LFS itself when `git-lfs` is missing). `git-lfs` is looked
/// for only when the repository names an `lfs` driver.
fn filter_override_args(names: &[String]) -> Vec<String> {
    let pin_lfs = names.iter().any(|n| n == "lfs") && git_lfs_on_path();
    filter_override_args_with(names, pin_lfs)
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
    // One `git config` for the filter drivers and the LFS settings below, not three: each
    // start of Git costs tens of milliseconds on Windows.
    let all = config_regexp(
        root,
        r"^filter\.|^lfs\.customtransfer\..+\.path$|^lfs\.extension\..+\.(smudge|clean)$",
        cancel,
    )?;
    let (out, lfs_listed) = split_filter_records(&all);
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
    let keys = config_keys(&lfs_listed).map_err(|()| {
        anyhow::anyhow!("a Git LFS setting in this repository cannot be overridden")
    })?;
    for key in keys {
        args.push("-c".into());
        args.push(format!("{key}="));
    }
    Ok(args)
}

/// The records of a null-separated `git config --get-regexp` listing split in two: those of
/// `filter.*` keys, and the rest. Each part is again a null-separated listing.
fn split_filter_records(out: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (mut filters, mut rest) = (Vec::new(), Vec::new());
    for rec in out.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let part = if rec.starts_with(b"filter.") {
            &mut filters
        } else {
            &mut rest
        };
        part.extend_from_slice(rec);
        part.push(0);
    }
    (filters, rest)
}

/// Whether the repository at `root` has the Git LFS filter set up, so that a checkout writes
/// LFS files whole: Git runs it as a long-running `process`, as a `smudge` command, or as
/// either one alone, so both are looked at, with one `git config`.
fn lfs_set_up(root: &Path, cancel: &AtomicBool) -> bool {
    let mut get = command(root);
    get.args([
        "config",
        "--null",
        "--get-regexp",
        r"^filter\.lfs\.(process|smudge)$",
    ]);
    // Each record is "key\nvalue"; a key set to nothing does not count.
    run_until(get, None, cancel).is_ok_and(|out| {
        out.split(|b| *b == 0).any(|rec| {
            rec.splitn(2, |b| *b == b'\n')
                .nth(1)
                .is_some_and(|value| !value.trim_ascii().is_empty())
        })
    })
}

/// A file of a revision to write into an export.
struct Blob {
    /// Slash-separated, as Git listed it.
    path: Vec<u8>,
    hash: Vec<u8>,
    mode: Vec<u8>,
    /// The size of the object as stored, before any filter.
    size: u64,
}

/// The largest file [`stream_files`] writes; larger ones are left to `checkout-index`, which
/// does not hold a file in memory.
const STREAM_MAX: u64 = 64 << 20;

impl Blob {
    /// Whether this is a regular file small enough for [`stream_files`]: not a symbolic link,
    /// which `checkout-index` writes as one where links are possible.
    fn streamable(&self) -> bool {
        (self.mode == b"100644" || self.mode == b"100755") && self.size <= STREAM_MAX
    }
}

/// Which of `files` (paths ending in a zero byte) have the Git LFS filter, as `git check-attr`
/// reads the attributes of the index `with_index` uses.
fn lfs_paths(
    with_index: &dyn Fn(&[&str]) -> Command,
    files: Vec<u8>,
    cancel: &AtomicBool,
) -> Result<HashSet<Vec<u8>>> {
    let cmd = with_index(&["check-attr", "--cached", "-z", "--stdin", "filter"]);
    let out = run_until(cmd, Some(files), cancel)?;
    // Each answer is "path NUL attribute NUL value NUL".
    Ok(out
        .split(|&b| b == 0)
        .collect::<Vec<_>>()
        .chunks(3)
        .filter(|answer| answer.get(2) == Some(&&b"lfs"[..]))
        .map(|answer| answer[0].to_vec())
        .collect())
}

/// A name no object of the repository has, unguessable to it, so the answer `<name> missing`
/// can end each file in a `cat-file --batch` stream (see [`stream_files`]).
fn stream_sentinel() -> String {
    use std::hash::{BuildHasher, Hasher};
    let keys = std::collections::hash_map::RandomState::new();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let part = |n: u64| {
        let mut h = keys.build_hasher();
        h.write_u64(n);
        h.write_u128(now);
        h.write_u32(std::process::id());
        h.finish()
    };
    // 40 hex digits, the length of a SHA-1 name.
    format!("{:016x}{:016x}{:08x}", part(1), part(2), part(3) as u32)
}

/// The output of `git cat-file --batch -Z`, read as far as each mark.
struct BatchReader<R> {
    from: R,
    buf: Vec<u8>,
    at: usize,
}

impl<R: Read> BatchReader<R> {
    /// Reads more of the output; false at its end.
    fn fill(&mut self) -> Result<bool> {
        if self.at > 0 {
            self.buf.drain(..self.at);
            self.at = 0;
        }
        let had = self.buf.len();
        self.buf.resize(had + (256 << 10), 0);
        let n = loop {
            match self.from.read(&mut self.buf[had..]) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                other => break other?,
            }
        };
        self.buf.truncate(had + n);
        Ok(n > 0)
    }

    /// What comes before the next `mark`, which is passed over. Where Git printed the size it
    /// will write, `likely` is that size, and the mark is looked for there first. More than
    /// `max` bytes before the mark is an error.
    fn until(&mut self, mark: &[u8], likely: Option<usize>, max: usize) -> Result<Vec<u8>> {
        let finder = memchr::memmem::Finder::new(mark);
        let mut searched = 0;
        loop {
            let ahead = &self.buf[self.at..];
            let found = likely
                .filter(|&n| ahead.get(n..n + mark.len()) == Some(mark))
                .or_else(|| finder.find(&ahead[searched..]).map(|i| searched + i));
            if let Some(n) = found {
                let got = ahead[..n].to_vec();
                self.at += n + mark.len();
                return Ok(got);
            }
            if ahead.len() > max.saturating_add(mark.len()) {
                bail!("git cat-file printed more than expected");
            }
            searched = ahead.len().saturating_sub(mark.len() - 1);
            if !self.fill()? {
                bail!("git cat-file ended early");
            }
        }
    }
}

/// Writes `blobs` into folder `dest` as `checkout-index` would, from one `git cat-file --batch
/// --filters` of the index `with_index` uses, so line endings and the revision's filters are
/// applied the same way. The files are written by several threads and their bytes kept in
/// [`super::export_cache`], so the compare that follows reads them from memory: on Windows a
/// file opened just after it was written is first scanned by the antivirus.
///
/// With `--filters` Git prints the size of the object before it is filtered, not of what it
/// writes, so each file is followed by a request for a name no object has: Git answers
/// `<name> missing`, which marks where the file ends, whatever bytes it holds.
fn stream_files(
    with_index: &dyn Fn(&[&str]) -> Command,
    dest: &Path,
    blobs: &[Blob],
    cancel: &AtomicBool,
) -> Result<()> {
    let sentinel = stream_sentinel();
    let mut input = Vec::new();
    for b in blobs {
        input.extend_from_slice(&b.hash);
        input.push(b' ');
        input.extend_from_slice(&b.path);
        input.push(0);
        input.extend_from_slice(sentinel.as_bytes());
        input.extend_from_slice(b" -\0");
    }
    let mut cmd = with_index(&["cat-file", "--batch", "-Z", "--filters"]);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("git could not be started")?;
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let stderr = drain(child.stderr.take());
    let stdout = child.stdout.take().context("no output from git cat-file")?;

    // Each folder once, before the files: most of the time goes into creating files, which
    // more threads than processors still speeds up on Windows, where creating one waits on
    // the antivirus.
    let mut folders: Vec<PathBuf> = Vec::new();
    for b in blobs {
        let mut path = dest.to_path_buf();
        let mut parts = b.path.split(|&c| c == b'/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                path.push(path_part(part)?);
            }
        }
        if folders.last() != Some(&path) {
            folders.push(path);
        }
    }
    folders.sort();
    folders.dedup();
    for folder in &folders {
        std::fs::create_dir_all(folder).with_context(|| folder.display().to_string())?;
    }
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 16);
    let failed: std::sync::Mutex<Option<anyhow::Error>> = std::sync::Mutex::new(None);
    let fail = |e: anyhow::Error| {
        let mut slot = failed.lock().unwrap_or_else(|p| p.into_inner());
        slot.get_or_insert(e);
    };
    let (tx, rx) = std::sync::mpsc::sync_channel::<(PathBuf, Vec<u8>, bool)>(threads * 4);
    let rx = std::sync::Mutex::new(rx);
    let read = std::thread::scope(|scope| -> Result<()> {
        // Moved in, so it is dropped however this ends and the writers stop.
        let tx = tx;
        for _ in 0..threads {
            let (rx, fail) = (&rx, &fail);
            scope.spawn(move || loop {
                let next = rx.lock().unwrap_or_else(|p| p.into_inner()).recv();
                let Ok((path, bytes, executable)) = next else {
                    return;
                };
                if let Err(e) = write_exported(dest, &path, bytes, executable) {
                    fail(e.context(path.display().to_string()));
                }
            });
        }
        let mut out = BatchReader {
            from: stdout,
            buf: Vec::new(),
            at: 0,
        };
        let end = format!("\0{sentinel} missing\0").into_bytes();
        for b in blobs {
            if cancel.load(Ordering::Relaxed) {
                bail!("git was stopped");
            }
            if failed.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
                break;
            }
            let header = out.until(b"\0", None, 512)?;
            let mut want = b.hash.clone();
            want.extend_from_slice(b" blob ");
            if !header.starts_with(&want) {
                bail!(
                    "git cat-file: {}",
                    String::from_utf8_lossy(&header).trim_end()
                );
            }
            let size = b.size as usize;
            // A filter may make a file larger: line ends written as CR LF are at most twice
            // as many bytes, another encoding at most four times.
            let bytes = out.until(
                &end,
                Some(size),
                size.saturating_mul(4).saturating_add(4096),
            )?;
            let mut path = dest.to_path_buf();
            for part in b.path.split(|&c| c == b'/') {
                path.push(path_part(part)?);
            }
            if tx.send((path, bytes, b.mode == b"100755")).is_err() {
                break;
            }
        }
        drop(tx);
        Ok(())
    });
    let read = read.and_then(
        |()| match failed.into_inner().unwrap_or_else(|p| p.into_inner()) {
            Some(e) => Err(e),
            None => Ok(()),
        },
    );
    if read.is_err() {
        let _ = child.kill();
    }
    let status = wait(&mut child, "git", cancel)?;
    let stderr = stderr.join().unwrap_or_default();
    read?;
    finish("git", status, Vec::new(), &stderr).map(|_| ())
}

/// One part of a path as Git listed it, for this system.
fn path_part(part: &[u8]) -> Result<&std::ffi::OsStr> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(std::ffi::OsStr::from_bytes(part))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(part)
            .map(std::ffi::OsStr::new)
            .context("the name is not valid UTF-8")
    }
}

/// Writes the new file `path` of an export with `bytes`, as `checkout-index` would (with the
/// executable bit where Git's mode has it), and keeps its bytes for the compare, as part of
/// the export in folder `root`. Its folder is already there.
fn write_exported(root: &Path, path: &Path, bytes: Vec<u8>, executable: bool) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if executable { 0o777 } else { 0o666 });
    }
    #[cfg(not(unix))]
    let _ = executable;
    let mut file = options.open(path)?;
    file.write_all(&bytes)?;
    drop(file);
    let mtime = std::fs::symlink_metadata(path)?.modified()?;
    super::export_cache::insert(root, path.to_path_buf(), bytes.into(), mtime);
    Ok(())
}

/// What Git ignores in folder `path`: the untracked files and folders its ignore rules match,
/// relative to `path` with `/` separators, a folder ending with `/`; and the repository's own
/// `.git`, when `path` is the top of the repository: a folder, or in a linked worktree or a
/// submodule a file naming where the repository is, so both are listed.
pub fn ignored(path: &Path, cancel: &AtomicBool) -> Result<Vec<String>> {
    let (_, rel) = locate(path)?;
    let mut cmd = command_on_disk(path);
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
    // Inspect status ourselves: empty stderr with exit 1 means no common ancestor, but
    // [`run`]/[`finish`] would turn that into the opaque error "git failed".
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = cmd.output().with_context(|| "git could not be started")?;
    if out.status.success() {
        return Ok(Some(String::from_utf8(out.stdout)?.trim().to_string()));
    }
    // Exit 1 with no message: the two commits share no ancestor.
    if out.status.code() == Some(1)
        && out.stdout.iter().all(|b| b.is_ascii_whitespace())
        && out.stderr.iter().all(|b| b.is_ascii_whitespace())
    {
        return Ok(None);
    }
    finish("git", out.status, out.stdout, &out.stderr)?;
    Ok(None)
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
    /// Changed paths that could not be written: submodules, which end with `/`, and names not
    /// valid here.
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
    let (root, rel) = locate_in(path, Some(right))?;
    let filters = filter_overrides(&root, cancel)?;
    let spec = |rest: &mut Vec<String>| {
        if !rel.is_empty() {
            rest.extend(["--".to_string(), rel.clone()]);
        }
    };
    // Raw output gives modes, to leave out submodules; renames are a delete and an add. A
    // submodule at another commit is told even where the settings say to ignore it.
    let mut args: Vec<String> = match left {
        Some(left) => [
            "diff-tree",
            "--ignore-submodules=none",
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
    let present = |m: &str| m != "000000" && !m.is_empty();
    let gitlink = |m: &str| m == "160000";
    #[cfg(not(unix))]
    let symlink = |m: &str| m == "120000";

    struct Pending {
        full: String,
        inner: String,
        left_mode: String,
        right_mode: String,
        left_hash: String,
        right_hash: String,
    }
    let mut pending = Vec::new();
    // Skipped paths that still appear in the right-hand tree (gitlinks, bad names, folds).
    // Left-only skips are not in that listing and must not shrink `unchanged_omitted`.
    let mut skipped_right = 0usize;
    for (modes, hashes, path_bytes) in parse_tree_listing(&out, left.is_some()) {
        let (left_mode, right_mode) = modes;
        let (left_hash, right_hash) = hashes;
        let Some(full) = std::str::from_utf8(&path_bytes).ok() else {
            let full = String::from_utf8_lossy(&path_bytes);
            export.skipped.push(inside(&rel, &full));
            if present(&right_mode) {
                skipped_right += 1;
            }
            continue;
        };
        let Some(inner) = full.strip_prefix(&prefix) else {
            continue;
        };
        if !export_path_bytes_ok(inner.as_bytes()) {
            export.skipped.push(inner.to_string());
            if present(&right_mode) {
                skipped_right += 1;
            }
            continue;
        }
        pending.push(Pending {
            full: full.to_string(),
            inner: inner.to_string(),
            left_mode,
            right_mode,
            left_hash,
            right_hash,
        });
    }

    // Where the volume folds names, two changed paths that become one entry would overwrite
    // each other; leave every involved path out, as [`checkout_into`] does for a full export.
    let fold = super::folder::NameFold {
        case: super::fsutil::ignores_case(dests[0]),
        unicode: super::fsutil::ignores_normalization(dests[0]),
    };
    let mut skip_fold = vec![false; pending.len()];
    if fold.folds() {
        let mut claims: HashMap<String, HashMap<String, HashSet<usize>>> = HashMap::new();
        for (i, e) in pending.iter().enumerate() {
            let parts: Vec<&str> = e.inner.split('/').filter(|p| !p.is_empty()).collect();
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
            skip_fold[i] = true;
        }
    }

    let mut left_paths = Vec::new();
    let mut right_paths = Vec::new();
    for (i, entry) in pending.into_iter().enumerate() {
        if skip_fold[i] {
            export.skipped.push(entry.inner);
            if present(&entry.right_mode) {
                skipped_right += 1;
            }
            continue;
        }
        // A submodule on one side must not drop a regular file on the other.
        let left_link = gitlink(&entry.left_mode);
        let right_link = gitlink(&entry.right_mode);
        if left_link || right_link {
            export.skipped.push(format!("{}/", entry.inner));
            if right_link && present(&entry.right_mode) {
                skipped_right += 1;
            }
        }
        // `in_*` may be cleared when a symlink cannot be written on this platform.
        #[allow(unused_mut)]
        let mut changed = ChangedPath {
            rel: entry.inner.clone(),
            in_left: left.is_some() && present(&entry.left_mode) && !left_link,
            in_right: present(&entry.right_mode) && !right_link,
        };
        if !changed.in_left && !changed.in_right {
            continue;
        }
        // Refuse before writing, as [`export_index`] / [`export_worktree_as`] do.
        if export.changed.len() >= MAX_EXPORT_FILES {
            bail!("too many changed files");
        }
        #[cfg(not(unix))]
        {
            if changed.in_left && symlink(&entry.left_mode) {
                changed.in_left = false;
                if !export.skipped.iter().any(|s| s == &entry.inner) {
                    export.skipped.push(entry.inner.clone());
                }
            }
            if changed.in_right && symlink(&entry.right_mode) {
                changed.in_right = false;
                skipped_right += 1;
                if !export.skipped.iter().any(|s| s == &entry.inner) {
                    export.skipped.push(entry.inner.clone());
                }
            }
        }
        if changed.in_left {
            left_paths.push((entry.full.clone(), entry.left_hash));
        }
        if changed.in_right {
            right_paths.push((entry.full, entry.right_hash));
        }
        if changed.in_left || changed.in_right {
            export.changed.push(changed);
        }
    }
    // One checkout per side, not two `git cat-file`s per changed path.
    let mut budget: u64 = 0;
    if let Some(rev) = left {
        checkout_rev_paths(
            &root,
            rev,
            RevCheckout {
                dest: dests[0],
                rel: &rel,
                paths: &left_paths,
                filters: &filters,
            },
            cancel,
            &mut budget,
        )?;
    }
    checkout_rev_paths(
        &root,
        right,
        RevCheckout {
            dest: dests[1],
            rel: &rel,
            paths: &right_paths,
            filters: &filters,
        },
        cancel,
        &mut budget,
    )?;
    // Unchanged targets of changed symlinks are filled in so the folder compare can read
    // the link, as a full revision export does. The same relative path is then written on
    // the other side when that revision has it, so an unchanged target is not left-only.
    if let Some(rev) = left {
        fill_symlink_targets(&root, rev, dests[0], &rel, &filters, cancel)?;
    }
    fill_symlink_targets(&root, right, dests[1], &rel, &filters, cancel)?;
    mirror_export_paths(&root, left, right, dests, &rel, &filters, cancel)?;
    // Absolute or `..`-escaping symlinks would otherwise be opened as if they were part of
    // the revision. Unchanged targets of the links that remain were filled in above. A link
    // whose target is still missing is not in the revision either, and leaving it makes the
    // folder compare fail, the same as a full, INDEX, or WORKTREE capture.
    for (side, dest) in dests.iter().enumerate() {
        if !dest.exists() {
            continue;
        }
        let mut gone = drop_escaping_symlinks(dest)?;
        gone.extend(drop_dangling_symlinks(dest)?);
        for gone in gone {
            let shown = with_slashes(&gone);
            if let Some(c) = export.changed.iter_mut().find(|c| c.rel == shown) {
                if side == 0 {
                    c.in_left = false;
                } else {
                    c.in_right = false;
                    skipped_right += 1;
                }
            }
            if !export.skipped.iter().any(|s| s == &shown) {
                export.skipped.push(shown);
            }
        }
    }
    export.changed.retain(|c| c.in_left || c.in_right);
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
    export.unchanged_omitted = total.saturating_sub(changed_right + skipped_right);
    Ok(export)
}

/// Writes the symlink at `rev:rel` to `dest` as a real link (not its target as a file).
#[cfg(unix)]
fn save_symlink_rel(
    root: &Path,
    rev: &str,
    rel: &str,
    dest: &Path,
    cancel: &AtomicBool,
) -> Result<()> {
    let object = format!("{rev}:{rel}");
    let mut cmd = command(root);
    cmd.args(["cat-file", "-p", &object]);
    let target = run_cancellable(cmd, cancel)?;
    let target = String::from_utf8(target).context("symlink target")?;
    std::os::unix::fs::symlink(target.trim_end_matches('\0'), dest)
        .with_context(|| dest.display().to_string())?;
    Ok(())
}

/// Whether `link`'s target leaves `root` by an absolute path or a `..` that climbs out.
/// A relative target that merely does not exist yet (unchanged file omitted) does not escape.
fn symlink_target_escapes(root: &Path, link: &Path) -> bool {
    let Ok(target) = std::fs::read_link(link) else {
        return true;
    };
    if target.is_absolute() {
        return true;
    }
    let mut at = link.parent().unwrap_or(link).to_path_buf();
    for c in target.components() {
        match c {
            Component::ParentDir => {
                if !at.pop() || !at.starts_with(root) {
                    return true;
                }
            }
            Component::Normal(name) => at.push(name),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return true,
        }
    }
    !at.starts_with(root)
}

/// Writes unchanged files that changed-scope symlinks point at, so those links are not
/// left dangling for the folder compare.
fn fill_symlink_targets(
    root: &Path,
    rev: &str,
    dest: &Path,
    prefix: &str,
    filters: &[String],
    cancel: &AtomicBool,
) -> Result<()> {
    if !dest.is_dir() {
        return Ok(());
    }
    for _ in 0..MAX_EXPORT_FILES {
        let mut missing = Vec::new();
        let mut dirs = vec![dest.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir)? {
                let path = entry?.path();
                let md = std::fs::symlink_metadata(&path)?;
                if md.file_type().is_symlink() {
                    let Ok(target) = std::fs::read_link(&path) else {
                        continue;
                    };
                    if target.is_absolute() {
                        continue;
                    }
                    let Some(resolved) =
                        resolve_under(dest, path.parent().unwrap_or(dest), &target)
                    else {
                        continue;
                    };
                    if std::fs::symlink_metadata(&resolved).is_ok() {
                        continue;
                    }
                    let Ok(rel) = resolved.strip_prefix(dest) else {
                        continue;
                    };
                    missing.push(rel.to_path_buf());
                } else if md.is_dir() {
                    dirs.push(path);
                }
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        let mut wrote = false;
        for rel in missing {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                bail!("stopped");
            }
            let inner = with_slashes(&rel);
            let full = if prefix.is_empty() {
                inner.clone()
            } else {
                format!("{prefix}/{inner}")
            };
            let Some(mode) = tree_mode(root, rev, &full, cancel)? else {
                continue;
            };
            let out = dest.join(&rel);
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            write_tree_path(root, rev, &full, &mode, &out, filters, cancel)?;
            wrote = std::fs::symlink_metadata(&out).is_ok();
        }
        if !wrote {
            return Ok(());
        }
    }
    Ok(())
}

/// Resolves a relative symlink target under `root`, including `..` that stays inside it.
fn resolve_under(root: &Path, parent: &Path, target: &Path) -> Option<PathBuf> {
    let mut at = parent.to_path_buf();
    for c in target.components() {
        match c {
            std::path::Component::ParentDir => {
                if !at.pop() || !at.starts_with(root) {
                    return None;
                }
            }
            std::path::Component::Normal(name) => at.push(name),
            std::path::Component::CurDir => {}
            std::path::Component::RootDir | std::path::Component::Prefix(_) => return None,
        }
    }
    at.starts_with(root).then_some(at)
}

/// Writes onto each changed-scope side any path the other side filled in, when that
/// revision has the path, so an unchanged symlink target is not reported as one-sided.
fn mirror_export_paths(
    root: &Path,
    left: Option<&str>,
    right: &str,
    dests: [&Path; 2],
    prefix: &str,
    filters: &[String],
    cancel: &AtomicBool,
) -> Result<()> {
    if !dests[0].is_dir() || !dests[1].is_dir() {
        return Ok(());
    }
    let mut paths = std::collections::BTreeSet::new();
    for dest in dests {
        collect_export_paths(dest, dest, &mut paths)?;
    }
    for rel in paths {
        for (side, rev) in [(0, left), (1, Some(right))] {
            let Some(rev) = rev else { continue };
            let out = dests[side].join(&rel);
            if std::fs::symlink_metadata(&out).is_ok() {
                continue;
            }
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                bail!("stopped");
            }
            let inner = with_slashes(&rel);
            let full = if prefix.is_empty() {
                inner
            } else {
                format!("{prefix}/{inner}")
            };
            let Some(mode) = tree_mode(root, rev, &full, cancel)? else {
                continue;
            };
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            write_tree_path(root, rev, &full, &mode, &out, filters, cancel)?;
        }
    }
    Ok(())
}

fn collect_export_paths(
    root: &Path,
    dir: &Path,
    out: &mut std::collections::BTreeSet<PathBuf>,
) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let md = std::fs::symlink_metadata(&path)?;
        if md.is_dir() && !md.file_type().is_symlink() {
            collect_export_paths(root, &path, out)?;
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.insert(rel.to_path_buf());
        }
    }
    Ok(())
}

fn write_tree_path(
    root: &Path,
    rev: &str,
    full: &str,
    mode: &str,
    dest: &Path,
    filters: &[String],
    cancel: &AtomicBool,
) -> Result<()> {
    if mode == "120000" {
        #[cfg(unix)]
        save_symlink_rel(root, rev, full, dest, cancel)?;
        Ok(())
    } else if mode == "040000" || mode == "160000" {
        Ok(())
    } else {
        save_rel_with(root, rev, full, dest, filters, cancel)
    }
}

/// Mode of `path` in `rev`, if that tree has it.
fn tree_mode(root: &Path, rev: &str, path: &str, cancel: &AtomicBool) -> Result<Option<String>> {
    let mut cmd = command(root);
    cmd.args(["ls-tree", "-z", "--end-of-options", rev, "--", path]);
    let out = run_cancellable(cmd, cancel)?;
    let Some(entry) = out.split(|&b| b == 0).find(|e| !e.is_empty()) else {
        return Ok(None);
    };
    let mode = entry
        .split(|&b| b == b' ')
        .next()
        .and_then(|m| std::str::from_utf8(m).ok())
        .unwrap_or("");
    Ok((!mode.is_empty()).then(|| mode.to_string()))
}

/// Removes symlinks under `root` whose targets are missing. Returns each removed path
/// relative to `root`.
fn drop_dangling_symlinks(root: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = vec![root.to_path_buf()];
    let mut removed = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            let md = std::fs::symlink_metadata(&path)?;
            if md.file_type().is_symlink() {
                if std::fs::metadata(&path).is_err() {
                    std::fs::remove_file(&path)
                        .or_else(|_| std::fs::remove_dir(&path))
                        .with_context(|| path.display().to_string())?;
                    if let Ok(rel) = path.strip_prefix(root) {
                        removed.push(rel.to_path_buf());
                    }
                }
            } else if md.is_dir() {
                dirs.push(path);
            }
        }
    }
    Ok(removed)
}

/// Removes symlinks under `root` whose targets escape it. Relative links to missing
/// (omitted) paths are kept. Returns each removed path relative to `root`.
fn drop_escaping_symlinks(root: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = vec![root.to_path_buf()];
    let mut removed = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            let md = std::fs::symlink_metadata(&path)?;
            if md.file_type().is_symlink() {
                if symlink_target_escapes(root, &path) {
                    std::fs::remove_file(&path)
                        .or_else(|_| std::fs::remove_dir(&path))
                        .with_context(|| path.display().to_string())?;
                    if let Ok(rel) = path.strip_prefix(root) {
                        removed.push(rel.to_path_buf());
                    }
                }
            } else if md.is_dir() {
                dirs.push(path);
            }
        }
    }
    Ok(removed)
}

/// One side of a changed-files export: the folder copy, the compared path inside the
/// repository, the blobs to write, and the filters [`checkout_into`] would use.
struct RevCheckout<'a> {
    dest: &'a Path,
    rel: &'a str,
    paths: &'a [(String, String)],
    filters: &'a [String],
}

/// Writes `checkout.paths` (repository-relative, with blob hashes) of `rev` into the folder
/// copy `checkout.dest`. One `read-tree` and one `checkout-index` for the side, with the same
/// filters and LFS fallback as [`checkout_into`].
fn checkout_rev_paths(
    root: &Path,
    rev: &str,
    checkout: RevCheckout<'_>,
    cancel: &AtomicBool,
    budget: &mut u64,
) -> Result<()> {
    let RevCheckout {
        dest,
        rel,
        paths,
        filters,
    } = checkout;
    if paths.is_empty() {
        return Ok(());
    }
    if cancel.load(Ordering::Relaxed) {
        bail!("stopped");
    }
    let scratch = tempfile::tempdir()?;
    let index = scratch.path().join("index");
    let with_index = |args: &[&str]| {
        let mut cmd = command(root);
        cmd.env("GIT_INDEX_FILE", &index)
            .arg("-c")
            .arg("core.protectNTFS=false")
            .args(filters)
            .arg("--literal-pathspecs")
            .args(args);
        cmd
    };
    run_until(with_index(&["read-tree", rev]), None, cancel)?;
    let mut hashes = Vec::new();
    let mut files = Vec::new();
    for (path, hash) in paths {
        hashes.extend_from_slice(hash.as_bytes());
        hashes.push(b'\n');
        files.extend_from_slice(path.as_bytes());
        files.push(0);
    }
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
    if budget.saturating_add(total) > MAX_EXPORT_BYTES {
        bail!(
            "stopped after {} GB; export a smaller revision or folder",
            MAX_EXPORT_BYTES >> 30
        );
    }
    // Index paths are repository-relative and `dest` is the compared folder itself.
    // Checking a nested `rel` (`src/lib`) out with `--prefix=dest/` would write
    // `dest/src/lib/...`. Stage the checkout, then move each entry to `dest/<path in rel>`.
    let stage = if rel.is_empty() {
        None
    } else {
        Some(tempfile::tempdir()?)
    };
    let prefix_root = stage.as_ref().map_or(dest, |t| t.path());
    let to = format!("--prefix={}/", prefix_root.display());
    let checkout = |skip_lfs: bool| {
        let mut cmd = with_index(&["checkout-index", "--stdin", "-z", "-f", &to]);
        if skip_lfs {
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
    if let Some(stage) = &stage {
        let from = stage.path().join(rel);
        if std::fs::symlink_metadata(&from).is_ok() {
            for entry in std::fs::read_dir(&from)? {
                let entry = entry?;
                let to = dest.join(entry.file_name());
                std::fs::rename(entry.path(), &to).with_context(|| to.display().to_string())?;
            }
        }
    }
    // LFS (and other filters) may write more than the pointer size counted above.
    for (path, _) in paths {
        let inner = if rel.is_empty() {
            path.as_str()
        } else {
            path.strip_prefix(rel)
                .and_then(|p| p.strip_prefix('/'))
                .unwrap_or(path)
        };
        let at = dest.join(inner);
        *budget = budget.saturating_add(std::fs::symlink_metadata(&at).map_or(0, |m| m.len()));
        if *budget > MAX_EXPORT_BYTES {
            bail!(
                "stopped after {} GB; export a smaller revision or folder",
                MAX_EXPORT_BYTES >> 30
            );
        }
    }
    Ok(())
}

/// Left and right modes, left and right blob hashes, and the path as git listed it.
type TreeEntry = ((String, String), (String, String), Vec<u8>);

/// Each entry of `git diff-tree -r -z --raw` (`diff`) or `git ls-tree -r -z` output: the
/// modes and blob hashes on the left and right, and the path. An `ls-tree` entry is on the
/// right only.
fn parse_tree_listing(out: &[u8], diff: bool) -> Vec<TreeEntry> {
    let mut entries = Vec::new();
    let mut fields = out.split(|b| *b == 0);
    while let Some(head) = fields.next() {
        if head.is_empty() {
            continue;
        }
        if diff {
            // ":100644 100644 <sha> <sha> M" then the path (raw bytes, may not be UTF-8)
            let head = String::from_utf8_lossy(head);
            let mut parts = head.trim_start_matches(':').split(' ');
            let (Some(l), Some(r)) = (parts.next(), parts.next()) else {
                continue;
            };
            let left_hash = parts.next().unwrap_or("").to_string();
            let right_hash = parts.next().unwrap_or("").to_string();
            let Some(path) = fields.next() else { break };
            entries.push((
                (l.to_string(), r.to_string()),
                (left_hash, right_hash),
                path.to_vec(),
            ));
        } else {
            // "<mode> <type> <sha>\t<path>" — keep the path as git listed it
            let Some(tab) = head.iter().position(|&b| b == b'\t') else {
                continue;
            };
            let meta = String::from_utf8_lossy(&head[..tab]);
            let mut parts = meta.split(' ');
            let mode = parts.next().unwrap_or_default();
            let _kind = parts.next();
            let hash = parts.next().unwrap_or("").to_string();
            entries.push((
                ("000000".to_string(), mode.to_string()),
                (String::new(), hash),
                head[tab + 1..].to_vec(),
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
        assert!(!export_path_bytes_ok(b"dir/b\xffd.txt"));
        if cfg!(windows) {
            assert!(!export_path_bytes_ok(b"CON"));
            assert!(!export_path_bytes_ok(b"CON/\xFF"));
            assert!(!export_path_bytes_ok(b"dir/file."));
            assert!(!export_path_bytes_ok(b"dir/file. "));
        } else {
            assert!(export_path_bytes_ok(b"CON"));
        }
        assert!(!export_path_bytes_ok(b"\xFF"));
        assert!(!export_path_bytes_ok(b"CON/\xFF/../x"));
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
            ("", &mut Vec::new(), None),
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
            ("", &mut Vec::new(), None),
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
            ("", &mut Vec::new(), None),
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
            ("", &mut Vec::new(), None),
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
            ("", &mut Vec::new(), None),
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

    /// Names that end with a carriage return, as that of the file with the picture of a folder on
    /// macOS does, or have a line end or quotes in them, are read like others. One that cannot be
    /// read does not keep the others from it.
    #[cfg(unix)]
    #[test]
    fn files_and_links_with_odd_names_are_known_to_be_as_they_were() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        if git(repo, &["init", "-q"]).is_err() {
            return;
        }
        let names = [
            "Icon\r",
            "\"quoted\"",
            "a\nb \\",
            "last ",
            "secret",
            "edited",
        ];
        for name in names {
            std::fs::write(repo.join(name), format!("content of {name}\n")).unwrap();
        }
        symlink("to\r", repo.join("link\r")).unwrap();
        git(repo, &["add", "-A"]).unwrap();
        let cancel = AtomicBool::new(false);
        let mut cmd = command(repo);
        cmd.args(["ls-files", "--stage", "-z"]);
        let entries = tree_entries(&run_cancellable(cmd, &cancel).unwrap());
        assert_eq!(entries.len(), 7);
        std::fs::write(repo.join("edited"), "other\n").unwrap();
        let secret = repo.join("secret");
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o0)).unwrap();
        let root_reads_all = std::fs::read(&secret).is_ok();
        let mut same: Vec<String> = on_disk(repo, &entries, &cancel)
            .unwrap()
            .into_iter()
            .collect();
        same.sort();
        let mut expected = vec!["\"quoted\"", "Icon\r", "a\nb \\", "last ", "link\r"];
        if root_reads_all {
            expected.push("secret");
        }
        assert_eq!(same, expected);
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
            ("", &mut Vec::new(), None),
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
                ("", unexported, None),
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

        // The same collision under `--revision-scope changed` must not overwrite either.
        let left = tempfile::tempdir().unwrap();
        let right = tempfile::tempdir().unwrap();
        let export =
            export_changed(repo, None, "HEAD", [left.path(), right.path()], &never).unwrap();
        assert!(
            !left.path().join("Makefile").exists() && !left.path().join("makefile").exists(),
            "changed export must not write colliding names"
        );
        assert!(!right.path().join("Makefile").exists() && !right.path().join("makefile").exists());
        assert!(
            export
                .skipped
                .iter()
                .any(|p| p.eq_ignore_ascii_case("Makefile")),
            "{:?}",
            export.skipped
        );
    }

    #[cfg(unix)]
    #[test]
    fn export_changed_writes_symlinks_not_their_targets() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "secret\n").unwrap();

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
        std::os::unix::fs::symlink("a.txt", repo.join("rel.txt")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), repo.join("escape.txt"))
            .unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);

        let left = tempfile::tempdir().unwrap();
        let right = tempfile::tempdir().unwrap();
        let export =
            export_changed(repo, None, "HEAD", [left.path(), right.path()], &never).unwrap();
        let link = right.path().join("rel.txt");
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "relative symlink must stay a link"
        );
        assert_eq!(std::fs::read_link(&link).unwrap(), PathBuf::from("a.txt"));
        assert!(
            !right.path().join("escape.txt").exists(),
            "escaping link must be dropped"
        );
        assert!(
            export.skipped.iter().any(|p| p == "escape.txt"),
            "{:?}",
            export.skipped
        );
    }

    /// A changed relative symlink whose unchanged target was omitted must stay, not be
    /// dropped as if it escaped the export tree.
    #[cfg(unix)]
    #[test]
    fn export_changed_keeps_a_relative_symlink_to_an_unchanged_file() {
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
        std::fs::write(repo.join("keep.txt"), "same\n").unwrap();
        std::fs::write(repo.join("other.txt"), "x\n").unwrap();
        std::os::unix::fs::symlink("keep.txt", repo.join("link.txt")).unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        let left_id = String::from_utf8_lossy(&run(&["rev-parse", "HEAD"]))
            .trim()
            .to_string();
        std::fs::remove_file(repo.join("link.txt")).unwrap();
        std::os::unix::fs::symlink("other.txt", repo.join("link.txt")).unwrap();
        run(&["add", "link.txt"]);
        run(&["commit", "-q", "-m", "retarget"]);
        let left = tempfile::tempdir().unwrap();
        let right = tempfile::tempdir().unwrap();
        let export = export_changed(
            repo,
            Some(&left_id),
            "HEAD",
            [left.path(), right.path()],
            &never,
        )
        .unwrap();
        assert!(
            export.changed.iter().any(|c| c.rel == "link.txt"),
            "{:?}",
            export.changed
        );
        let link = right.path().join("link.txt");
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "changed relative link must not be dropped"
        );
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            PathBuf::from("other.txt")
        );
        // The unchanged target is filled in so the folder compare can read the link.
        assert_eq!(
            std::fs::read_to_string(right.path().join("other.txt")).unwrap(),
            "x\n"
        );
    }

    /// A changed symlink whose target is not in the revision is left out, as a full export
    /// leaves it out, so the folder compare does not fail on it.
    #[cfg(unix)]
    #[test]
    fn export_changed_drops_a_symlink_whose_target_is_missing() {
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
        std::fs::write(repo.join("keep.txt"), "same\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        let left_id = String::from_utf8_lossy(&run(&["rev-parse", "HEAD"]))
            .trim()
            .to_string();
        std::os::unix::fs::symlink("missing.txt", repo.join("dangling.txt")).unwrap();
        run(&["add", "dangling.txt"]);
        run(&["commit", "-q", "-m", "dangling"]);
        let left = tempfile::tempdir().unwrap();
        let right = tempfile::tempdir().unwrap();
        let export = export_changed(
            repo,
            Some(&left_id),
            "HEAD",
            [left.path(), right.path()],
            &never,
        )
        .unwrap();
        assert!(
            std::fs::symlink_metadata(right.path().join("dangling.txt")).is_err(),
            "dangling link must be dropped"
        );
        assert!(
            export.skipped.iter().any(|p| p == "dangling.txt"),
            "{:?}",
            export.skipped
        );
        assert!(
            !export.changed.iter().any(|c| c.rel == "dangling.txt"),
            "{:?}",
            export.changed
        );
    }

    /// A nested folder's copy is named after the last component (`lib`), not `src/lib`.
    #[test]
    fn export_changed_writes_a_nested_folder_into_the_copy() {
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
        // An export is written as git checks it out: as committed here, rather than with the
        // line endings a `core.autocrlf` of the machine's own settings gives it.
        run(&["config", "core.autocrlf", "false"]);
        std::fs::create_dir_all(repo.join("src/lib")).unwrap();
        std::fs::write(repo.join("src/lib/x.txt"), "one\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        let left_id = String::from_utf8_lossy(&run(&["rev-parse", "HEAD"]))
            .trim()
            .to_string();
        std::fs::write(repo.join("src/lib/x.txt"), "two\n").unwrap();
        run(&["commit", "-q", "-am", "second"]);
        let left = tempfile::tempdir().unwrap();
        let right = tempfile::tempdir().unwrap();
        let left_copy = left.path().join("lib");
        let right_copy = right.path().join("lib");
        std::fs::create_dir(&left_copy).unwrap();
        std::fs::create_dir(&right_copy).unwrap();
        let export = export_changed(
            &repo.join("src/lib"),
            Some(&left_id),
            "HEAD",
            [&left_copy, &right_copy],
            &never,
        )
        .unwrap();
        assert!(
            export.changed.iter().any(|c| c.rel == "x.txt"),
            "{:?}",
            export.changed
        );
        assert_eq!(
            std::fs::read_to_string(left_copy.join("x.txt")).unwrap(),
            "one\n"
        );
        assert_eq!(
            std::fs::read_to_string(right_copy.join("x.txt")).unwrap(),
            "two\n"
        );
        assert!(
            !left.path().join("src").exists() && !right.path().join("src").exists(),
            "index paths must not keep the repository prefix"
        );
    }

    #[cfg(unix)]
    #[test]
    fn index_and_worktree_exports_keep_relative_symlinks() {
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
        std::os::unix::fs::symlink("a.txt", repo.join("link.txt")).unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);

        // A single-file capture writes the link text as a regular file (no target beside it).
        let out = tempfile::tempdir().unwrap();
        let index = export_index(&repo.join("link.txt"), out.path(), &never).unwrap();
        assert!(
            !index.missing,
            "indexed symlink must not become an empty placeholder"
        );
        assert!(std::fs::symlink_metadata(&index.copy)
            .unwrap()
            .file_type()
            .is_file());
        assert_eq!(std::fs::read_to_string(&index.copy).unwrap(), "a.txt");

        let out = tempfile::tempdir().unwrap();
        let work = export_worktree_as(&repo.join("link.txt"), out.path(), false, &never).unwrap();
        assert!(!work.missing);
        assert!(std::fs::symlink_metadata(&work.copy)
            .unwrap()
            .file_type()
            .is_file());
        assert_eq!(std::fs::read_to_string(&work.copy).unwrap(), "a.txt");

        // A folder capture keeps the real symlink.
        let out = tempfile::tempdir().unwrap();
        let folder = export_index(repo, out.path(), &never).unwrap();
        let link = folder.copy.join("link.txt");
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_link(&link).unwrap(), PathBuf::from("a.txt"));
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

    /// An unmerged index entry has no stage 0. INDEX compare still has to open the file.
    #[test]
    fn index_export_keeps_an_unmerged_path() {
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
        // An export is written as git checks it out: as committed here, rather than with the
        // line endings a `core.autocrlf` of the machine's own settings gives it.
        run(&["config", "core.autocrlf", "false"]);
        run(&["config", "init.defaultBranch", "main"]);
        std::fs::write(repo.join("f.txt"), "base\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "first"]);
        run(&["checkout", "-q", "-b", "topic"]);
        std::fs::write(repo.join("f.txt"), "theirs\n").unwrap();
        run(&["commit", "-q", "-am", "topic"]);
        run(&["checkout", "-q", "-"]);
        std::fs::write(repo.join("f.txt"), "ours\n").unwrap();
        run(&["commit", "-q", "-am", "ours"]);
        let _ = git(repo, &["merge", "topic"]);
        let unmerged = String::from_utf8_lossy(&run(&["ls-files", "-u", "f.txt"])).into_owned();
        assert!(!unmerged.trim().is_empty(), "expected a merge conflict");

        let out = tempfile::tempdir().unwrap();
        let file = export_index(&repo.join("f.txt"), out.path(), &never).unwrap();
        assert!(!file.missing, "conflicted index file must not be absent");
        assert!(
            !file.skipped.iter().any(|p| p == "f.txt"),
            "{:?}",
            file.skipped
        );
        let text = std::fs::read_to_string(&file.copy).unwrap();
        assert_eq!(text, "ours\n", "{text}");
        std::fs::write(repo.join("f.txt"), "resolved-in-worktree\n").unwrap();
        let out = tempfile::tempdir().unwrap();
        let edited = export_index(&repo.join("f.txt"), out.path(), &never).unwrap();
        assert_eq!(
            std::fs::read_to_string(&edited.copy).unwrap(),
            "ours\n",
            "an unstaged worktree edit must not become the INDEX capture"
        );

        let out = tempfile::tempdir().unwrap();
        let folder = export_index(repo, out.path(), &never).unwrap();
        assert!(folder.copy.join("f.txt").is_file());
        assert!(
            !folder.skipped.iter().any(|p| p == "f.txt"),
            "{:?}",
            folder.skipped
        );

        // Working tree gone: fall back to the ours stage.
        std::fs::remove_file(repo.join("f.txt")).unwrap();
        let out = tempfile::tempdir().unwrap();
        let fallback = export_index(&repo.join("f.txt"), out.path(), &never).unwrap();
        assert!(!fallback.missing);
        assert_eq!(std::fs::read_to_string(&fallback.copy).unwrap(), "ours\n");
    }
}

/// What [`export_index`] or [`export_worktree_as`] wrote.
#[derive(Debug, Default)]
pub struct StateExport {
    /// The copy of the path asked for.
    pub copy: PathBuf,
    /// Paths left out: submodules, names not valid here, links, and unmerged entries the
    /// working tree no longer has and no stage can supply.
    pub skipped: Vec<String>,
    /// Working tree: files Git does not track (and does not ignore), copied too.
    pub untracked: usize,
    /// The file asked for is not there (deleted from the index, or from the working tree):
    /// `copy` is an empty file standing for it.
    pub missing: bool,
}

/// `full`, a path from the top folder of the repository, from the folder `rel` in it.
fn inside(rel: &str, full: &str) -> String {
    let inner = full.strip_prefix(rel).and_then(|p| p.strip_prefix('/'));
    inner
        .filter(|_| !rel.is_empty())
        .unwrap_or(full)
        .to_string()
}

/// A state of a folder in Git.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State<'a> {
    Commit(&'a str),
    Index,
    Worktree,
}

/// Paths named at most in one call of Git, as a command line has a limit.
const MAX_PATHSPECS: usize = 100;

/// The commit that `state` of the repository at `root` has for the submodule at `path`; for the
/// working tree, that of the submodule. None where there is no submodule.
fn submodule_state(
    root: &Path,
    path: &str,
    state: State,
    cancel: &AtomicBool,
) -> Result<Option<Option<String>>> {
    // `<mode> commit <id>\t<path>` of a commit, `<mode> <id> <stage>\t<path>` of the index.
    let (entries, id_at) = match state {
        // A folder of ordinary files can have a repository of its own as well.
        State::Worktree => {
            let known = submodule_state(root, path, State::Index, cancel)?;
            return Ok(known.map(|_| None));
        }
        State::Index => (listed_files(root, path, &["--stage"], cancel)?, 1),
        State::Commit(commit) => {
            let mut cmd = command(root);
            cmd.args(["--literal-pathspecs", "ls-tree", "-z", "--full-tree"]);
            cmd.args(["--end-of-options", check_rev(commit)?, "--", path]);
            let out = run_cancellable(cmd, cancel)?;
            (out.split(|&b| b == 0).map(<[u8]>::to_vec).collect(), 2)
        }
    };
    let id = entries.iter().find_map(|entry| {
        let entry = String::from_utf8_lossy(entry);
        let (about, at) = entry.split_once('\t')?;
        let mut fields = about.split(' ');
        let link = at == path && fields.next() == Some("160000");
        link.then(|| fields.nth(id_at - 1).map(str::to_owned))?
    });
    Ok(id.map(Some))
}

/// Those of `among`, paths relative to folder `path` that a capture left out, which are not the
/// same in the two states: a submodule at another commit, say. What is in a submodule is looked up
/// in the repository of that one.
pub fn differing(
    path: &Path,
    states: [State; 2],
    among: &[String],
    cancel: &AtomicBool,
) -> Result<Vec<String>> {
    if among.is_empty() || states[0] == states[1] {
        return Ok(Vec::new());
    }
    let (root, rel) = locate(path)?;
    let mut own = Vec::new();
    // By submodule, what the two states have for it, and what was left out in it.
    type Submodule<'a> = ([Option<Option<String>>; 2], Vec<(&'a String, String)>);
    let mut submodules: BTreeMap<String, Submodule> = BTreeMap::new();
    for name in among {
        let full = match rel.is_empty() {
            true => name.clone(),
            false => format!("{rel}/{name}"),
        };
        let bare = full.trim_end_matches('/');
        let mut above = bare.match_indices('/').map(|(at, _)| &bare[..at]);
        let submodule = above
            .find(|above| root.join(above).join(".git").exists() && !through_link(&root, above));
        let Some(sub) = submodule else {
            own.push(name.clone());
            continue;
        };
        if !submodules.contains_key(sub) {
            let of = |state| submodule_state(&root, sub, state, cancel);
            let at = [of(states[0])?, of(states[1])?];
            submodules.insert(sub.to_owned(), (at, Vec::new()));
        }
        match submodules.get_mut(sub) {
            Some(([None, None], _)) | None => own.push(name.clone()),
            Some((_, names)) => names.push((name, full[sub.len() + 1..].to_owned())),
        }
    }
    let mut found = differing_in(&root, &rel, states, &own, cancel)?;
    for (sub, (at, names)) in &submodules {
        let differ: Vec<String> = match at {
            [Some(a), Some(b)] => {
                fn state(id: &Option<String>) -> State<'_> {
                    id.as_deref().map_or(State::Worktree, State::Commit)
                }
                let states = [state(a), state(b)];
                let rests: Vec<String> = names.iter().map(|(_, rest)| rest.clone()).collect();
                match differing(&root.join(sub), states, &rests, cancel) {
                    Ok(differ) => differ,
                    Err(e) if cancel.load(Ordering::Relaxed) => return Err(e),
                    // Damaged, or without one of the commits: nothing is known of it.
                    Err(_) => Vec::new(),
                }
            }
            _ => names.iter().map(|(_, rest)| rest.clone()).collect(),
        };
        let differs = names.iter().filter(|(_, rest)| differ.contains(rest));
        found.extend(differs.map(|(name, _)| (*name).clone()));
    }
    if states.contains(&State::Worktree) {
        for name in own.iter().filter(|name| name.ends_with('/')) {
            let sub = match rel.is_empty() {
                true => root.join(name),
                false => root.join(&rel).join(name),
            };
            if !found.contains(name) && edited(&sub, cancel)? {
                found.push(name.clone());
            }
        }
    }
    let differs = |name: &&String| found.contains(name);
    Ok(among.iter().filter(differs).cloned().collect())
}

/// Whether the files of the submodule at `sub`, or of one in it, are not those of the commit it is
/// at. False for what cannot be looked into.
pub(super) fn edited(sub: &Path, cancel: &AtomicBool) -> Result<bool> {
    if !sub.join(".git").exists() {
        return Ok(false);
    }
    let look = || -> Result<bool> {
        let states = [State::Commit("HEAD"), State::Worktree];
        let (changed, new) = changed_in(sub, "", states, &[], cancel)?;
        if !changed.is_empty() || !new.is_empty() {
            return Ok(true);
        }
        for entry in listed_files(sub, "", &["--stage"], cancel)? {
            let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
                continue;
            };
            let name = String::from_utf8_lossy(&entry[tab + 1..]);
            let submodule = entry.starts_with(b"160000 ") && !through_link(sub, &name);
            if submodule && edited(&sub.join(&*name), cancel)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    match look() {
        Err(e) if cancel.load(Ordering::Relaxed) => Err(e),
        looked => Ok(looked.unwrap_or(false)),
    }
}

/// [`differing`] for paths of the repository at `root` itself, relative to its folder `rel`.
fn differing_in(
    root: &Path,
    rel: &str,
    states: [State; 2],
    among: &[String],
    cancel: &AtomicBool,
) -> Result<Vec<String>> {
    if among.is_empty() {
        return Ok(Vec::new());
    }
    // Only what is asked for, unless that is a lot, or a name that is not text as it is in Git.
    let exact = among.len() <= MAX_PATHSPECS && !among.iter().any(|n| n.contains('\u{FFFD}'));
    let names: Vec<String> = match (exact, rel.is_empty()) {
        (true, _) => {
            let names = among.iter().map(|name| name.trim_end_matches('/'));
            let full = |name: &str| match rel.is_empty() {
                true => name.to_owned(),
                false => format!("{rel}/{name}"),
            };
            names.map(full).collect()
        }
        (false, false) => vec![rel.to_owned()],
        (false, true) => Vec::new(),
    };
    let mut names = names;
    if cfg!(target_os = "macos") {
        // The other state can have a name with its accents written in another way.
        let other = |name: &String| {
            let ways = [super::fsutil::compose(name), super::fsutil::decompose(name)];
            ways.map(|way| way.into_owned())
        };
        let more: Vec<String> = names
            .iter()
            .filter(|n| !n.is_ascii())
            .flat_map(other)
            .collect();
        names.extend(more);
        names.sort();
        names.dedup();
    }
    let (mut changed, new) = changed_in(root, rel, states, &names, cancel)?;
    let trimmed = |name: &str| name.trim_end_matches('/').to_owned();
    let asked: HashSet<String> = among.iter().map(|name| trimmed(name)).collect();
    let asked = |name: &str| asked.contains(inside(rel, name).trim_end_matches('/'));
    // One that is only taken out of the index is still there.
    let (kept, new): (Vec<String>, Vec<String>) = new.into_iter().partition(|name| asked(name));
    changed.extend(new);
    let commit = states.iter().find_map(|state| match state {
        State::Commit(id) => Some(*id),
        _ => None,
    });
    let entries = match commit.filter(|_| !kept.is_empty()) {
        Some(commit) => {
            let mut cmd = command(root);
            cmd.args(["--literal-pathspecs", "ls-tree", "-r", "-z", "--full-tree"]);
            cmd.args(["--end-of-options", check_rev(commit)?, "--"]);
            cmd.args(names.iter().filter(|name| !name.is_empty()));
            tree_entries(&run_cancellable(cmd, cancel)?)
        }
        None => Vec::new(),
    };
    let kept: std::collections::BTreeSet<String> = kept.iter().map(|name| trimmed(name)).collect();
    let entries: Vec<GitEntry> = entries
        .into_iter()
        .filter(|entry| kept.contains(&entry.name))
        .collect();
    let same = on_disk(root, &entries, cancel)?;
    changed.retain(|name| !same.contains(name.trim_end_matches('/')));
    changed.extend(kept.into_iter().filter(|name| !same.contains(name)));
    if states.contains(&State::Worktree) {
        let (mut unseen, _) = unseen(root, rel, cancel)?;
        unseen.retain(|entry| asked(&entry.name));
        let same = on_disk(root, &unseen, cancel)?;
        let names = unseen.into_iter().map(|entry| entry.name);
        changed.extend(names.filter(|name| !same.contains(name)));
    }
    let changed: std::collections::BTreeSet<String> = changed
        .iter()
        .map(|name| trimmed(&inside(rel, name)))
        .collect();
    let differs = |name: &&String| {
        let name = trimmed(name);
        let below = format!("{name}/");
        let mut above = name.match_indices('/').map(|(at, _)| &name[..at]);
        changed.contains(&name)
            || (changed.range(below.clone()..).next()).is_some_and(|next| next.starts_with(&below))
            || above.any(|folder| changed.contains(folder))
    };
    Ok(among.iter().filter(differs).cloned().collect())
}

/// The files in folder `rel` that Git was told not to look at, as unlike it a compare does: those
/// that are there, and the names of those that are gone. One that a sparse checkout is without is
/// in neither.
fn unseen(root: &Path, rel: &str, cancel: &AtomicBool) -> Result<(Vec<GitEntry>, Vec<String>)> {
    let (mut unseen, mut gone) = (Vec::new(), Vec::new());
    for entry in listed_files(root, rel, &["--stage", "-v"], cancel)? {
        // `<tag> <mode> <id> <stage>\t<path>`
        let sees = !entry
            .first()
            .is_some_and(|&b| b == b'S' || b.is_ascii_lowercase());
        if sees {
            continue;
        }
        let sparse = entry[0].eq_ignore_ascii_case(&b's');
        for file in tree_entries(&entry[2..]) {
            if entry_present(&root.join(&file.name)) {
                unseen.push(file);
            } else if !sparse {
                gone.push(file.name);
            }
        }
    }
    Ok((unseen, gone))
}

/// The paths from the top folder of the repository at `root` that the working tree has in folder
/// `rel` (empty: anywhere) and commit `rev` does not, or the other way around, or that are not the
/// same in them. One that is may be among them, as the compare that follows reads them. What Git
/// does not count, such as the line endings it changes itself or what a sparse checkout is
/// without, is not.
fn changed_since(
    root: &Path,
    rev: &str,
    rel: &str,
    cancel: &AtomicBool,
) -> Result<HashSet<String>> {
    let mut names = Vec::new();
    if !rel.is_empty() {
        names.push(rel.to_owned());
        if cfg!(target_os = "macos") && !rel.is_ascii() {
            // The index can have the accents in it written in another way.
            names.push(super::fsutil::compose(rel).into_owned());
            names.push(super::fsutil::decompose(rel).into_owned());
        }
    }
    let states = [State::Commit(rev), State::Worktree];
    let (seen, unseen) = std::thread::scope(|s| {
        let unseen = s.spawn(|| -> Result<Vec<String>> {
            let (unseen, gone) = unseen(root, rel, cancel)?;
            let same = on_disk(root, &unseen, cancel)?;
            let names = unseen.into_iter().map(|entry| entry.name);
            let names = names.filter(|name| !same.contains(name));
            Ok(names.chain(gone).collect())
        });
        let seen = changed_in(root, rel, states, &names, cancel);
        (seen, unseen.join().expect("Git is only read"))
    });
    let ((changed, new), unseen) = (seen?, unseen?);
    let all = changed.into_iter().chain(new).chain(unseen);
    Ok(all.map(|p| p.trim_end_matches('/').to_owned()).collect())
}

/// What a commit or the index has at `name`, from the top folder of the repository.
struct GitEntry {
    mode: String,
    id: String,
    name: String,
}

/// The entries of `ls-tree -z`, `<mode> <type> <id>\t<path>`, or `ls-files --stage -z`,
/// `<mode> <id> <stage>\t<path>`.
fn tree_entries(listed: &[u8]) -> Vec<GitEntry> {
    let entry = |entry: &[u8]| {
        let entry = String::from_utf8_lossy(entry);
        let (about, name) = entry.split_once('\t')?;
        let about: Vec<&str> = about.split(' ').collect();
        let id = about.iter().find(|field| field.len() >= 40)?;
        Some(GitEntry {
            mode: about[0].to_owned(),
            id: (*id).to_owned(),
            name: name.to_owned(),
        })
    };
    listed.split(|&b| b == 0).filter_map(entry).collect()
}

/// The names of those of `entries` that are in the working tree at `root` as the entry says.
fn on_disk(root: &Path, entries: &[GitEntry], cancel: &AtomicBool) -> Result<HashSet<String>> {
    let mut same = HashSet::new();
    // Files, which Git reads as it does to add them, and links, whose text it reads from files.
    let mut files: [Vec<(&GitEntry, String)>; 2] = Default::default();
    let texts = tempfile::tempdir()?;
    for entry in entries {
        let path = root.join(&entry.name);
        let Ok(there) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        match &entry.mode[..] {
            "120000" if there.is_symlink() => {
                let text = texts.path().join(files[1].len().to_string());
                std::fs::write(&text, with_slashes(&std::fs::read_link(&path)?))?;
                files[1].push((entry, text.display().to_string()));
            }
            "160000" if there.is_dir() && path.join(".git").exists() => {
                if resolve_commit(&path, "HEAD").is_ok_and(|id| id == entry.id) {
                    same.insert(entry.name.clone());
                }
            }
            mode if mode.starts_with("100") && there.is_file() => {
                files[0].push((entry, entry.name.clone()));
            }
            _ => {}
        }
    }
    let filters = match files[0].is_empty() {
        true => Vec::new(),
        false => filter_overrides(root, cancel)?,
    };
    for (files, options) in files.iter().zip([Some(&filters[..]), None]) {
        let paths: Vec<&str> = files.iter().map(|(_, path)| &path[..]).collect();
        let mut ids = Vec::new();
        hash_objects(root, options, &paths, &mut ids, cancel)?;
        let alike = files.iter().zip(ids);
        let alike = alike.filter(|((entry, _), id)| entry.id == *id);
        same.extend(alike.map(|((entry, _), _)| entry.name.clone()));
    }
    Ok(same)
}

/// Adds the ids that Git has for the content of the files `paths` to `ids`, empty for one that cannot
/// be read. As they are with the options for the filters, or just as they are without.
fn hash_objects(
    root: &Path,
    filters: Option<&[String]>,
    paths: &[&str],
    ids: &mut Vec<String>,
    cancel: &AtomicBool,
) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut cmd = command(root);
    cmd.args(filters.unwrap_or_default());
    cmd.args(["hash-object", "--stdin-paths"]);
    if filters.is_none() {
        cmd.arg("--no-filters");
    }
    // One to a line; a name in quotes can have a line end in it.
    let quoted = |path: &&str| match path.starts_with('"') || path.contains(['\n', '\r']) {
        true => {
            let path = path.replace('\\', "\\\\").replace('"', "\\\"");
            let path = path.replace('\n', "\\n").replace('\r', "\\r");
            format!("\"{path}\"\n")
        }
        false => format!("{path}\n"),
    };
    let input: String = paths.iter().map(quoted).collect();
    match run_until(cmd, Some(input.into_bytes()), cancel) {
        Err(e) if cancel.load(Ordering::Relaxed) => Err(e),
        // One that cannot be read ends it: the others are read without it.
        Err(_) if paths.len() > 1 => {
            let (some, rest) = paths.split_at(paths.len() / 2);
            hash_objects(root, filters, some, ids, cancel)?;
            hash_objects(root, filters, rest, ids, cancel)
        }
        Err(_) => {
            ids.push(String::new());
            Ok(())
        }
        Ok(told) => {
            let told = String::from_utf8_lossy(&told);
            ids.extend(told.lines().map(str::to_owned));
            Ok(())
        }
    }
}

/// The paths from the top folder of the repository at `root` that are not the same in the two
/// states, and those that Git does not track, when one of the states is the working tree. Only
/// those of `names`, when there are any. `rel` is the folder looked into for untracked files.
fn changed_in(
    root: &Path,
    rel: &str,
    states: [State; 2],
    names: &[String],
    cancel: &AtomicBool,
) -> Result<(Vec<String>, Vec<String>)> {
    let worktree = states.contains(&State::Worktree);
    let mut cmd = command(root);
    if worktree {
        // Git runs the filters on a changed file of the working tree, also to compare it.
        cmd.args(filter_overrides(root, cancel)?);
        cmd.args(["-c", "core.fileMode=false"]);
    }
    cmd.args(["--no-optional-locks", "--literal-pathspecs", "diff"]);
    cmd.args(["-z", "--raw", "--no-abbrev", "--no-renames"]);
    cmd.args(["--no-ext-diff", "--no-textconv", "--no-relative"]);
    // Whatever the settings say of submodules, but only which commit they are at: to look at the
    // files in them, Git would run what their own settings name (see [`edited`]).
    cmd.arg("--ignore-submodules=dirty");
    // The index with a commit; otherwise what is not named is the working tree.
    if states.contains(&State::Index) && !worktree {
        cmd.arg("--cached");
    }
    cmd.arg("--end-of-options");
    for state in states {
        if let State::Commit(id) = state {
            cmd.arg(check_rev(id)?);
        }
    }
    cmd.arg("--").args(names);
    let out = run_cancellable(cmd, cancel)?;
    // `:<mode> <mode> <id> <id> <letter>`, then the path.
    let mut fields = out.split(|&b| b == 0).map(String::from_utf8_lossy);
    let mut changed = Vec::new();
    // What is only in one of the states by its name, with the accents in that written in one way: the
    // same can be in the other state with a name that has them written in the other way.
    let mut by_accents: HashMap<[String; 3], (&str, usize)> = HashMap::new();
    let mut the_same: HashSet<usize> = HashSet::new();
    while let (Some(about), Some(name)) = (fields.next(), fields.next()) {
        let about: Vec<&str> = about.trim_start_matches(':').split(' ').collect();
        let file = |mode: &str| mode.starts_with("100");
        if let (true, false, [a, b, x, y, _]) =
            (cfg!(target_os = "macos"), name.is_ascii(), &about[..])
        {
            let (side, mode, id) = match a.trim_matches('0').is_empty() {
                true => ("new", b, y),
                false => ("gone", a, x),
            };
            let one_way = side == "new" || b.trim_matches('0').is_empty();
            if one_way && !id.trim_matches('0').is_empty() {
                let name = super::fsutil::compose(&name).into_owned();
                let key = [name, (*mode).to_owned(), (*id).to_owned()];
                match by_accents.get(&key) {
                    Some((other, at)) if *other != side => {
                        the_same.extend([*at, changed.len()]);
                    }
                    _ => drop(by_accents.insert(key, (side, changed.len()))),
                }
            }
        }
        let only_mode = matches!(about[..], [a, b, x, y, _] if file(a) && file(b) && x == y);
        if !only_mode {
            changed.push(name.into_owned());
        }
    }
    let changed = changed.into_iter().enumerate();
    let changed = changed.filter(|(at, _)| !the_same.contains(at));
    let changed = changed.map(|(_, name)| name).collect();
    let new = match worktree {
        true => untracked(root, rel, cancel)?,
        false => Vec::new(),
    };
    let new = new
        .iter()
        .map(|name| String::from_utf8_lossy(name).into_owned());
    Ok((changed, new.collect()))
}

/// The files under `rel` (empty: the whole repository) that Git neither tracks nor ignores,
/// relative to the repository's top folder.
fn untracked(root: &Path, rel: &str, cancel: &AtomicBool) -> Result<Vec<Vec<u8>>> {
    let args = ["--others", "--exclude-standard"];
    let mut new = list_files(command_on_disk(root), rel, &args, cancel)?;
    if !cfg!(target_os = "macos") || new.iter().all(|name| name.is_ascii()) {
        return Ok(new);
    }
    // Git wrote the accents in them in its own way: `rel` has to be found in them again, and one
    // that it has with other accents is not new.
    let compose = |name: &[u8]| {
        let name = String::from_utf8_lossy(name);
        super::fsutil::compose(&name).into_owned()
    };
    let folder = compose(rel.as_bytes());
    for name in &mut new {
        if let Some(rest) = name.strip_prefix(folder.as_bytes()) {
            *name = [rel.as_bytes(), rest].concat();
        }
    }
    let tracked = listed_files(root, rel, &["--cached"], cancel)?;
    let tracked = tracked.iter().filter(|name| !name.is_ascii());
    let tracked: HashSet<String> = tracked.map(|name| compose(name)).collect();
    new.retain(|name| name.is_ascii() || !tracked.contains(&compose(name)));
    Ok(new)
}

/// The paths under `rel` (empty: the whole repository) that `ls-files` lists with `args`,
/// relative to the repository's top folder.
fn listed_files(
    root: &Path,
    rel: &str,
    args: &[&str],
    cancel: &AtomicBool,
) -> Result<Vec<Vec<u8>>> {
    list_files(command(root), rel, args, cancel)
}

fn list_files(
    mut cmd: Command,
    rel: &str,
    args: &[&str],
    cancel: &AtomicBool,
) -> Result<Vec<Vec<u8>>> {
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

/// Whether names in `dest` that differ only in case or in how an accent is written are the same.
pub(super) fn folds_names(dest: &Path) -> bool {
    super::fsutil::ignores_case(dest) || super::fsutil::ignores_normalization(dest)
}

/// Relative paths under `dest` that collide when the volume folds names, as
/// [`checkout_into`] / [`export_changed`] leave out.
pub(super) fn folded_path_collisions(dest: &Path, paths: &[String]) -> HashSet<String> {
    let fold = super::folder::NameFold {
        case: super::fsutil::ignores_case(dest),
        unicode: super::fsutil::ignores_normalization(dest),
    };
    if !fold.folds() || paths.is_empty() {
        return HashSet::new();
    }
    let mut claims: HashMap<String, HashMap<String, HashSet<usize>>> = HashMap::new();
    for (i, path) in paths.iter().enumerate() {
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
    let mut out = HashSet::new();
    for spellings in claims.values() {
        if spellings.len() > 1 {
            for entries in spellings.values() {
                for &i in entries {
                    out.insert(paths[i].clone());
                }
            }
        }
    }
    out
}

/// After an escaping single-file symlink was dropped, do not invent an empty “missing” file.
fn finish_state_export(export: &mut StateExport, is_dir: bool, dest_dir: &Path) -> Result<()> {
    if entry_present(&export.copy) {
        let root_for_links = if is_dir {
            export.copy.as_path()
        } else {
            dest_dir
        };
        for gone in drop_escaping_symlinks(root_for_links)? {
            let shown = with_slashes(&gone);
            if !export.skipped.iter().any(|s| s == &shown) {
                export.skipped.push(shown);
            }
        }
        // A commit export drops dangling links (`remove_links_outside`). Keep INDEX and
        // WORKTREE folder captures comparable with a commit: a dangling link is not a
        // regular file, and leaving it makes the folder compare exit with an error.
        if is_dir {
            for gone in drop_dangling_symlinks(root_for_links)? {
                let shown = with_slashes(&gone);
                if !export.skipped.iter().any(|s| s == &shown) {
                    export.skipped.push(shown);
                }
            }
        }
    }
    if !is_dir && !entry_present(&export.copy) {
        let name = export
            .copy
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // Refused (escape, fold, …): leave absent — not a fake empty placeholder.
        if !export
            .skipped
            .iter()
            .any(|s| s == &name || s.ends_with(&format!("/{name}")))
        {
            std::fs::write(&export.copy, b"")?;
            export.missing = true;
        }
    }
    Ok(())
}

/// File or folder `path` as Git's index (the staging area) has it, written into `dest_dir`
/// with the filters a checkout applies. A file `git rm --cached` removed is not there.
/// An unmerged path has no stage 0: the ours / theirs / base stage is captured, so INDEX
/// stays the index even when the working tree holds conflict markers or a later edit.
#[cfg_attr(not(test), allow(dead_code))]
pub fn export_index(path: &Path, dest_dir: &Path, cancel: &AtomicBool) -> Result<StateExport> {
    export_index_as(path, dest_dir, state_is_folder(path, cancel)?, cancel)
}

/// [`export_index`] when the caller already knows whether `path` is a folder.
pub fn export_index_as(
    path: &Path,
    dest_dir: &Path,
    is_dir: bool,
    cancel: &AtomicBool,
) -> Result<StateExport> {
    let (root, rel) = locate(path)?;
    let filters = filter_overrides(&root, cancel)?;
    let copy = dest_dir.join(path.file_name().unwrap_or_else(|| "repository".as_ref()));
    if is_dir {
        std::fs::create_dir_all(&copy)?;
    }
    let mut export = StateExport {
        copy: copy.clone(),
        ..StateExport::default()
    };
    struct Item {
        full: String,
        mode: String,
        dest: PathBuf,
        /// `:0`, `:<stage>` for an unmerged fallback, or `worktree`.
        rev: String,
    }
    let mut items = Vec::new();
    // Unmerged paths are listed once per stage. Prefer ours, then theirs, then base.
    let mut unmerged: HashMap<String, (String, String)> = HashMap::new();
    for entry in listed_files(&root, &rel, &["--stage"], cancel)? {
        // <mode> <object> <stage>\t<path>
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let (meta, full) = (String::from_utf8_lossy(&entry[..tab]), &entry[tab + 1..]);
        let mut parts = meta.split(' ');
        let (mode, stage) = (parts.next().unwrap_or(""), parts.nth(1).unwrap_or("0"));
        let Ok(full) = std::str::from_utf8(full) else {
            let full = String::from_utf8_lossy(full);
            export.skipped.push(inside(&rel, &full));
            continue;
        };
        if mode == "160000" {
            export.skipped.push(inside(&rel, full) + "/");
            continue;
        }
        if stage != "0" {
            let rank = |s: &str| match s {
                "2" => 3,
                "3" => 2,
                _ => 1,
            };
            let keep = unmerged
                .get(full)
                .is_none_or(|(_, prev)| rank(stage) > rank(prev));
            if keep {
                unmerged.insert(full.to_string(), (mode.to_string(), stage.to_string()));
            }
            continue;
        }
        let Some(dest) = export_dest(&copy, &rel, full, is_dir) else {
            if is_dir {
                export.skipped.push(inside(&rel, full));
            }
            continue;
        };
        items.push(Item {
            full: full.to_string(),
            mode: mode.to_string(),
            dest,
            rev: ":0".into(),
        });
    }
    for (full, (mode, stage)) in unmerged {
        let Some(dest) = export_dest(&copy, &rel, &full, is_dir) else {
            if is_dir {
                export.skipped.push(inside(&rel, &full));
            }
            continue;
        };
        // INDEX is what is staged. An unmerged path has no stage 0, so capture the
        // preferred stage (ours, then theirs, then base) rather than the working tree,
        // which may already hold conflict markers or an unstaged resolution.
        items.push(Item {
            full,
            mode,
            dest,
            rev: format!(":{stage}"),
        });
    }
    let fold_paths: Vec<String> = items
        .iter()
        .map(|i| {
            i.dest
                .strip_prefix(&copy)
                .map(with_slashes)
                .unwrap_or_else(|_| i.full.clone())
        })
        .collect();
    let collided = folded_path_collisions(&copy, &fold_paths);
    let (mut files, mut bytes) = (0usize, 0u64);
    for (item, fold_key) in items.into_iter().zip(fold_paths) {
        if collided.contains(&fold_key) {
            export.skipped.push(inside(&rel, &item.full));
            continue;
        }
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("stopped");
        }
        if let Some(parent) = item.dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if item.rev == "worktree" {
            let source = root.join(&item.full);
            let meta = std::fs::symlink_metadata(&source)?;
            if meta.file_type().is_symlink() {
                #[cfg(unix)]
                {
                    let target = std::fs::read_link(&source)?;
                    if is_dir {
                        std::os::unix::fs::symlink(&target, &item.dest)
                            .with_context(|| item.dest.display().to_string())?;
                    } else {
                        std::fs::write(&item.dest, target.as_os_str().as_encoded_bytes())
                            .with_context(|| item.dest.display().to_string())?;
                    }
                    files += 1;
                }
                #[cfg(not(unix))]
                {
                    export.skipped.push(inside(&rel, &item.full));
                }
                continue;
            }
            if !meta.is_file() {
                export.skipped.push(inside(&rel, &item.full));
                continue;
            }
            std::fs::copy(&source, &item.dest)?;
            files += 1;
            bytes += meta.len();
            if files > MAX_EXPORT_FILES || bytes > MAX_EXPORT_BYTES {
                bail!(
                    "stopped after {} GB or {} files; export a smaller folder",
                    MAX_EXPORT_BYTES >> 30,
                    MAX_EXPORT_FILES
                );
            }
            continue;
        }
        if item.mode == "120000" {
            #[cfg(unix)]
            {
                if is_dir {
                    save_symlink_rel(&root, &item.rev, &item.full, &item.dest, cancel)?;
                } else {
                    // A single-file capture has no target beside it; write the link text as
                    // a regular file, as [`save_file`] / `git cat-file` does for a commit.
                    save_rel_with(&root, &item.rev, &item.full, &item.dest, &filters, cancel)?;
                }
                files += 1;
            }
            #[cfg(not(unix))]
            {
                export.skipped.push(inside(&rel, &item.full));
            }
            continue;
        }
        save_rel_with(&root, &item.rev, &item.full, &item.dest, &filters, cancel)?;
        files += 1;
        bytes += std::fs::metadata(&item.dest).map_or(0, |m| m.len());
        if files > MAX_EXPORT_FILES || bytes > MAX_EXPORT_BYTES {
            bail!(
                "stopped after {} GB or {} files; export a smaller folder",
                MAX_EXPORT_BYTES >> 30,
                MAX_EXPORT_FILES
            );
        }
    }
    finish_state_export(&mut export, is_dir, dest_dir)?;
    Ok(export)
}

/// File or folder `path`, as `is_dir` says it is, as it is in the working tree now: the files
/// Git tracks that are there, and those it neither tracks nor ignores (counted as untracked).
/// A snapshot, so the compare does not change as the files are edited. Folder captures keep
/// symlinks as links; a single-file capture writes the link text as a regular file.
/// [`state_is_folder`] tells which `path` is.
pub fn export_worktree_as(
    path: &Path,
    dest_dir: &Path,
    is_dir: bool,
    cancel: &AtomicBool,
) -> Result<StateExport> {
    let (root, rel) = locate(path)?;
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
    let untracked = untracked(&root, &rel, cancel)?;
    struct Item {
        full: String,
        source: PathBuf,
        dest: PathBuf,
        is_untracked: bool,
        symlink: bool,
    }
    let mut items = Vec::new();
    for (full, is_untracked) in tracked
        .into_iter()
        .map(|p| (p, false))
        .chain(untracked.into_iter().map(|p| (p, true)))
    {
        let full = match String::from_utf8(full) {
            Ok(s) => s,
            Err(e) => {
                let full = String::from_utf8_lossy(e.as_bytes());
                export.skipped.push(inside(&rel, &full));
                continue;
            }
        };
        let source = root.join(&full);
        let Ok(meta) = std::fs::symlink_metadata(&source) else {
            // tracked, deleted in the working tree: not there
            continue;
        };
        let Some(dest) = export_dest(&copy, &rel, &full, is_dir) else {
            if is_dir {
                export.skipped.push(inside(&rel, &full));
            }
            continue;
        };
        if meta.file_type().is_symlink() {
            items.push(Item {
                full,
                source,
                dest,
                is_untracked,
                symlink: true,
            });
            continue;
        }
        if !meta.is_file() {
            let folder = if meta.is_dir() { "/" } else { "" };
            // A repository that is not tracked is listed with its `/`.
            let name = inside(&rel, full.trim_end_matches('/'));
            export.skipped.push(name + folder);
            continue;
        }
        items.push(Item {
            full,
            source,
            dest,
            is_untracked,
            symlink: false,
        });
    }
    let fold_paths: Vec<String> = items
        .iter()
        .map(|i| {
            i.dest
                .strip_prefix(&copy)
                .map(with_slashes)
                .unwrap_or_else(|_| i.full.clone())
        })
        .collect();
    let collided = folded_path_collisions(&copy, &fold_paths);
    let (mut files, mut bytes) = (0usize, 0u64);
    for (item, fold_key) in items.into_iter().zip(fold_paths) {
        if collided.contains(&fold_key) {
            export.skipped.push(inside(&rel, &item.full));
            continue;
        }
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("stopped");
        }
        if let Some(parent) = item.dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if item.symlink {
            #[cfg(unix)]
            {
                let target = std::fs::read_link(&item.source)?;
                if is_dir {
                    std::os::unix::fs::symlink(&target, &item.dest)
                        .with_context(|| item.dest.display().to_string())?;
                } else {
                    std::fs::write(&item.dest, target.as_os_str().as_encoded_bytes())
                        .with_context(|| item.dest.display().to_string())?;
                }
                export.untracked += usize::from(item.is_untracked);
                files += 1;
            }
            #[cfg(not(unix))]
            {
                export.skipped.push(inside(&rel, &item.full));
            }
            continue;
        }
        let meta = std::fs::symlink_metadata(&item.source)?;
        std::fs::copy(&item.source, &item.dest)?;
        export.untracked += usize::from(item.is_untracked);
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
    finish_state_export(&mut export, is_dir, dest_dir)?;
    Ok(export)
}
