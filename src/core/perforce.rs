//! Files and folders of a Perforce depot as they were at a revision, read with `p4 print`
//! into a temporary folder. Only `where`, `files`, `print` and `info` are run: nothing is
//! synced, opened or changed in the workspace, and no shell stands between the arguments and `p4`.
//!
//! A revision is what follows a file in Perforce: `#3` or `#head` (file revisions), `@1234`
//! (a changelist), `@label` (a label, a client or a date). A bare number is a changelist and
//! a bare name a label, so `1234` and `@1234` are the same.

use super::git;
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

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
    // `p4` takes the folder it is in from here, and looks from there up for the settings file of
    // the workspace. Left as it is, it names the folder that OxideMerge was started in.
    cmd.env("PWD", dir);
    cmd.args(args);
    cmd
}

/// What `p4` printed on stdout, or why it failed. Many p4 errors (access denied, a cutoff
/// at `maxResults`, a path not in the client view) still exit 0 and only write stderr.
fn run(dir: &Path, args: &[&str], cancel: &AtomicBool) -> Result<Vec<u8>> {
    let (stdout, stderr) = output(command(dir, args), cancel).map_err(explain)?;
    if !stderr_ok(&stderr) {
        bail!("{}", first_line(&stderr));
    }
    Ok(stdout)
}

fn output(mut cmd: Command, cancel: &AtomicBool) -> Result<(Vec<u8>, String)> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("{program} could not be started"))?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{program} was stopped");
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let stdout = stdout.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned();
    if !status.success() {
        let msg = first_line(&stderr);
        bail!(
            "{}",
            if msg.is_empty() {
                format!("{program} failed")
            } else {
                msg
            }
        );
    }
    Ok((stdout, stderr))
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    })
}

/// The first line that says something: p4 puts the reason it cannot reach a server under a
/// line of its own, `Perforce client error:`.
fn first_line(text: &str) -> String {
    text.lines()
        .find(|l| {
            let l = l.trim();
            !l.is_empty() && !matches!(l, "Perforce client error:" | "Perforce server error:")
        })
        .unwrap_or(text)
        .trim()
        .to_string()
}

/// Empty stderr, or a listing that simply found nothing.
fn stderr_ok(stderr: &str) -> bool {
    stderr.trim().is_empty() || nothing_there(stderr)
}

/// Whether p4 says that a path has no file at a revision: a file added after a changelist or
/// a date is told apart from one never there. A file revision past the last, such as `#9`, is
/// not among them: that revision does not exist.
fn nothing_there(text: &str) -> bool {
    [
        "no such file",
        "not in label",
        "no file(s) at that changelist number",
        "no file(s) as of that date",
    ]
    .iter()
    .any(|said| text.contains(said))
}

fn explain(e: anyhow::Error) -> anyhow::Error {
    let text = format!("{e:#}");
    if text.contains("P4PASSWD") || text.contains("please login") || text.contains("expired") {
        e.context("Perforce: not signed in to the server (run p4 login)")
    } else if text.contains("Connect to server failed") || text.contains("TCP connect") {
        e.context("Perforce: the server could not be reached")
    } else if text.contains("The authenticity of") {
        // p4's own first line ends in the middle of a sentence. A key that changed is another
        // message, which is shown as it is: trusting that one needs a second thought.
        anyhow::anyhow!("Perforce: the server's key is not trusted yet (run p4 trust)")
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

/// Whether `path` names a place in the depot (`//depot/…`) rather than a local file.
/// On Unix `//depot` is the same path as `/depot`, so a `//` spelling is always a depot
/// path. On Windows a `//server/share` that exists here is a UNC path, not the depot.
pub fn is_depot_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let depot = s.starts_with("//") && !s.starts_with("///");
    #[cfg(windows)]
    {
        depot && std::fs::symlink_metadata(path).is_err()
    }
    #[cfg(not(windows))]
    {
        depot
    }
}

/// The last name of a depot path, as written on disk. Windows takes `//depot/proj` for a
/// share of a network server, which has no file name.
pub fn depot_name(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let last = text.trim_end_matches('/').rsplit('/').next();
    unescape(last.unwrap_or_default())
}

/// `path` without the `/...` at its end, which Perforce writes for all that is in a folder. An error
/// for a path of the depot that is not that of one file or folder.
pub fn one_path(path: &Path) -> Result<PathBuf> {
    let path = without_dots(path);
    let one = !depot_name(&path).is_empty() && !path.to_string_lossy().contains("...");
    anyhow::ensure!(
        one || !is_depot_path(&path),
        "{}: name one file or folder of a depot",
        path.display()
    );
    Ok(path)
}

fn without_dots(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    if text == "..." {
        return PathBuf::from(".");
    }
    let folder = text.trim_end_matches('/').strip_suffix("...");
    let folder = folder.filter(|f| f.ends_with('/') || cfg!(windows) && f.ends_with('\\'));
    match folder.map(|f| f.trim_end_matches(['/', '\\'])) {
        Some(folder) if !folder.is_empty() => PathBuf::from(folder),
        _ => path.to_path_buf(),
    }
}

/// A depot filespec: each name escaped, and `/...` on a folder.
fn depot_spec(path: &Path, folder: bool) -> String {
    let raw = path.display().to_string().replace('\\', "/");
    // A path copied from `p4 files` already has `@ # * %` escaped. Unescape first so
    // that form and the plain name both become the filespec Perforce reads.
    let raw = unescape(raw.trim_end_matches('/'));
    let mut spec = escape(&raw);
    if folder {
        spec.push_str("/...");
    }
    spec
}

/// The depot path of local `path` (with `/...` for a folder), from the workspace mapping.
fn depot_of(path: &Path, folder: bool, cancel: &AtomicBool) -> Result<String> {
    let dir = work_dir(path);
    // Query the path itself, not `path/...`: a wildcard `where` lists every mapped file,
    // and the last of those is one file, not the folder.
    let spec = escape(&path.display().to_string());
    let out = run(&dir, &["-ztag", "where", &spec], cancel)?;
    // Later client-view lines override earlier ones: a trailing unmap means the path
    // is not in the workspace, even if an earlier line mapped it.
    let last = records(&out).into_iter().next_back();
    let depot = match last {
        Some(r) if r.contains_key("unmap") => None,
        Some(r) => r.get("depotFile").cloned(),
        None => None,
    }
    .with_context(|| format!("{} is not mapped in the Perforce workspace", path.display()))?;
    if folder {
        let root = depot.trim_end_matches('/');
        if root.ends_with("/...") || root.ends_with("...") {
            Ok(root.to_string())
        } else {
            Ok(format!("{root}/..."))
        }
    } else {
        Ok(depot)
    }
}

/// Where the local file `local` is in `path`, a file or folder of the depot, when its workspace has
/// it there: empty for the file itself. With a link, both the link and what it leads to count.
pub fn places_in(path: &Path, local: &Path, cancel: &AtomicBool) -> Vec<PathBuf> {
    let folder = path.to_string_lossy().replace('\\', "/");
    let folder = unescape(folder.trim_end_matches('/'));
    let folder: Vec<&str> = folder.split('/').collect();
    let place = |local: PathBuf| {
        let depot = unescape(&depot_of(&local, false, cancel).ok()?);
        let depot: Vec<&str> = depot.split('/').collect();
        let (above, rest) = depot.split_at_checked(folder.len())?;
        let lower = |names: &[&str]| names.join("/").to_lowercase();
        let there = above == folder
            || lower(above) == lower(&folder) && ignores_case(&work_dir(&local), cancel);
        there.then(|| PathBuf::from(rest.join("/")))
    };
    let mut locals: Vec<PathBuf> = [git::canonical_path(local), git::dunce_canonical(local)]
        .into_iter()
        .flatten()
        .collect();
    locals.dedup();
    locals.into_iter().filter_map(place).collect()
}

/// Whether the server takes capitals and small letters for the same.
fn ignores_case(dir: &Path, cancel: &AtomicBool) -> bool {
    let info = run(dir, &["-ztag", "info"], cancel).unwrap_or_default();
    let is = |r: &HashMap<String, String>| {
        let handling = r.get("caseHandling");
        handling.is_some_and(|handling| handling == "insensitive")
    };
    records(&info).iter().any(is)
}

/// Indices of paths that cannot sit together on a volume that folds names: two files
/// whose names fold to one, or a file and a folder (`Readme` and `readme/notes.txt`).
fn folded_out<'a>(
    rels: impl IntoIterator<Item = &'a str>,
    fold: super::folder::NameFold,
) -> HashSet<usize> {
    let mut claims: HashMap<String, HashMap<String, HashSet<usize>>> = HashMap::new();
    for (i, rel) in rels.into_iter().enumerate() {
        let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
        for len in 1..=parts.len() {
            let spelling = parts[..len].join("/");
            claims
                .entry(fold.key(&spelling))
                .or_default()
                .entry(spelling)
                .or_default()
                .insert(i);
        }
    }
    let mut collided = HashSet::new();
    for spellings in claims.values() {
        if spellings.len() > 1 {
            for entries in spellings.values() {
                collided.extend(entries.iter().copied());
            }
        }
    }
    collided
}

/// Whether one name of a depot path is safe to write under the copy.
fn safe_name(rel: &str) -> bool {
    // `\` and `:` are legal in a Unix temp name and still wrong for a depot
    // relative path: they are path syntax on Windows, and the export must be
    // writable on either.
    !rel.contains(['\\', ':']) && git::export_path_bytes_ok(rel.as_bytes())
}

/// Local paths for many depot files, in as few `p4 where` calls as the command line allows.
fn where_locals(
    dir: &Path,
    depot_files: &[String],
    cancel: &AtomicBool,
) -> Result<Vec<(String, Option<PathBuf>)>> {
    let mut out = Vec::with_capacity(depot_files.len());
    // Stay well under a Windows command-line limit; each filespec is escaped.
    for chunk in depot_files.chunks(40) {
        let specs: Vec<String> = chunk.iter().map(|f| escape(&unescape(f))).collect();
        let mut args = vec!["-ztag".to_string(), "where".to_string()];
        args.extend(specs);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let printed = run(dir, &arg_refs, cancel)?;
        let recs = records(&printed);
        // One filespec can print several mapping lines; the last one wins, as for a single query.
        let mut by_depot: HashMap<String, Option<PathBuf>> = HashMap::new();
        for r in recs {
            let Some(depot) = r.get("depotFile").cloned() else {
                continue;
            };
            let mapped = if r.contains_key("unmap") {
                None
            } else {
                r.get("path").map(PathBuf::from)
            };
            by_depot.insert(depot.clone(), mapped.clone());
            by_depot.insert(unescape(&depot), mapped);
        }
        for file in chunk {
            let local = by_depot
                .get(file)
                .cloned()
                .or_else(|| by_depot.get(&unescape(file)).cloned())
                .flatten();
            out.push((file.clone(), local));
        }
    }
    Ok(out)
}

/// `file` relative to workspace folder `root`, as a `/` path.
fn rel_under_path(file: &Path, root: &Path) -> Option<String> {
    let root = super::git::canonical_path(root).unwrap_or_else(|_| root.to_path_buf());
    let file = super::git::canonical_path(file).unwrap_or_else(|_| file.to_path_buf());
    let file = file.to_string_lossy().replace('\\', "/");
    let root = root.to_string_lossy().replace('\\', "/");
    let root = root.trim_end_matches('/');
    let prefix = format!("{root}/");
    rel_under(&file, &prefix)
}

/// `file` relative to `prefix`, ignoring ASCII case so a case-insensitive server's
/// stored spelling still matches the path the user asked for.
fn rel_under(file: &str, prefix: &str) -> Option<String> {
    if prefix.len() > file.len() || !file.is_char_boundary(prefix.len()) {
        return None;
    }
    let (head, tail) = file.split_at(prefix.len());
    head.eq_ignore_ascii_case(prefix).then(|| tail.to_string())
}

/// The folder a command runs in: the file's folder, or the current folder for a depot path.
fn work_dir(path: &Path) -> PathBuf {
    if is_depot_path(path) {
        std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir())
    } else if path.is_dir() {
        path.to_path_buf()
    } else {
        super::git::existing_dir(path.parent().unwrap_or(path))
    }
}

/// What a capture of one side found.
pub struct Copy {
    pub temp: tempfile::TempDir,
    pub copy: PathBuf,
    /// The file is not in that revision (deleted, or not yet added): an empty side.
    pub missing: bool,
    /// Depot files left out: names not valid here, and links that lead out of the folder.
    pub skipped: Vec<String>,
    /// What tells each of them from another revision of it: where a link leads, or a number made
    /// from the content.
    pub held: std::collections::BTreeMap<String, String>,
}

/// Whether two-revision capture of `path` is a folder: one any of `revs` has as a folder.
/// The working copy is not one of those revisions, so a file or folder there does not decide.
/// A file in one revision and a folder in another is an error.
pub fn is_folder(path: &Path, revs: &[&str], cancel: &AtomicBool) -> Result<bool> {
    let mut sides = Vec::new();
    for rev in revs {
        sides.push((*rev, node_at_rev(path, rev, cancel)?));
    }
    super::vcs::same_node_shape(path, &sides)
}

/// `Some(true)` if the depot has `path` as a folder at `rev`, `Some(false)` as a file, `None`
/// if that revision has neither.
fn node_at_rev(path: &Path, rev: &str, cancel: &AtomicBool) -> Result<Option<bool>> {
    let dir = work_dir(path);
    let suffix = rev_suffix(rev)?;
    let folder = if is_depot_path(path) {
        format!("{}{}", depot_spec(path, true), suffix)
    } else {
        format!(
            "{}/...{}",
            escape(&path.display().to_string().replace('\\', "/")),
            suffix
        )
    };
    if !files(&dir, &folder, cancel)?.is_empty() {
        return Ok(Some(true));
    }
    let file = if is_depot_path(path) {
        format!("{}{}", depot_spec(path, false), suffix)
    } else {
        format!("{}{}", depot_of(path, false, cancel)?, suffix)
    };
    if !files(&dir, &file, cancel)?.is_empty() {
        Ok(Some(false))
    } else {
        Ok(None)
    }
}

/// File or folder `path` (local in a workspace, or `//depot/…`) as it was at `rev`; `folder`
/// says which (see [`is_folder`]).
pub fn copy_of(path: &Path, rev: &str, folder: bool, cancel: &AtomicBool) -> Result<Copy> {
    let suffix = rev_suffix(rev)?;
    let dir = work_dir(path);
    let depot = is_depot_path(path);
    let name = if depot {
        depot_name(path)
    } else {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    // One that cannot be a name here, such as `a*b` on Windows, must not lead elsewhere.
    let name = if safe_name(&name) {
        name
    } else {
        "depot".into()
    };
    let temp = tempfile::Builder::new()
        .prefix("oxidemerge-p4-")
        .tempdir()?;
    let copy = temp.path().join(&name);
    let printed = temp.path().join(".p4-print");
    let mut skipped = Vec::new();
    if !folder {
        let file = if depot {
            depot_spec(path, false)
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
                held: Default::default(),
            });
        };
        print(
            &dir,
            &print_spec(&listed, &file_rev, &suffix),
            &printed,
            &copy,
            cancel,
        )?;
        // A file compare shows a symlink as its target text, as Git's single-file save does.
        as_file_text(&copy)?;
        return Ok(Copy {
            temp,
            copy,
            missing: false,
            skipped,
            held: Default::default(),
        });
    }
    std::fs::create_dir_all(&copy)?;
    let mut planned: Vec<(String, String, String)> = Vec::new();
    // Those that cannot be written here: they are only read, to tell whether they are the same.
    let mut unwritable: Vec<(String, String, String)> = Vec::new();
    let mut held = std::collections::BTreeMap::new();
    if depot {
        let root = depot_spec(path, true);
        let prefix = root.trim_end_matches("...").to_string();
        let listed = files(&dir, &format!("{root}{suffix}"), cancel)?;
        for (file, file_rev) in listed {
            let Some(rel) = rel_under(&file, &prefix) else {
                held.insert(unescape(&file), format!("#{file_rev}"));
                continue;
            };
            let rel = unescape(&rel);
            if !safe_name(&rel) {
                unwritable.push((file, file_rev, rel));
                continue;
            }
            planned.push((file, file_rev, rel));
        }
    } else {
        // Local syntax is limited to the client view. Depot syntax lists every file
        // under the mapped depot path, including ones the view excludes, and misses
        // files an overlay brings in from elsewhere.
        let spec = format!(
            "{}/...{}",
            escape(&path.display().to_string().replace('\\', "/")),
            suffix
        );
        let listed = files(&dir, &spec, cancel)?;
        let depot_files: Vec<String> = listed.iter().map(|(file, _)| file.clone()).collect();
        let mapped = where_locals(&dir, &depot_files, cancel)?;
        for ((file, file_rev), (_, local)) in listed.into_iter().zip(mapped) {
            let rel = local.and_then(|local| rel_under_path(&local, path));
            let Some(rel) = rel else {
                held.insert(unescape(&file), format!("#{file_rev}"));
                continue;
            };
            if !safe_name(&rel) {
                unwritable.push((file, file_rev, rel));
                continue;
            }
            planned.push((file, file_rev, rel));
        }
    }
    let fold = super::folder::NameFold {
        case: super::fsutil::ignores_case(&copy),
        unicode: super::fsutil::ignores_normalization(&copy),
    };
    if fold.folds() {
        let collided = folded_out(planned.iter().map(|p| p.2.as_str()), fold);
        let mut keep = Vec::new();
        for (i, item) in planned.into_iter().enumerate() {
            if collided.contains(&i) {
                unwritable.push(item);
            } else {
                keep.push(item);
            }
        }
        planned = keep;
    }
    let (mut count, mut bytes) = (0u64, 0u64);
    for (file, file_rev, rel) in planned {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("stopped");
        }
        let dest = copy.join(&rel);
        // A depot symlink is printed as a real link. A later file under that name
        // must not be written through it, or `p4 print -o` would land outside `copy`.
        if super::git::through_link(&copy, &rel) {
            unwritable.push((file, file_rev, rel));
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // The very revision listed, so a change submitted meanwhile is not mixed in.
        let spec = print_spec(&file, &file_rev, &suffix);
        print(&dir, &spec, &printed, &dest, cancel)?;
        count += 1;
        bytes += std::fs::symlink_metadata(&dest).map_or(0, |m| m.len());
        if count > MAX_FILES || bytes > MAX_BYTES {
            bail!(
                "stopped after {} GB or {} files; export a smaller revision or folder",
                MAX_BYTES >> 30,
                MAX_FILES
            );
        }
    }
    // A link crafted to point outside `copy` could otherwise be opened as if it were
    // part of the revision, the same guard Git, Subversion and Mercurial exports use.
    for (gone, target) in super::archive::remove_links_outside(&copy)? {
        let target = target.to_string_lossy().into_owned();
        held.insert(git::with_slashes(&gone), target);
    }
    for (file, file_rev, rel) in unwritable {
        let spec = print_spec(&file, &file_rev, &suffix);
        let content = match number_of(&dir, &spec, &printed, cancel) {
            Ok(number) => number,
            Err(_) if cancel.load(Ordering::Relaxed) => bail!("stopped"),
            // One that the server does not give, such as one in an archive.
            Err(_) => format!("#{file_rev}"),
        };
        held.insert(rel, content);
    }
    skipped.extend(held.keys().cloned());
    Ok(Copy {
        temp,
        copy,
        missing: false,
        skipped,
        held,
    })
}

/// Where the link of `spec` leads, or a number made from the content of that file, which p4 writes to
/// `printed` for it.
fn number_of(dir: &Path, spec: &str, printed: &Path, cancel: &AtomicBool) -> Result<String> {
    let content = printed.with_extension("content");
    let _ = remove_written(&content);
    print(dir, spec, printed, &content, cancel)?;
    if std::fs::symlink_metadata(&content)?.is_symlink() {
        let target = std::fs::read_link(&content)?;
        let _ = remove_written(&content);
        return Ok(target.to_string_lossy().into_owned());
    }
    let number = super::remote::hash_of(std::fs::File::open(&content)?, cancel);
    let _ = remove_written(&content);
    // No link leads to that.
    Ok(format!("\n{:x}", number?))
}

/// A shelved revision (`@=change`) is printed as that shelf, not as the submitted `#rev`
/// `p4 files` reports for the opened base.
fn print_spec(file: &str, file_rev: &str, suffix: &str) -> String {
    if suffix.starts_with("@=") {
        format!("{file}{suffix}")
    } else {
        format!("{file}#{file_rev}")
    }
}

/// The files of `spec` there at its revision, each with its revision number: deleted ones
/// are left out. None at all is an empty list, not an error.
fn files(dir: &Path, spec: &str, cancel: &AtomicBool) -> Result<Vec<(String, String)>> {
    let out = match run(dir, &["-ztag", "files", spec], cancel) {
        Ok(out) => out,
        Err(e) => {
            if nothing_there(&format!("{e:#}")) {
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

/// Writes the file of `spec` to `dest` with `p4 print -o`, which keeps the depot type:
/// a symlink is a real link, a `utf16` file stays UTF-16, and `+x` is kept. Stdout would
/// turn those into UTF-8 text. Bounded like the other systems' exports.
///
/// p4 writes to `printed`, which is then moved to `dest`. It takes the name after `-o` as it
/// is, without the escapes of a filespec, but still reads `*`, `...` and `%%1` in it as
/// wildcards, so not every name a depot has can be given there.
fn print(dir: &Path, spec: &str, printed: &Path, dest: &Path, cancel: &AtomicBool) -> Result<()> {
    let printed_arg = printed.display().to_string();
    let mut cmd = command(dir, &["print", "-q", "-o", &printed_arg, spec]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| explain(e.into()))
        .with_context(|| spec.to_string())?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = remove_written(printed);
            bail!("p4 was stopped");
        }
        if std::fs::symlink_metadata(printed).is_ok_and(|m| m.len() > MAX_BYTES) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = remove_written(printed);
            bail!(
                "stopped after {} GB; export a smaller revision or folder",
                MAX_BYTES >> 30
            );
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let _ = stdout.join();
    let stderr = String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned();
    if !status.success() || !stderr.trim().is_empty() {
        let _ = remove_written(printed);
    }
    if !status.success() {
        bail!("{}: {}", spec, first_line(&stderr));
    }
    if !stderr.trim().is_empty() {
        bail!("{}: {}", spec, first_line(&stderr));
    }
    let written = std::fs::symlink_metadata(printed)
        .with_context(|| dest.display().to_string())?
        .len();
    if written > MAX_BYTES {
        let _ = remove_written(printed);
        bail!(
            "stopped after {} GB; export a smaller revision or folder",
            MAX_BYTES >> 30
        );
    }
    std::fs::rename(printed, dest).with_context(|| dest.display().to_string())?;
    Ok(())
}

fn remove_written(dest: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(dest) {
        Ok(m) if m.file_type().is_dir() => std::fs::remove_dir_all(dest),
        Ok(_) => std::fs::remove_file(dest),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Replaces a captured symlink with a regular file holding its target text.
fn as_file_text(path: &Path) -> Result<()> {
    let md = std::fs::symlink_metadata(path)?;
    if !md.file_type().is_symlink() {
        return Ok(());
    }
    let target = std::fs::read_link(path)?;
    std::fs::remove_file(path)?;
    std::fs::write(path, target.to_string_lossy().as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows sees a server and its share in the first two names, not a file name.
    #[test]
    fn a_depot_path_is_named_after_its_last_folder_on_every_system() {
        for (path, name) in [
            ("//depot/proj", "proj"),
            ("//depot/proj/", "proj"),
            ("//depot/proj/sub", "sub"),
            ("//depot/x%40y", "x@y"),
            ("//depot", "depot"),
        ] {
            assert_eq!(depot_name(Path::new(path)), name, "{path}");
        }
    }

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
        assert_eq!(
            depot_spec(Path::new("//depot/proj/x@y.txt"), false),
            "//depot/proj/x%40y.txt"
        );
        assert_eq!(
            depot_spec(Path::new("//depot/proj/x%40y.txt"), false),
            "//depot/proj/x%40y.txt"
        );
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
        assert_eq!(
            rel_under("//depot/Proj/a.txt", "//depot/proj/").as_deref(),
            Some("a.txt")
        );
        assert_eq!(rel_under("//other/a.txt", "//depot/proj/"), None);
        assert_eq!(
            rel_under("//depot/proj/é.txt", "//depot/proj/"),
            Some("é.txt".into())
        );
        let fold = crate::core::folder::NameFold {
            case: true,
            unicode: false,
        };
        let collided = folded_out(["Readme", "readme/notes.txt", "other.txt"], fold);
        assert!(collided.contains(&0) && collided.contains(&1));
        assert!(!collided.contains(&2));
    }
}
