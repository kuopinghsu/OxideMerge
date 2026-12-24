//! Compare two revisions of a file or folder in version control, neither of them the working
//! copy: two commits, branches or tags, a commit with its parent, or the common ancestor of two
//! branches with one of them.
//!
//! Each side is captured into a read-only temporary folder of its own. With Git, both revisions
//! are first resolved to commit ids, so a branch that moves while the copies are written cannot
//! mix two states, and both sides are labeled with the commit they are. A moving name of
//! Subversion (`HEAD`, a tag) or Mercurial (`tip`) is resolved to a number or an id likewise,
//! and passed to the per-revision export. Perforce is read with `p4 print` (see
//! [`super::perforce`]), each file at the revision first listed.
//!
//! With Git a side may also be [`INDEX`] (what is staged) or [`WORKTREE`] (the working tree,
//! untracked files included), so the staged changes, or those not yet staged, can be compared.
//! Every capture is given [`CAPTURE_TIMEOUT`] at most.

use super::git::{self, CommitInfo};
use super::vcs::{self, Vcs};
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Git's index (the staging area) as a side of the compare.
pub const INDEX: &str = "INDEX";
/// Git's working tree as a side of the compare: a snapshot of it, untracked files included.
pub const WORKTREE: &str = "WORKTREE";
/// The longest a capture may take before it is stopped as failed, when the request gives no
/// other: a server that does not answer must not leave it waiting for ever.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(600);

/// The version control system to read the revisions from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// The one whose working copy holds the path, nearest first.
    #[default]
    Auto,
    Git,
    Subversion,
    Mercurial,
    Perforce,
}

impl Provider {
    pub const ALL: [Provider; 5] = [
        Provider::Auto,
        Provider::Git,
        Provider::Subversion,
        Provider::Mercurial,
        Provider::Perforce,
    ];

    /// As written on the command line and in a recent comparison.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Auto => "auto",
            Provider::Git => "git",
            Provider::Subversion => "svn",
            Provider::Mercurial => "hg",
            Provider::Perforce => "p4",
        }
    }

    pub fn parse(s: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|p| p.name() == s)
    }

    /// The system of the working copy at `path` when `self` is [`Provider::Auto`]. Perforce
    /// has no folder of its own to be found by: it is chosen, or a `//depot` path names it.
    fn resolve(self, path: &Path) -> Provider {
        match self {
            Provider::Auto if super::perforce::is_depot_path(path) => Provider::Perforce,
            Provider::Auto => match Vcs::of(path) {
                Vcs::Git => Provider::Git,
                Vcs::Subversion => Provider::Subversion,
                Vcs::Mercurial => Provider::Mercurial,
            },
            p => p,
        }
    }

    fn vcs(self) -> Option<Vcs> {
        match self {
            Provider::Git => Some(Vcs::Git),
            Provider::Subversion => Some(Vcs::Subversion),
            Provider::Mercurial => Some(Vcs::Mercurial),
            _ => None,
        }
    }
}

/// Which files of a folder are captured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Every file of the folder in both revisions.
    #[default]
    Full,
    /// Only the files that differ: the others are counted, not copied.
    Changed,
}

/// What a side of the compare is.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Side {
    /// As the user gave it.
    pub spec: String,
    /// The commit it was resolved to (Git); none for an empty side or another system.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitInfo>,
    /// Shown above the pane.
    pub label: String,
    /// Nothing there: the parent side of a root commit.
    pub empty: bool,
}

/// Two captured revisions, ready to be compared. The copies are removed when this is dropped.
#[derive(Debug)]
pub struct Capture {
    pub sides: [Side; 2],
    /// The copy of the path compared on each side.
    pub paths: [PathBuf; 2],
    /// With [`Scope::Changed`]: files that did not change, so are in neither copy.
    pub unchanged_omitted: Option<usize>,
    /// Changed paths that could not be captured (submodules, which end with `/`, links, names
    /// not valid here).
    pub skipped: Vec<String>,
    /// Those of `skipped` that are known not to be the same on both sides: what is compared
    /// cannot tell. Without Git, those that only one side left out.
    pub skipped_differ: Vec<String>,
    /// What each side has and its copy does not: what could not be captured there, or was taken
    /// out as the other side left it out.
    gone: [Vec<String>; 2],
    /// With [`Scope::Changed`]: the files that did not change, where they are known. Two commits
    /// of Git only have their number.
    unchanged: Vec<String>,
    /// What was captured, its path made absolute: to capture it again.
    pub request: Request,
    /// The commit, changeset or revision number that each side resolved to, to capture the very
    /// same again however its branches move since; none for a state, an empty side or Perforce.
    pub pins: [Option<String>; 2],
    _temps: Vec<tempfile::TempDir>,
}

/// What to compare.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// A file or folder in a working copy.
    pub path: PathBuf,
    pub left: String,
    pub right: String,
    pub scope: Scope,
    /// Compare the common ancestor of the two revisions with the right one (Git).
    pub merge_base: bool,
    /// The system to read from; [`Provider::Auto`] finds it from the path.
    pub provider: Provider,
    /// The working copy's top folder, when given: a relative `path` is taken inside it, and
    /// the system is found from it rather than from a working copy nested deeper.
    pub repo: Option<PathBuf>,
    /// At most this long, or [`CAPTURE_TIMEOUT`].
    pub timeout: Option<Duration>,
    /// The commits `left` and `right` were resolved to before (see [`Capture::pins`]): read in
    /// their place, with the panes still named after `left` and `right`.
    pub pinned: [Option<String>; 2],
}

/// How a compare of two revisions starts its entry among the recent comparisons, which holds
/// what to capture rather than the temporary copies, gone by the next start.
pub const RECENT_MARK: &str = "oxidemerge-revisions:";

impl Request {
    /// The entry among the recent comparisons that captures this again: the mark and the
    /// path, the two revisions, the scope, and `merge-base` when it compares from there.
    pub fn recent_entry(&self) -> Vec<String> {
        let mut entry = vec![
            format!("{RECENT_MARK}{}", self.path.display()),
            self.left.clone(),
            self.right.clone(),
            match self.scope {
                Scope::Full => "full",
                Scope::Changed => "changed",
            }
            .to_string(),
        ];
        if self.merge_base {
            entry.push("merge-base".into());
        }
        if self.provider != Provider::Auto {
            entry.push(format!("provider={}", self.provider.name()));
        }
        entry
    }

    /// [`Self::recent_entry`] with the commits `pins` holds, for a saved workspace to capture
    /// the very same revisions again.
    pub fn pinned_entry(&self, pins: &[Option<String>; 2]) -> Vec<String> {
        let mut entry = self.recent_entry();
        for (name, pin) in ["pin-left", "pin-right"].iter().zip(pins) {
            if let Some(id) = pin {
                entry.push(format!("{name}={id}"));
            }
        }
        entry
    }

    /// The request a recent comparison holds, if it is one of two revisions.
    pub fn from_recent(entry: &[String]) -> Option<Request> {
        let path = entry.first()?.strip_prefix(RECENT_MARK)?;
        let [left, right] = [entry.get(1)?, entry.get(2)?];
        Some(Request {
            path: PathBuf::from(path),
            left: left.clone(),
            right: right.clone(),
            scope: if entry.get(3).is_some_and(|s| s == "changed") {
                Scope::Changed
            } else {
                Scope::Full
            },
            merge_base: entry.iter().skip(4).any(|s| s == "merge-base"),
            provider: (entry.iter().skip(4))
                .find_map(|s| Provider::parse(s.strip_prefix("provider=")?))
                .unwrap_or_default(),
            repo: None,
            timeout: None,
            pinned: ["pin-left=", "pin-right="].map(|name| {
                (entry.iter().skip(4))
                    .find_map(|s| s.strip_prefix(name))
                    .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()))
                    .map(str::to_string)
            }),
        })
    }

    /// The two revisions to ask for on a command line, which has no room for the pinned commits
    /// beside the names: those commits, where there are any.
    pub fn pinned_specs(&self) -> [String; 2] {
        [0, 1].map(|i| resolvable(self, i))
    }

    /// The commit `rev` with its parent number `parent` (1 for the first parent).
    pub fn commit(path: PathBuf, rev: &str, parent: usize, scope: Scope) -> Request {
        let left = if parent <= 1 {
            format!("{rev}^")
        } else {
            format!("{rev}^{parent}")
        };
        Request {
            path,
            left,
            right: rev.to_string(),
            scope,
            ..Request::default()
        }
    }
}

impl Capture {
    /// The temporary folders holding the copies, to be kept as long as anything shows them.
    pub fn into_temps(self) -> Vec<tempfile::TempDir> {
        self._temps
    }

    /// The labels of the two panes; the right one says how many unchanged files were left out.
    pub fn labels(&self) -> [String; 2] {
        let mut right = self.sides[1].label.clone();
        if let Some(n) = self.unchanged_omitted {
            let note = crate::i18n::trf("revisions.unchanged_omitted", &[("n", n.to_string())]);
            right = format!("{right} — {note}");
        }
        [self.sides[0].label.clone(), right]
    }
}

fn label(spec: &str, info: &CommitInfo) -> String {
    let short = info.short();
    if spec.trim().eq_ignore_ascii_case(short) || info.id.starts_with(spec.trim()) {
        format!("{short} {}", info.subject)
    } else {
        format!("{} ({short}) {}", spec.trim(), info.subject)
    }
}

/// Makes every file under `dir` read-only, so a copy of a revision is not edited by mistake.
fn read_only(dir: &Path) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                if let Ok(m) = e.metadata() {
                    let mut p = m.permissions();
                    p.set_readonly(true);
                    let _ = std::fs::set_permissions(e.path(), p);
                }
            }
        }
    }
}

/// An empty folder standing for a side with nothing in it, named like `path`.
fn empty_side(path: &Path, folder: bool) -> Result<(tempfile::TempDir, PathBuf)> {
    let temp = tempfile::Builder::new()
        .prefix("oxidemerge-rev-")
        .tempdir()?;
    let name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "empty".into());
    let copy = temp.path().join(name);
    if folder {
        std::fs::create_dir(&copy)?;
    } else {
        std::fs::write(&copy, b"")?;
    }
    Ok((temp, copy))
}

/// The parent revision of a Git `<rev>^` / `<rev>^1` spec, when `rev` is a root commit.
/// Higher parents (`^2`, …) are not treated as empty — those fail to resolve instead.
fn root_commit_parent(path: &Path, spec: &str) -> Option<()> {
    let (rev, n) = spec.rsplit_once('^')?;
    let n: usize = if n.is_empty() { 1 } else { n.parse().ok()? };
    if n != 1 {
        return None;
    }
    let id = git::resolve_commit(path, rev).ok()?;
    let info = git::commit_info(path, &id).ok()?;
    info.parents.is_empty().then_some(())
}

/// Captures both revisions of `req`. Setting `cancel` stops the commands reading them, as
/// does the request's timeout passing; either way this fails, never giving two copies that
/// look the same.
pub fn capture(req: &Request, cancel: &AtomicBool) -> Result<Capture> {
    let limit = req.timeout.unwrap_or(CAPTURE_TIMEOUT);
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let timed_out = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            let start = Instant::now();
            while !done.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
                if start.elapsed() >= limit {
                    timed_out.store(true, Ordering::Relaxed);
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let result = capture_now(req, &stop);
        done.store(true, Ordering::Relaxed);
        result
    });
    // A capture that finished is kept, though the time ran out just as it did.
    if result.is_err() && timed_out.load(Ordering::Relaxed) {
        bail!(
            "stopped after {} seconds: the version control system did not finish",
            limit.as_secs_f32()
        );
    }
    if cancel.load(Ordering::Relaxed) {
        bail!("stopped");
    }
    result
}

/// A folder as it was in one revision, for a release baseline. The copy is removed when this is
/// dropped.
pub struct FolderAt {
    pub copy: PathBuf,
    /// What the revision was resolved to (see [`Capture::pins`]).
    pub pin: Option<String>,
    /// What of the revision could not be copied: submodules, links that lead out of the folder,
    /// and names not valid here.
    pub skipped: Vec<String>,
    _temp: tempfile::TempDir,
}

/// Folder `path` as it was in `rev` of `provider`.
pub fn folder_at(
    provider: Provider,
    path: &Path,
    rev: &str,
    cancel: &AtomicBool,
) -> Result<FolderAt> {
    let provider = provider.resolve(path);
    let missing = || format!("{} is not a folder in {rev}", path.display());
    let Some(vcs) = provider.vcs() else {
        use super::perforce;
        let path = perforce::one_path(path)?;
        let path = if perforce::is_depot_path(&path) {
            path
        } else {
            git::canonical_path(&path)?
        };
        let found = perforce::Found::at(&path, [rev], cancel)?;
        anyhow::ensure!(found.is_folder(&path)?, missing());
        let ([got], _) = found.copies(&path, false, cancel)?;
        return Ok(FolderAt {
            copy: got.copy,
            pin: None,
            skipped: got.skipped,
            _temp: got.temp,
        });
    };
    let path = git::canonical_path(path)?;
    let pin = if vcs == Vcs::Git {
        Some(git::resolve_commit(&path, rev)?)
    } else {
        vcs::pin(vcs, &path, rev, cancel)?
    };
    let at = match &pin {
        Some(pin) => vcs::at_pin(rev, pin),
        None => rev.to_string(),
    };
    let found = vcs::revision_node(vcs, &path, &at, cancel)?;
    anyhow::ensure!(found == Some(true), missing());
    let (temp, copy) = vcs::copy_revision(vcs, &path, &at, true, cancel)?;
    Ok(FolderAt {
        skipped: git::unexported(&copy),
        copy,
        pin,
        _temp: temp,
    })
}

/// What the copy of a side is without.
#[derive(Default)]
struct LeftOut {
    names: Vec<String>,
    /// What tells each of them from another state of it, where that is known: where a link leads,
    /// or a revision.
    held: BTreeMap<String, String>,
}

impl From<Vec<String>> for LeftOut {
    fn from(names: Vec<String>) -> LeftOut {
        LeftOut {
            names,
            ..LeftOut::default()
        }
    }
}

/// What at least one of the sides left out.
fn either(left_out: [&[String]; 2]) -> Vec<String> {
    let mut all = left_out.concat();
    all.sort();
    all.dedup();
    all
}

/// What only one of the sides left out, where the other has something else or nothing, and what
/// both left out and is known not to be the same.
fn known_to_differ(left_out: &[LeftOut; 2]) -> Vec<String> {
    let mut all = either([&left_out[0].names, &left_out[1].names]);
    all.retain(|name| {
        let [a, b] = left_out.each_ref().map(|side| {
            let there = side.names.contains(name);
            there.then(|| side.held.get(name))
        });
        a != b
    });
    all
}

impl Capture {
    /// The files that did not change, where they are known.
    #[cfg(test)]
    pub fn unchanged(&self) -> &[String] {
        &self.unchanged
    }

    /// Whether one of the two revisions has a file at `rel`, a path in the folder compared, also
    /// where the copies are without it. The files of the working tree do not count: an earlier
    /// report may be among them.
    pub fn has_file(&self, rel: &Path, cancel: &AtomicBool) -> Result<bool> {
        let names = |gone: &String| git::left_out_has(gone, rel);
        if self.unchanged.iter().any(names) {
            return Ok(true);
        }
        for (i, side) in self.sides.iter().enumerate() {
            if pseudo(&side.spec) == Some(WORKTREE) {
                continue;
            }
            let copied = std::fs::symlink_metadata(self.paths[i].join(rel));
            if copied.is_ok_and(|m| !m.is_dir()) || self.gone[i].iter().any(names) {
                return Ok(true);
            }
            // Of two commits, only what changed is captured.
            if let (Some(_), Some(commit)) = (self.unchanged_omitted, &side.commit) {
                if git::file_in_commit(&self.request.path, rel, &commit.id, cancel)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

/// The path `req` names: inside its repository when one is given.
fn requested_path(req: &Request) -> Result<PathBuf> {
    let Some(repo) = &req.repo else {
        return Ok(req.path.clone());
    };
    anyhow::ensure!(repo.is_dir(), "{}: not a folder", repo.display());
    let repo = git::dunce_canonical(repo)?;
    if super::perforce::is_depot_path(&req.path) {
        return Ok(req.path.clone());
    }
    let path = if req.path.as_os_str().is_empty() || req.path == Path::new(".") {
        repo.clone()
    } else if req.path.is_absolute() {
        req.path.clone()
    } else {
        repo.join(&req.path)
    };
    let abs = git::canonical_path(&path)?;
    anyhow::ensure!(
        abs.starts_with(&repo),
        "{} is not inside {}",
        path.display(),
        repo.display()
    );
    Ok(path)
}

fn capture_now(req: &Request, cancel: &AtomicBool) -> Result<Capture> {
    let path = requested_path(req)?;
    let provider = req.provider.resolve(req.repo.as_deref().unwrap_or(&path));
    if provider == Provider::Perforce {
        return capture_p4(
            &Request {
                path,
                ..req.clone()
            },
            cancel,
        );
    }
    // A file deleted from the working copy can still be compared between revisions.
    // The repository is found from the nearest folder that is still there.
    if !git::entry_present(&path) {
        let mut at = path.as_path();
        while !git::entry_present(at) {
            at = match at.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                Some(_) => Path::new("."),
                None => {
                    bail!("{}: not found in the working copy", path.display());
                }
            };
        }
    }
    // By its real name, so `.` is captured under the folder's own name. A final
    // symlink-to-file keeps its own path so INDEX / WORKTREE / commit exports agree.
    let req = &Request {
        path: git::canonical_path(&path)?,
        provider,
        ..req.clone()
    };
    let path = &req.path;
    let vcs = provider.vcs().expect("not Perforce");
    if vcs == Vcs::Git {
        return capture_git(req, cancel);
    }
    anyhow::ensure!(!req.merge_base, "--merge-base needs a Git repository");
    if vcs == Vcs::Subversion {
        git_only_parent(req)?;
    }
    for spec in [&req.left, &req.right] {
        anyhow::ensure!(
            !matches!(spec.trim(), INDEX | WORKTREE),
            "{} is a Git state",
            spec.trim()
        );
    }
    // Both sides at once here and below: most of the time goes into waiting for a program that
    // starts slowly, or for a server.
    let found = vcs::both(|i| {
        let spec = resolvable(req, i);
        let spec = vcs.rev_or_default(&spec);
        let pin = vcs::pin(vcs, path, spec, cancel)?;
        let rev = match &pin {
            Some(pin) => vcs::at_pin(spec, pin),
            None => spec.to_string(),
        };
        let node = vcs::revision_node(vcs, path, &rev, cancel)?;
        Ok((pin, rev, node))
    })?;
    let [(left_pin, left, left_node), (right_pin, right, right_node)] = found;
    let pins = [left_pin, right_pin];
    let revs = [left.as_str(), right.as_str()];
    // The working copy is not a side of this compare: a file or folder there now must not
    // hide what the two revisions have.
    let folder = vcs::same_node_shape(path, &[(revs[0], left_node), (revs[1], right_node)])?;
    let mut unchanged = Vec::new();
    let mut copies = None;
    if req.scope == Scope::Changed && [left_node, right_node] == [Some(true); 2] {
        match vcs::changed_between(vcs, path, revs, cancel) {
            Err(e) if cancel.load(Ordering::Relaxed) => return Err(e),
            // Two whole copies are compared instead. What is wrong with a revision is wrong with
            // that as well.
            Err(_) => {}
            Ok(between) => {
                copies = Some(between.copies.map(|(temp, copy)| (temp, copy, false)));
                unchanged = between.unchanged;
            }
        }
    }
    let copies = match copies {
        Some(copies) => copies,
        None => vcs::both(|i| {
            let rev = revs[i];
            if !folder && !vcs::revision_has_file(vcs, path, rev, cancel)? {
                let (temp, copy) = empty_side(path, false)?;
                return Ok((temp, copy, true));
            }
            let (temp, copy) = vcs::copy_revision(vcs, path, rev, folder, cancel)
                .with_context(|| format!("revision {rev}"))?;
            Ok((temp, copy, false))
        })?,
    };
    let mut temps = Vec::new();
    let mut paths = Vec::new();
    let mut sides = Vec::new();
    for (i, (temp, copy, empty)) in copies.into_iter().enumerate() {
        let spec = [&req.left, &req.right][i];
        let given = vcs.rev_or_default(spec.trim());
        let shown = match &pins[i] {
            Some(pin) if !pin.starts_with(given.trim_start_matches('r')) => {
                format!("{given} ({})", &pin[..pin.len().min(12)])
            }
            _ => given.to_string(),
        };
        temps.push(temp);
        paths.push(copy);
        sides.push(Side {
            spec: spec.clone(),
            commit: None,
            label: if empty {
                format!("{} @ {shown} (not there)", file_name(path))
            } else {
                format!("{} @ {shown}", file_name(path))
            },
            empty,
        });
    }
    let left_out = [&paths[0], &paths[1]].map(|copy| LeftOut {
        names: git::unexported(copy),
        held: git::unexported_links(copy),
    });
    let unchanged = (left_out, unchanged);
    finish(req, pins, sides, paths, temps, unchanged, cancel)
}

/// Refuses a commit compared with its parent (`--commit`, written `X^`) in Subversion or
/// Perforce, which do not read that syntax (Git and Mercurial do).
fn git_only_parent(req: &Request) -> Result<()> {
    anyhow::ensure!(
        parent_of_right(req).is_none(),
        "--commit needs Git or Mercurial; give --rev-left and --rev-right"
    );
    Ok(())
}

/// What the left side adds to the revision of the right one, `^` first, when it is a parent of
/// that one. Without a right side `^/tags/1.0` is a place in a Subversion repository instead.
fn parent_of_right(req: &Request) -> Option<&str> {
    let (left, right) = (req.left.trim(), req.right.trim());
    let rest = left.strip_prefix(right).filter(|_| !right.is_empty())?;
    rest.starts_with('^').then_some(rest)
}

fn file_name(path: &Path) -> String {
    if super::perforce::is_depot_path(path) {
        return super::perforce::depot_name(path);
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Both sides captured: with [`Scope::Changed`] the files the same on both sides are taken out and
/// counted, then both are made read-only. `left_out` is what each could not copy, and `unchanged`
/// the files known to be the same, which the copies are without already.
#[allow(clippy::too_many_arguments)]
fn finish(
    req: &Request,
    pins: [Option<String>; 2],
    sides: Vec<Side>,
    paths: Vec<PathBuf>,
    temps: Vec<tempfile::TempDir>,
    (left_out, unchanged): ([LeftOut; 2], Vec<String>),
    cancel: &AtomicBool,
) -> Result<Capture> {
    let [l, r]: [PathBuf; 2] = paths.try_into().expect("two sides");
    // One that did not change is only counted, also when a side tried to copy it for a link to it.
    let same: HashSet<&String> = unchanged.iter().collect();
    let left_out = left_out.map(|mut side| {
        side.names.retain(|name| !same.contains(name));
        side
    });
    let skipped_differ = known_to_differ(&left_out);
    let left_out = left_out.map(|side| side.names);
    let skipped = either([&left_out[0], &left_out[1]]);
    let gone = take_out([&l, &r], left_out)?;
    let unchanged = if req.scope == Scope::Changed && l.is_dir() && r.is_dir() {
        Some(prune_unchanged([&l, &r], unchanged)?)
    } else {
        // A file path (or a Perforce depot file) has nothing to prune; keep both sides whole.
        None
    };
    for t in &temps {
        read_only(t.path());
    }
    if cancel.load(Ordering::Relaxed) {
        bail!("stopped");
    }
    let [sl, sr]: [Side; 2] = sides.try_into().expect("two sides");
    Ok(Capture {
        sides: [sl, sr],
        paths: [l, r],
        unchanged_omitted: unchanged.as_ref().map(Vec::len),
        skipped,
        skipped_differ,
        gone,
        unchanged: unchanged.unwrap_or_default(),
        request: req.clone(),
        pins,
        _temps: temps,
    })
}

/// Takes what one side left out (relative to both copies) out of both, so that it is not shown as
/// being on the other side only. A folder ends with `/`, and a file under the same name stays, as
/// a file does under the name of a folder. Returns what each side has and its copy does not.
fn take_out(copies: [&Path; 2], left_out: [Vec<String>; 2]) -> Result<[Vec<String>; 2]> {
    use std::path::Component;
    let mut gone = left_out;
    if !copies.iter().all(|copy| copy.is_dir()) {
        return Ok(gone);
    }
    for name in &either([&gone[0], &gone[1]]) {
        let rel = Path::new(name.trim_end_matches('/'));
        let plain = rel.components().all(|c| matches!(c, Component::Normal(_)));
        if !plain || rel.as_os_str().is_empty() {
            continue;
        }
        let parents = || {
            let above = rel.ancestors().skip(1);
            above.filter(|parent| !parent.as_os_str().is_empty())
        };
        for (copy, gone) in copies.into_iter().zip(&mut gone) {
            let node = |at: &Path| std::fs::symlink_metadata(copy.join(at)).ok();
            if parents().any(|parent| node(parent).is_some_and(|m| m.is_symlink())) {
                continue;
            }
            match node(rel) {
                Some(m) if m.is_dir() && name.ends_with('/') => {
                    std::fs::remove_dir_all(copy.join(rel))?;
                    gone.push(name.clone());
                }
                Some(m) if !m.is_dir() && !name.ends_with('/') => {
                    std::fs::remove_file(copy.join(rel))?;
                    gone.push(name.clone());
                }
                _ => {}
            }
        }
        // A folder that held nothing else is not there on the side that left it out.
        for parent in parents() {
            let [a, b] = copies.map(|copy| copy.join(parent));
            match (a.is_dir(), b.is_dir()) {
                (true, false) => drop(std::fs::remove_dir(a)),
                (false, true) => drop(std::fs::remove_dir(b)),
                _ => {}
            }
        }
    }
    Ok(gone)
}

/// What to resolve for side `i`: its pinned commit, or for the parent side of a commit
/// compare (`X^`) the parent of the pinned `X`, or else the revision as written.
fn resolvable(req: &Request, i: usize) -> String {
    if let Some(pin) = &req.pinned[i] {
        return vcs::at_pin([&req.left, &req.right][i], pin);
    }
    let (left, right) = (req.left.trim(), req.right.trim());
    if let (0, Some(right_pin)) = (i, &req.pinned[1]) {
        if let Some(rest) = parent_of_right(req) {
            return format!("{right_pin}{rest}");
        }
    }
    [left, right][i].to_string()
}

/// Takes out of both `copies` every file that is byte for byte the same in both, or `known` to be
/// the same, identical symlinks (same target text), and the folders left empty by that; returns
/// which files are in neither copy, `known` or not. What a link leads to that is not the same stays
/// in both, as the compare follows that link.
fn prune_unchanged(copies: [&Path; 2], known: Vec<String>) -> Result<Vec<String>> {
    let mut same: BTreeSet<String> = known.into_iter().collect();
    // The files and links of each copy, and whether they are links.
    let mut entries = [BTreeMap::new(), BTreeMap::new()];
    for (copy, entries) in copies.into_iter().zip(&mut entries) {
        for entry in walkdir::WalkDir::new(copy) {
            let entry = entry?;
            let kind = entry.file_type();
            if kind.is_symlink() || kind.is_file() {
                let rel = entry.path().strip_prefix(copy).expect("in the copy");
                entries.insert(git::with_slashes(rel), kind.is_symlink());
            }
        }
    }
    for (name, link) in &entries[0] {
        let [a, b] = copies.map(|copy| copy.join(name));
        // By its path, as a file system that ignores capitals finds it.
        let other = std::fs::symlink_metadata(&b);
        let other = other.ok().filter(|_| !same.contains(name));
        let alike = match other.map(|m| m.file_type()) {
            Some(kind) if kind.is_symlink() => {
                *link && std::fs::read_link(&a)? == std::fs::read_link(&b)?
            }
            Some(kind) if kind.is_file() => !link && same_bytes(&a, &b)?,
            _ => false,
        };
        if alike {
            same.insert(name.clone());
        }
    }
    let mut led_to = BTreeSet::new();
    for (copy, entries) in copies.into_iter().zip(&entries) {
        let links = entries
            .iter()
            .filter(|(name, link)| **link && !same.contains(*name));
        for (name, _) in links {
            led_to.extend(led_through(copy, name)?);
        }
    }
    let mut made: Vec<&String> = Vec::new();
    for entries in &entries {
        for name in entries.keys().filter(|name| same.contains(*name)) {
            let [a, b] = copies.map(|copy| copy.join(name));
            let there = [&a, &b].map(|file| git::entry_present(file));
            if !led_to.contains(name) {
                for file in [&a, &b] {
                    remove_file_there(file)?;
                }
            } else if there != [true, true] {
                // One of them was copied for its link alone.
                let (from, to) = if there[0] { (&a, &b) } else { (&b, &a) };
                std::fs::create_dir_all(to.parent().context("no folder")?)?;
                #[cfg(unix)]
                if from.is_symlink() {
                    std::os::unix::fs::symlink(std::fs::read_link(from)?, to)?;
                    made.push(name);
                    continue;
                }
                std::fs::copy(from, to)?;
            }
        }
    }
    // One that leads nowhere in that copy is in none, as when all files are copied. Without it
    // another one may lead nowhere.
    loop {
        let before = made.len();
        for name in std::mem::take(&mut made) {
            let both = copies.map(|copy| copy.join(name));
            if both.iter().all(|link| link.exists()) {
                made.push(name);
                continue;
            }
            for link in &both {
                remove_file_there(link)?;
            }
        }
        if made.len() == before {
            break;
        }
    }
    for root in copies {
        remove_empty_folders(root);
    }
    let kept = |name: &String| led_to.contains(name) && git::entry_present(&copies[0].join(name));
    same.retain(|name| !kept(name));
    Ok(same.into_iter().collect())
}

/// Removes `file` if it is there.
fn remove_file_there(file: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The links and at last the file, relative to the folder `root`, that the link `name` in it leads
/// through, as far as they are in it.
fn led_through(root: &Path, name: &str) -> Result<Vec<String>> {
    use std::path::Component;
    let mut through = Vec::new();
    let mut at = PathBuf::new();
    let steps = |path: &Path| -> Vec<PathBuf> {
        let steps = path.components().rev();
        steps.map(|step| PathBuf::from(step.as_os_str())).collect()
    };
    // The next one last.
    let mut rest = steps(Path::new(name));
    while let Some(step) = rest.pop() {
        match step.components().next() {
            Some(Component::Normal(name)) => at.push(name),
            Some(Component::ParentDir) if at.pop() => continue,
            Some(Component::CurDir) => continue,
            _ => return Ok(through),
        }
        let link = std::fs::symlink_metadata(root.join(&at)).is_ok_and(|m| m.is_symlink());
        // As many as systems follow.
        if !link || through.len() > 40 {
            continue;
        }
        through.push(git::with_slashes(&at));
        rest.extend(steps(&std::fs::read_link(root.join(&at))?));
        at.pop();
    }
    through.push(git::with_slashes(&at));
    Ok(through)
}

fn same_bytes(a: &Path, b: &Path) -> Result<bool> {
    use std::io::Read;
    if std::fs::metadata(a)?.len() != std::fs::metadata(b)?.len() {
        return Ok(false);
    }
    let (mut fa, mut fb) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    let (mut ba, mut bb) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    loop {
        let n = fa.read(&mut ba)?;
        if n == 0 {
            return Ok(true);
        }
        fb.read_exact(&mut bb[..n])?;
        if ba[..n] != bb[..n] {
            return Ok(false);
        }
    }
}

/// Removes the folders under `root` (not `root` itself) that hold nothing.
fn remove_empty_folders(root: &Path) {
    for entry in walkdir::WalkDir::new(root)
        .min_depth(1)
        .contents_first(true)
        .into_iter()
        .flatten()
    {
        if entry.file_type().is_dir() {
            let _ = std::fs::remove_dir(entry.path());
        }
    }
}

/// With Perforce: each side read with `p4 print`, the path local in a workspace or in the
/// depot.
fn capture_p4(req: &Request, cancel: &AtomicBool) -> Result<Capture> {
    use super::perforce;
    anyhow::ensure!(!req.merge_base, "--merge-base needs a Git repository");
    git_only_parent(req)?;
    let path = perforce::one_path(&req.path)?;
    let path = if perforce::is_depot_path(&path) {
        path
    } else {
        git::canonical_path(&path)
            .with_context(|| format!("{}: not found in the workspace", req.path.display()))?
    };
    let req = &Request {
        path: path.clone(),
        provider: Provider::Perforce,
        ..req.clone()
    };
    let (mut temps, mut paths, mut sides) = (Vec::new(), Vec::new(), Vec::new());
    let mut left_out = [LeftOut::default(), LeftOut::default()];
    let specs = [&req.left[..], &req.right[..]];
    let found = perforce::Found::at(&path, specs, cancel)?;
    let (copies, unchanged) = if found.is_folder(&path)? {
        found.copies(&path, req.scope == Scope::Changed, cancel)?
    } else {
        let copy = |spec| {
            let suffix = perforce::rev_suffix(spec)?;
            perforce::file_at(&path, spec, cancel).with_context(|| format!("revision {suffix}"))
        };
        ([copy(specs[0])?, copy(specs[1])?], Vec::new())
    };
    for (i, got) in copies.into_iter().enumerate() {
        let suffix = perforce::rev_suffix(specs[i])?;
        let name = file_name(&path);
        sides.push(Side {
            spec: specs[i].to_owned(),
            commit: None,
            label: if got.missing {
                format!("{name}{suffix} (not there)")
            } else {
                format!("{name}{suffix}")
            },
            empty: got.missing,
        });
        left_out[i] = LeftOut {
            names: got.skipped,
            held: got.held,
        };
        paths.push(got.copy);
        temps.push(got.temp);
    }
    let unchanged = (left_out, unchanged);
    finish(req, [None, None], sides, paths, temps, unchanged, cancel)
}

/// What `path` is in commit `id`: a folder, a file, or not there.
fn git_commit_node(path: &Path, id: &str, cancel: &AtomicBool) -> Result<Option<bool>> {
    if git::tree_in_rev(path, id, cancel)? {
        Ok(Some(true))
    } else if git::path_in_rev(path, id, cancel)? {
        Ok(Some(false))
    } else {
        Ok(None)
    }
}

/// What `path` is in the index.
fn git_index_node(path: &Path, cancel: &AtomicBool) -> Result<Option<bool>> {
    if git::index_has_folder(path, cancel)? {
        Ok(Some(true))
    } else if git::index_has_file(path, cancel)? {
        Ok(Some(false))
    } else {
        Ok(None)
    }
}

fn pseudo(spec: &str) -> Option<&'static str> {
    match spec.trim() {
        INDEX => Some(INDEX),
        WORKTREE => Some(WORKTREE),
        _ => None,
    }
}

/// With Git, when a side is the index or the working tree: each side captured in full (a
/// commit with `git` itself, a state with [`git::export_index`] or [`git::export_worktree_as`]).
fn capture_git_states(req: &Request, cancel: &AtomicBool) -> Result<Capture> {
    anyhow::ensure!(
        !req.merge_base,
        "--merge-base compares two commits, not the index or the working tree"
    );
    let path = &req.path;
    let (mut temps, mut paths, mut sides) = (Vec::new(), Vec::new(), Vec::new());
    let mut left_out = [Vec::new(), Vec::new()];
    let mut pins = [None, None];
    let mut kinds = [None, None];
    for (i, spec) in [&req.left, &req.right].into_iter().enumerate() {
        kinds[i] = match pseudo(spec) {
            Some(INDEX) => git_index_node(path, cancel)?,
            Some(_) => vcs::node_on_disk(path),
            None => match git::resolve_commit(path, &resolvable(req, i)) {
                Ok(id) => git_commit_node(path, &id, cancel)?,
                Err(e) => return Err(e.context(format!("revision {}", spec.trim()))),
            },
        };
    }
    let folder = vcs::same_node_shape(
        path,
        &[(req.left.trim(), kinds[0]), (req.right.trim(), kinds[1])],
    )?;
    for (i, spec) in [&req.left, &req.right].into_iter().enumerate() {
        match pseudo(spec) {
            Some(state) => {
                let temp = tempfile::Builder::new()
                    .prefix("oxidemerge-rev-")
                    .tempdir()?;
                let export = if state == INDEX {
                    git::export_index_as(path, temp.path(), folder, cancel)?
                } else {
                    git::export_worktree_as(path, temp.path(), folder, cancel)?
                };
                let label = if state == INDEX {
                    crate::i18n::tr("revisions.index").to_string()
                } else if export.untracked > 0 {
                    crate::i18n::trf(
                        "revisions.worktree_untracked",
                        &[("n", export.untracked.to_string())],
                    )
                } else {
                    crate::i18n::tr("revisions.worktree").to_string()
                };
                sides.push(Side {
                    spec: spec.clone(),
                    commit: None,
                    label: if export.missing {
                        format!("{label} (not there)")
                    } else {
                        label
                    },
                    empty: export.missing,
                });
                left_out[i] = export.skipped;
                paths.push(export.copy);
                temps.push(temp);
            }
            None => {
                let id = git::resolve_commit(path, &resolvable(req, i))
                    .with_context(|| format!("revision {}", spec.trim()))?;
                let info = git::commit_info(path, &id)?;
                pins[i] = Some(info.id.clone());
                let absent = if folder {
                    !git::tree_in_rev(path, &info.id, cancel)?
                } else {
                    !git::path_in_rev(path, &info.id, cancel)?
                };
                let (temp, copy) = if absent {
                    empty_side(path, folder)?
                } else {
                    vcs::copy_revision(Vcs::Git, path, &info.id, folder, cancel)
                        .with_context(|| format!("revision {}", info.short()))?
                };
                let mut side_label = label(spec, &info);
                if absent && !side_label.contains("not there") {
                    side_label = format!("{side_label} (not there)");
                }
                sides.push(Side {
                    spec: spec.clone(),
                    label: side_label,
                    commit: Some(info),
                    empty: absent,
                });
                left_out[i] = git::unexported(&copy);
                paths.push(copy);
                temps.push(temp);
            }
        }
    }
    let state = |i: usize| match (pseudo([&req.left, &req.right][i]), &pins[i]) {
        (Some(INDEX), _) => Some(git::State::Index),
        (Some(_), _) => Some(git::State::Worktree),
        (None, id) => id.as_deref().map(git::State::Commit),
    };
    let differ = match (folder, state(0), state(1)) {
        (true, Some(a), Some(b)) => {
            let names = either([&left_out[0], &left_out[1]]);
            git::differing(path, [a, b], &names, cancel)?
        }
        _ => Vec::new(),
    };
    let left_out = left_out.map(LeftOut::from);
    let left_out = (left_out, Vec::new());
    let mut capture = finish(req, pins, sides, paths, temps, left_out, cancel)?;
    capture.skipped_differ = differ;
    Ok(capture)
}

fn capture_git(req: &Request, cancel: &AtomicBool) -> Result<Capture> {
    if pseudo(&req.left).is_some() || pseudo(&req.right).is_some() {
        return capture_git_states(req, cancel);
    }
    let path = &req.path;
    // Resolved before anything is read: a branch moving meanwhile cannot mix two states.
    let right_id = git::resolve_commit(path, &resolvable(req, 1))
        .with_context(|| format!("revision {}", req.right.trim()))?;
    let right = git::commit_info(path, &right_id)?;
    let mut left_pin = None;
    let (left_spec, left) = if req.merge_base {
        let left_id = git::resolve_commit(path, &resolvable(req, 0))
            .with_context(|| format!("revision {}", req.left.trim()))?;
        left_pin = Some(git::commit_info(path, &left_id)?.id);
        let base = git::merge_base(path, &left_id, &right_id)?.with_context(|| {
            format!(
                "{} and {} have no common ancestor",
                req.left.trim(),
                req.right.trim()
            )
        })?;
        (
            format!("merge-base({}, {})", req.left.trim(), req.right.trim()),
            Some(git::commit_info(path, &base)?),
        )
    } else {
        match git::resolve_commit(path, &resolvable(req, 0)) {
            Ok(id) => {
                let info = git::commit_info(path, &id)?;
                left_pin = Some(info.id.clone());
                (req.left.clone(), Some(info))
            }
            // The parent of a root commit: nothing.
            Err(_) if root_commit_parent(path, &resolvable(req, 0)).is_some() => {
                (req.left.clone(), None)
            }
            Err(e) => return Err(e.context(format!("revision {}", req.left.trim()))),
        }
    };
    let mut sides = [
        Side {
            label: match &left {
                Some(info) => label(&left_spec, info),
                None => format!("{} (empty)", left_spec.trim()),
            },
            spec: left_spec,
            empty: left.is_none(),
            commit: left.clone(),
        },
        Side {
            spec: req.right.clone(),
            label: label(&req.right, &right),
            commit: Some(right.clone()),
            empty: false,
        },
    ];
    let left_kind = match &left {
        Some(info) => git_commit_node(path, &info.id, cancel)?,
        None => None,
    };
    let folder = vcs::same_node_shape(
        path,
        &[
            (req.left.trim(), left_kind),
            (req.right.trim(), git_commit_node(path, &right.id, cancel)?),
        ],
    )?;
    let mut temps = Vec::new();
    // A file has nothing to leave out: changed scope compares the file itself, as
    // Subversion, Mercurial and Perforce do. The fast changed-files export is for folders.
    // Nor is it for one folder of two names, which are the same only on the disk.
    let changed = req.scope == Scope::Changed && folder;
    let apart = match &left {
        Some(left) if changed => git::written_apart(path, &left.id, &right.id)?,
        _ => false,
    };
    let mut unchanged = Vec::new();
    let (paths, unchanged_omitted, gone, skipped) = if changed && !apart {
        let name = path
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_else(|| "repository".into());
        let mut dests = Vec::new();
        for _ in 0..2 {
            let temp = tempfile::Builder::new()
                .prefix("oxidemerge-rev-")
                .tempdir()?;
            let copy = temp.path().join(&name);
            std::fs::create_dir(&copy)?;
            dests.push(copy);
            temps.push(temp);
        }
        let export = git::export_changed(
            path,
            left.as_ref().map(|i| i.id.as_str()),
            &right.id,
            [&dests[0], &dests[1]],
            cancel,
        )?;
        let [l, r]: [PathBuf; 2] = dests.try_into().expect("two sides");
        let gone = [export.skipped.clone(), export.skipped];
        let skipped = either([&gone[0], &gone[1]]);
        ([l, r], Some(export.unchanged_omitted), gone, skipped)
    } else {
        let mut paths = Vec::new();
        let export_side =
            |info: &Option<git::CommitInfo>| -> Result<(tempfile::TempDir, PathBuf, bool)> {
                match info {
                    Some(info) => {
                        // A path not in that commit: empty side, as INDEX / WORKTREE / Perforce do.
                        let absent = if folder {
                            !git::tree_in_rev(path, &info.id, cancel)?
                        } else {
                            !git::path_in_rev(path, &info.id, cancel)?
                        };
                        if absent {
                            let (temp, copy) = empty_side(path, folder)?;
                            Ok((temp, copy, true))
                        } else {
                            let (temp, copy) =
                                vcs::copy_revision(Vcs::Git, path, &info.id, folder, cancel)
                                    .with_context(|| format!("revision {}", info.short()))?;
                            Ok((temp, copy, false))
                        }
                    }
                    None => {
                        let (temp, copy) = empty_side(path, folder)?;
                        Ok((temp, copy, true))
                    }
                }
            };
        // Both sides at once: each is written into a folder of its own, and most of the time
        // goes into waiting on Git and on creating files.
        let infos = [left.clone(), Some(right.clone())];
        let exported: Vec<Result<(tempfile::TempDir, PathBuf, bool)>> = std::thread::scope(|s| {
            let started: Vec<_> = infos
                .iter()
                .map(|info| s.spawn(|| export_side(info)))
                .collect();
            started
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("the export of a revision failed")))
                })
                .collect()
        });
        for (i, side) in exported.into_iter().enumerate() {
            let (temp, copy, missing) = side?;
            if missing {
                sides[i].empty = true;
                if !sides[i].label.contains("empty") && !sides[i].label.contains("not there") {
                    sides[i].label = format!("{} (not there)", sides[i].label);
                }
            }
            temps.push(temp);
            paths.push(copy);
        }
        let [l, r]: [PathBuf; 2] = paths.try_into().expect("two sides");
        let left_out = [&l, &r].map(|copy| git::unexported(copy));
        let skipped = either([&left_out[0], &left_out[1]]);
        let gone = take_out([&l, &r], left_out)?;
        if changed {
            unchanged = prune_unchanged([&l, &r], Vec::new())?;
        }
        ([l, r], changed.then_some(unchanged.len()), gone, skipped)
    };
    let skipped_differ = match &left {
        Some(left) if folder => {
            let commits = [&left.id, &right.id].map(|id| git::State::Commit(id));
            git::differing(path, commits, &skipped, cancel)?
        }
        // Nothing is there on the left.
        _ => skipped.clone(),
    };
    for t in &temps {
        read_only(t.path());
    }
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        bail!("stopped");
    }
    Ok(Capture {
        sides,
        paths,
        unchanged_omitted,
        skipped,
        skipped_differ,
        gone,
        unchanged,
        request: req.clone(),
        pins: [left_pin, Some(right.id.clone())],
        _temps: temps,
    })
}

#[cfg(test)]
mod recent_tests {
    use super::*;

    #[test]
    fn a_recent_entry_captures_the_same_revisions_again() {
        let req = Request {
            path: PathBuf::from("/work/repo"),
            left: "v0.9.11".into(),
            right: "v0.9.12".into(),
            scope: Scope::Changed,
            merge_base: true,
            provider: Provider::Mercurial,
            ..Request::default()
        };
        let entry = req.recent_entry();
        assert_eq!(entry[0], "oxidemerge-revisions:/work/repo");
        let back = Request::from_recent(&entry).unwrap();
        assert_eq!(back.path, req.path);
        assert_eq!(
            (back.left.as_str(), back.right.as_str()),
            ("v0.9.11", "v0.9.12")
        );
        assert_eq!(back.scope, Scope::Changed);
        assert!(back.merge_base);
        assert_eq!(back.provider, Provider::Mercurial);
        let plain = Request {
            scope: Scope::Full,
            merge_base: false,
            ..req
        };
        let back = Request::from_recent(&plain.recent_entry()).unwrap();
        assert_eq!(back.scope, Scope::Full);
        assert!(!back.merge_base);
        // an entry from before providers were kept
        let old: Vec<String> = ["oxidemerge-revisions:/r", "a", "b", "full", "merge-base"]
            .map(String::from)
            .to_vec();
        let back = Request::from_recent(&old).unwrap();
        assert!(back.merge_base);
        assert_eq!(back.provider, Provider::Auto);
        assert!(Request::from_recent(&["/a".into(), "/b".into()]).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git_available() -> bool {
        Command::new("git").arg("--version").output().is_ok()
    }

    fn run(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        if args.first() == Some(&"init") {
            // Revisions are captured as git checks them out: as committed here, rather than
            // with the line endings a `core.autocrlf` of the machine's own settings gives them.
            run(dir, &["config", "core.autocrlf", "false"]);
        }
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A repository with three commits on main and one on a branch.
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        run(d, &["init", "-q"]);
        std::fs::create_dir(d.join("src")).unwrap();
        std::fs::write(d.join("src/a.txt"), "one\n").unwrap();
        std::fs::write(d.join("src/keep.txt"), "same\n").unwrap();
        std::fs::write(d.join("gone.txt"), "old\n").unwrap();
        run(d, &["add", "-A"]);
        run(d, &["commit", "-q", "-m", "first"]);
        run(d, &["tag", "v1"]);
        std::fs::write(d.join("src/a.txt"), "two\n").unwrap();
        std::fs::write(d.join("src/ünï.txt"), "new\n").unwrap();
        std::fs::remove_file(d.join("gone.txt")).unwrap();
        run(d, &["add", "-A"]);
        run(d, &["commit", "-q", "-m", "second"]);
        run(d, &["checkout", "-q", "-b", "topic", "v1"]);
        std::fs::write(d.join("src/keep.txt"), "topic\n").unwrap();
        run(d, &["commit", "-q", "-am", "on topic"]);
        run(d, &["checkout", "-q", "main"]);
        // the working copy differs from every commit
        std::fs::write(d.join("src/a.txt"), "uncommitted\n").unwrap();
        dir
    }

    fn files(root: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    stack.push(e.path());
                } else {
                    out.push(
                        e.path()
                            .strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn two_tags_of_a_folder_are_captured_in_full() {
        if !git_available() {
            return;
        }
        let r = repo();
        let req = Request {
            path: r.path().to_path_buf(),
            left: "v1".into(),
            right: "main".into(),
            ..Default::default()
        };
        let c = capture(&req, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            files(&c.paths[0]),
            ["gone.txt", "src/a.txt", "src/keep.txt"]
        );
        assert_eq!(
            files(&c.paths[1]),
            ["src/a.txt", "src/keep.txt", "src/ünï.txt"]
        );
        assert_eq!(
            std::fs::read_to_string(c.paths[1].join("src/a.txt")).unwrap(),
            "two\n"
        );
        assert!(c.sides[0].label.starts_with("v1 ("));
        assert_eq!(c.sides[1].commit.as_ref().unwrap().subject, "second");
        assert_eq!(c.unchanged_omitted, None);
        // read-only copies
        assert!(std::fs::metadata(c.paths[0].join("src/a.txt"))
            .unwrap()
            .permissions()
            .readonly());
        let kept = c.paths[0].clone();
        drop(c);
        assert!(!kept.exists());
    }

    #[test]
    fn only_changed_files_are_captured_and_the_rest_counted() {
        if !git_available() {
            return;
        }
        let r = repo();
        let req = Request {
            path: r.path().to_path_buf(),
            left: "v1".into(),
            right: "main".into(),
            scope: Scope::Changed,
            ..Default::default()
        };
        let c = capture(&req, &AtomicBool::new(false)).unwrap();
        assert_eq!(files(&c.paths[0]), ["gone.txt", "src/a.txt"]);
        assert_eq!(files(&c.paths[1]), ["src/a.txt", "src/ünï.txt"]);
        // src/keep.txt is the one unchanged file
        assert_eq!(c.unchanged_omitted, Some(1));
        // and in a subfolder only
        let sub = Request {
            path: r.path().join("src"),
            ..req
        };
        let c = capture(&sub, &AtomicBool::new(false)).unwrap();
        assert_eq!(files(&c.paths[0]), ["a.txt"]);
        assert_eq!(files(&c.paths[1]), ["a.txt", "ünï.txt"]);
        assert_eq!(c.unchanged_omitted, Some(1));
        // a folder nested deeper than one level: the copy is named `lib`, not `src/lib`
        let d = r.path();
        std::fs::create_dir_all(d.join("src/lib")).unwrap();
        std::fs::write(d.join("src/lib/x.txt"), "nested\n").unwrap();
        run(d, &["add", "src/lib/x.txt"]);
        run(d, &["commit", "-q", "-m", "nested"]);
        std::fs::write(d.join("src/lib/x.txt"), "changed\n").unwrap();
        run(d, &["commit", "-q", "-am", "nested change"]);
        let nested = Request {
            path: r.path().join("src/lib"),
            left: "HEAD~1".into(),
            right: "HEAD".into(),
            scope: Scope::Changed,
            ..Default::default()
        };
        let c = capture(&nested, &AtomicBool::new(false)).unwrap();
        assert_eq!(files(&c.paths[0]), ["x.txt"]);
        assert_eq!(files(&c.paths[1]), ["x.txt"]);
        assert_eq!(
            std::fs::read_to_string(c.paths[1].join("x.txt")).unwrap(),
            "changed\n"
        );
    }

    #[test]
    fn a_file_missing_from_one_revision_is_an_empty_side() {
        if !git_available() {
            return;
        }
        let r = repo();
        let c = capture(
            &req(&r.path().join("src/ünï.txt"), "v1", "main", Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(c.sides[0].empty && c.sides[0].label.contains("not there"));
        assert!(!c.sides[1].empty);
        assert_eq!(std::fs::read_to_string(&c.paths[1]).unwrap(), "new\n");
        assert_eq!(std::fs::read(&c.paths[0]).unwrap(), b"");

        // The working copy becoming a folder does not turn two file revisions into folders.
        let node = r.path().join("node");
        std::fs::write(&node, "one\n").unwrap();
        run(r.path(), &["add", "node"]);
        run(r.path(), &["commit", "-q", "-m", "node one"]);
        std::fs::write(&node, "two\n").unwrap();
        run(r.path(), &["commit", "-q", "-am", "node two"]);
        std::fs::remove_file(&node).unwrap();
        std::fs::create_dir(&node).unwrap();
        let c = capture(
            &req(&node, "HEAD~1", "HEAD", Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(c.paths[0].is_file() && c.paths[1].is_file());
        assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(&c.paths[1]).unwrap(), "two\n");
        // Changed scope has nothing to leave out of a file, and still compares it.
        let c = capture(
            &req(&node, "HEAD~1", "HEAD", Scope::Changed),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(c.paths[0].is_file() && c.paths[1].is_file());
        assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(&c.paths[1]).unwrap(), "two\n");

        // Deleted from the working copy after the second commit: the revisions still have it.
        let c = capture(
            &req(&r.path().join("gone.txt"), "v1", "main", Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "old\n");
        assert!(c.sides[1].empty && c.sides[1].label.contains("not there"));

        // A path that neither has is misspelled: two empty files would be identical.
        for right in ["main", INDEX] {
            let e = capture(
                &req(&r.path().join("gnoe.txt"), "v1", right, Scope::Full),
                &AtomicBool::new(false),
            )
            .unwrap_err();
            assert!(
                format!("{e:#}").contains(&format!("is in neither v1 nor {right}")),
                "{e:#}"
            );
        }

        // A file staged but not in HEAD compares with the index as an empty left side.
        let d = r.path();
        std::fs::write(d.join("fresh.txt"), "new\n").unwrap();
        run(d, &["add", "fresh.txt"]);
        let c = capture(
            &req(&d.join("fresh.txt"), "HEAD", INDEX, Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(c.sides[0].empty && c.sides[0].label.contains("not there"));
        assert_eq!(std::fs::read_to_string(&c.paths[1]).unwrap(), "new\n");
    }

    #[test]
    fn a_relative_missing_file_and_a_deleted_folder_still_compare() {
        if !git_available() {
            return;
        }
        let r = repo();
        let d = r.path();
        // Relative names resolve against the process folder; capture from the repository
        // with an absolute missing path covers the same ancestor walk, and a relative
        // name is checked through locate.
        let gone = d.join("gone.txt");
        assert_eq!(crate::core::git::locate(&gone).unwrap().1, "gone.txt");

        std::fs::remove_dir_all(d.join("src")).unwrap();
        let nested = d.join("src/a.txt");
        let c = capture(
            &req(&nested, "v1", "main", Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(&c.paths[1]).unwrap(), "two\n");

        let folder = d.join("src");
        let c = capture(
            &req(&folder, "v1", "main", Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(c.paths[0].is_dir() && c.paths[1].is_dir());
        assert_eq!(files(&c.paths[0]), ["a.txt", "keep.txt"]);
        assert_eq!(files(&c.paths[1]), ["a.txt", "keep.txt", "ünï.txt"]);

        let c = capture(
            &req(&folder, INDEX, WORKTREE, Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(c.paths[0].is_dir() && c.paths[1].is_dir());
        assert!(!files(&c.paths[0]).is_empty());
        assert!(files(&c.paths[1]).is_empty());

        // Deleted and committed: the index no longer has the folder, an older commit still does.
        run(d, &["checkout", "-q", "--", "src"]);
        run(d, &["rm", "-qr", "src"]);
        run(d, &["commit", "-q", "-m", "drop src"]);
        let c = capture(
            &req(&folder, INDEX, "HEAD~1", Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(c.paths[0].is_dir() && c.paths[1].is_dir());
        assert!(files(&c.paths[0]).is_empty());
        assert!(!files(&c.paths[1]).is_empty());
    }

    #[test]
    fn a_missing_path_outside_the_given_repository_is_refused() {
        if !git_available() {
            return;
        }
        let r = repo();
        let outside = tempfile::tempdir().unwrap();
        let missing = outside.path().join("gone.txt");
        let e = capture(
            &Request {
                path: missing,
                repo: Some(r.path().to_path_buf()),
                left: "v1".into(),
                right: "main".into(),
                ..Request::default()
            },
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(format!("{e:#}").contains("not inside"), "{e:#}");
    }

    #[test]
    fn a_tag_of_subversion_without_a_right_revision_is_no_commit_with_its_parent() {
        let request = |left: &str, right: &str| Request {
            left: left.into(),
            right: right.into(),
            ..Request::default()
        };
        assert!(git_only_parent(&request("^/tags/1.0", "")).is_ok());
        assert_eq!(resolvable(&request("^/tags/1.0", ""), 0), "^/tags/1.0");
        assert!(git_only_parent(&request("7^", "7")).is_err());
        let mut pinned = request("main^", "main");
        pinned.pinned[1] = Some("abc".into());
        assert_eq!(resolvable(&pinned, 0), "abc^");
    }

    #[test]
    fn a_commit_is_compared_with_its_parent_and_a_root_commit_with_nothing() {
        if !git_available() {
            return;
        }
        let r = repo();
        let c = capture(
            &Request::commit(r.path().to_path_buf(), "main", 1, Scope::Changed),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(c.sides[0].commit.as_ref().unwrap().subject, "first");
        assert_eq!(files(&c.paths[1]), ["src/a.txt", "src/ünï.txt"]);

        let c = capture(
            &Request::commit(r.path().to_path_buf(), "v1", 1, Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(c.sides[0].empty);
        assert!(files(&c.paths[0]).is_empty());
        assert_eq!(files(&c.paths[1]).len(), 3);
    }

    #[test]
    fn the_merge_base_of_two_branches_is_the_left_side() {
        if !git_available() {
            return;
        }
        let r = repo();
        let req = Request {
            path: r.path().to_path_buf(),
            left: "main".into(),
            right: "topic".into(),
            merge_base: true,
            scope: Scope::Changed,
            ..Request::default()
        };
        let c = capture(&req, &AtomicBool::new(false)).unwrap();
        assert_eq!(c.sides[0].commit.as_ref().unwrap().subject, "first");
        assert_eq!(files(&c.paths[1]), ["src/keep.txt"]);
    }

    #[test]
    fn a_single_file_is_captured_at_both_revisions() {
        if !git_available() {
            return;
        }
        let r = repo();
        let req = Request {
            path: r.path().join("src/a.txt"),
            left: "v1".into(),
            right: "HEAD".into(),
            ..Default::default()
        };
        let c = capture(&req, &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(&c.paths[1]).unwrap(), "two\n");
    }

    #[test]
    fn an_unknown_revision_is_an_error_never_an_empty_side() {
        if !git_available() {
            return;
        }
        let r = repo();
        for (left, right) in [("nope", "main"), ("main", "nope"), ("--all", "main")] {
            let req = Request {
                path: r.path().to_path_buf(),
                left: left.into(),
                right: right.into(),
                ..Default::default()
            };
            assert!(
                capture(&req, &AtomicBool::new(false)).is_err(),
                "{left} {right}"
            );
        }
        // a non-root commit's missing second parent is an error too
        let req = Request::commit(r.path().to_path_buf(), "main", 2, Scope::Full);
        assert!(capture(&req, &AtomicBool::new(false)).is_err());
        // a root commit's second parent is an error, not an empty side
        let req = Request::commit(r.path().to_path_buf(), "v1", 2, Scope::Full);
        assert!(capture(&req, &AtomicBool::new(false)).is_err());
    }

    fn req(path: &Path, left: &str, right: &str, scope: Scope) -> Request {
        Request {
            path: path.to_path_buf(),
            left: left.into(),
            right: right.into(),
            scope,
            ..Request::default()
        }
    }

    fn lines(text: &str) -> Vec<String> {
        let mut v: Vec<String> = text.lines().map(str::to_string).collect();
        v.sort();
        v
    }

    #[test]
    fn the_index_and_the_working_tree_compare_as_git_itself_sees_them() {
        if !git_available() {
            return;
        }
        let r = repo();
        let d = r.path();
        // staged: a change, a new file and a delete; then a change not staged and an untracked file
        std::fs::write(d.join("src/a.txt"), "staged\n").unwrap();
        std::fs::write(d.join("src/added.txt"), "added\n").unwrap();
        run(d, &["add", "src/a.txt", "src/added.txt"]);
        run(d, &["rm", "-q", "--cached", "src/keep.txt"]);
        std::fs::write(d.join("src/a.txt"), "not staged\n").unwrap();
        std::fs::write(d.join("src/new.txt"), "untracked\n").unwrap();
        std::fs::write(d.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(d.join("src/skip.log"), "ignored\n").unwrap();

        // HEAD against the index: what `git diff --cached` lists
        let c = capture(
            &req(d, "HEAD", INDEX, Scope::Changed),
            &AtomicBool::new(false),
        )
        .unwrap();
        let native = lines(&run(
            d,
            &[
                "-c",
                "core.quotepath=false",
                "diff",
                "--cached",
                "--name-only",
                "--no-renames",
            ],
        ));
        let mut got: Vec<String> = files(&c.paths[0])
            .into_iter()
            .chain(files(&c.paths[1]))
            .collect();
        got.sort();
        got.dedup();
        assert_eq!(got, native);
        assert_eq!(
            std::fs::read_to_string(c.paths[1].join("src/a.txt")).unwrap(),
            "staged\n"
        );
        // the staged delete: in HEAD, not in the index
        assert!(c.paths[0].join("src/keep.txt").exists());
        assert!(!c.paths[1].join("src/keep.txt").exists());
        assert_eq!(c.sides[1].label, crate::i18n::tr("revisions.index"));
        assert!(c.sides[0].commit.is_some() && c.sides[1].commit.is_none());

        // the index against the working tree: `git diff` and the untracked files, not ignored
        let c = capture(
            &req(d, INDEX, WORKTREE, Scope::Changed),
            &AtomicBool::new(false),
        )
        .unwrap();
        let mut native = lines(&run(
            d,
            &[
                "-c",
                "core.quotepath=false",
                "diff",
                "--name-only",
                "--no-renames",
            ],
        ));
        native.extend(lines(&run(
            d,
            &[
                "-c",
                "core.quotepath=false",
                "ls-files",
                "--others",
                "--exclude-standard",
            ],
        )));
        // keep.txt is deleted from the index but still on disk: untracked now
        native.sort();
        native.dedup();
        let mut got: Vec<String> = files(&c.paths[0])
            .into_iter()
            .chain(files(&c.paths[1]))
            .collect();
        got.sort();
        got.dedup();
        assert_eq!(got, native);
        assert!(
            !got.iter().any(|f| f.ends_with(".log")),
            "ignored files stay out"
        );
        assert!(c.sides[1].label.contains('3'), "{}", c.sides[1].label);
        assert!(c
            .paths
            .iter()
            .all(|p| p.file_name().unwrap() == d.file_name().unwrap()));

        // one file
        let c = capture(
            &req(&d.join("src/a.txt"), INDEX, WORKTREE, Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "staged\n");
        assert_eq!(
            std::fs::read_to_string(&c.paths[1]).unwrap(),
            "not staged\n"
        );
        // the one file deleted from the index: an empty side that says so
        let c = capture(
            &req(&d.join("src/keep.txt"), "HEAD", INDEX, Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "same\n");
        assert!(c.sides[1].empty && c.sides[1].label.contains("not there"));
        // a state is not a commit to find a merge base of
        let mb = Request {
            merge_base: true,
            ..req(d, INDEX, "HEAD", Scope::Full)
        };
        assert!(capture(&mb, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn a_conflicted_index_file_is_captured() {
        if !git_available() {
            return;
        }
        let r = tempfile::tempdir().unwrap();
        let d = r.path();
        run(d, &["init", "-q"]);
        std::fs::write(d.join("f.txt"), "base\n").unwrap();
        run(d, &["add", "f.txt"]);
        run(d, &["commit", "-q", "-m", "first"]);
        run(d, &["checkout", "-q", "-b", "topic"]);
        std::fs::write(d.join("f.txt"), "theirs\n").unwrap();
        run(d, &["commit", "-q", "-am", "topic"]);
        run(d, &["checkout", "-q", "-"]);
        std::fs::write(d.join("f.txt"), "ours\n").unwrap();
        run(d, &["commit", "-q", "-am", "ours"]);
        // The same identity as `run`: a machine with no Git name cannot finish a merge,
        // and that failure is not a conflict.
        let merge = Command::new("git")
            .current_dir(d)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "merge",
                "topic",
            ])
            .output()
            .unwrap();
        assert!(!merge.status.success(), "expected a merge conflict");
        assert!(
            !run(d, &["ls-files", "-u", "f.txt"]).is_empty(),
            "expected an unmerged index: {}",
            String::from_utf8_lossy(&merge.stderr)
        );
        let c = capture(
            &req(&d.join("f.txt"), INDEX, WORKTREE, Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(!c.sides[0].empty, "{}", c.sides[0].label);
        assert!(c.paths[0].is_file());
        let left = std::fs::read_to_string(&c.paths[0]).unwrap();
        assert_eq!(left, "ours\n", "{left}");
        let right = std::fs::read_to_string(&c.paths[1]).unwrap();
        assert!(right.contains("<<<<<<<"), "{right}");
        let folder = capture(
            &req(d, INDEX, WORKTREE, Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(folder.paths[0].join("f.txt").is_file());
        assert!(folder.paths[1].join("f.txt").is_file());
    }

    #[test]
    fn changed_files_agree_with_git_across_renames_binaries_and_a_detached_head() {
        if !git_available() {
            return;
        }
        let r = repo();
        let d = r.path();
        run(d, &["mv", "src/keep.txt", "src/moved.txt"]);
        std::fs::write(d.join("blob.bin"), [0u8, 159, 146, 150, 255, 0]).unwrap();
        run(d, &["add", "-A"]);
        run(d, &["commit", "-q", "-m", "third"]);
        run(d, &["checkout", "-q", "--detach", "HEAD"]);
        for (left, right) in [("v1", "HEAD"), ("v1", "topic"), ("topic", "HEAD")] {
            let full = capture(&req(d, left, right, Scope::Full), &AtomicBool::new(false)).unwrap();
            let changed = capture(
                &req(d, left, right, Scope::Changed),
                &AtomicBool::new(false),
            )
            .unwrap();
            let native = lines(&run(
                d,
                &[
                    "-c",
                    "core.quotepath=false",
                    "diff",
                    "--name-only",
                    "--no-renames",
                    left,
                    right,
                ],
            ));
            let mut got: Vec<String> = files(&changed.paths[0])
                .into_iter()
                .chain(files(&changed.paths[1]))
                .collect();
            got.sort();
            got.dedup();
            assert_eq!(got, native, "{left}..{right}");
            // what was left out is what is the same on both sides of the full capture
            let both: std::collections::BTreeSet<String> = files(&full.paths[0])
                .into_iter()
                .chain(files(&full.paths[1]))
                .collect();
            assert_eq!(
                changed.unchanged_omitted,
                Some(both.len() - native.len()),
                "{left}..{right}"
            );
        }
        let c = capture(
            &req(&d.join("blob.bin"), "HEAD", "HEAD", Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(&c.paths[1]).unwrap(),
            [0u8, 159, 146, 150, 255, 0]
        );
    }

    #[test]
    fn a_stopped_or_timed_out_capture_fails_rather_than_compare_as_empty() {
        if !git_available() {
            return;
        }
        let r = repo();
        let stop = AtomicBool::new(true);
        let e = capture(&req(r.path(), "v1", "main", Scope::Full), &stop).unwrap_err();
        assert!(format!("{e:#}").contains("stopped"), "{e:#}");
        // the timeout: see `signing_in_and_a_slow_server_are_said_plainly`, with a server that
        // does not answer
    }

    #[test]
    fn the_repository_and_system_can_be_named() {
        if !git_available() {
            return;
        }
        let r = repo();
        // a path relative to the repository given
        let named = Request {
            repo: Some(r.path().to_path_buf()),
            ..req(Path::new("src/a.txt"), "v1", "main", Scope::Full)
        };
        let c = capture(&named, &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "one\n");
        assert_eq!(c.request.provider, Provider::Git);
        // nothing outside it
        let outside = tempfile::tempdir().unwrap();
        let escaped = Request {
            repo: Some(r.path().join("src")),
            ..req(outside.path(), "v1", "main", Scope::Full)
        };
        assert!(capture(&escaped, &AtomicBool::new(false)).is_err());
        // a system named that the path is not in: an error, not a guess
        let wrong = Request {
            provider: Provider::Mercurial,
            ..req(r.path(), "0", "1", Scope::Full)
        };
        assert!(capture(&wrong, &AtomicBool::new(false)).is_err());
        // a commit with its parent is Git's or Mercurial's, not Subversion's
        let parent = Request {
            provider: Provider::Subversion,
            ..Request::commit(r.path().to_path_buf(), "1", 1, Scope::Full)
        };
        let e = capture(&parent, &AtomicBool::new(false)).unwrap_err();
        assert!(format!("{e:#}").contains("--commit"), "{e:#}");
    }

    #[test]
    fn paths_and_revisions_reach_git_as_given_never_through_a_shell() {
        if !git_available() {
            return;
        }
        let outer = tempfile::tempdir().unwrap();
        // Windows allows no double quote in a name; the shell's other characters it does.
        let name = if cfg!(windows) {
            "it's a repo $HOME `x` ; -n"
        } else {
            "it's a \"repo\" $HOME `x` ; -n"
        };
        let d = outer.path().join(name);
        std::fs::create_dir(&d).unwrap();
        run(&d, &["init", "-q"]);
        std::fs::write(d.join("-dash file.txt"), "one\n").unwrap();
        run(&d, &["add", "-A"]);
        run(&d, &["commit", "-q", "-m", "first"]);
        std::fs::write(d.join("-dash file.txt"), "two\n").unwrap();
        run(&d, &["commit", "-q", "-am", "second"]);
        let c = capture(
            &req(&d.join("-dash file.txt"), "HEAD~1", "HEAD", Scope::Full),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(&c.paths[1]).unwrap(), "two\n");
        // a revision that would be an option, or a shell's, is refused or not found
        for rev in ["--output=/tmp/x", "HEAD; rm -rf x", "$(id)"] {
            assert!(capture(&req(&d, rev, "HEAD", Scope::Full), &AtomicBool::new(false)).is_err());
        }
    }

    #[test]
    fn mercurial_captures_changed_files_only_too() {
        if Command::new("hg").arg("--version").output().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let hg = |args: &[&str]| {
            let out = Command::new("hg")
                .current_dir(d)
                .env("HGPLAIN", "1")
                .env("HGRCPATH", "")
                .args(["--config", "ui.username=t"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        hg(&["init"]);
        std::fs::write(d.join("a.txt"), "one\n").unwrap();
        std::fs::write(d.join("same.txt"), "same\n").unwrap();
        hg(&["add", "a.txt", "same.txt"]);
        hg(&["commit", "-m", "first"]);
        std::fs::write(d.join("a.txt"), "two\n").unwrap();
        std::fs::write(d.join("b.txt"), "new\n").unwrap();
        hg(&["add", "b.txt"]);
        hg(&["commit", "-m", "second"]);
        let c = capture(&req(d, "0", "1", Scope::Changed), &AtomicBool::new(false)).unwrap();
        assert_eq!(files(&c.paths[0]), ["a.txt"]);
        assert_eq!(files(&c.paths[1]), ["a.txt", "b.txt"]);
        assert_eq!(c.unchanged_omitted, Some(1));
        assert_eq!(c.request.provider, Provider::Mercurial);
    }
}

#[cfg(all(test, unix))]
mod perforce_tests {
    use super::*;
    use crate::core::perforce::PROGRAM;
    use std::os::unix::fs::PermissionsExt;

    /// A stand-in `p4` with a depot of two changelists and a label: change 1 adds a.txt,
    /// gone.txt and sub/x@y.txt; change 2 edits a.txt, deletes gone.txt and adds b.txt; label
    /// `rel` is change 1. It logs every command it is given.
    fn stub(dir: &Path, extra: &str) -> PathBuf {
        let depot = dir.join("depot");
        std::fs::create_dir_all(&depot).unwrap();
        for (name, text) in [
            ("a.txt#1", "one\n"),
            ("a.txt#2", "two\n"),
            ("gone.txt#1", "old\n"),
            ("b.txt#1", "new\n"),
            ("sub_x%40y.txt#1", "at\n"),
        ] {
            std::fs::write(depot.join(name), text).unwrap();
        }
        let rec = |f: &str, rev: u32, action: &str| {
            format!("... depotFile //depot/proj/{f}\\n... rev {rev}\\n... action {action}\\n\\n")
                .replace('%', "%%")
        };
        let one = [
            rec("a.txt", 1, "add"),
            rec("gone.txt", 1, "add"),
            rec("sub/x%40y.txt", 1, "add"),
        ]
        .concat();
        let two = [
            rec("a.txt", 2, "edit"),
            rec("b.txt", 1, "add"),
            rec("gone.txt", 2, "delete"),
            rec("sub/x%40y.txt", 1, "add"),
        ]
        .concat();
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> "{log}"
{extra}
[ "$1" = -ztag ] && shift
cmd=$1; shift
case "$cmd" in
where)
  while [ $# -gt 0 ]; do
    case "$1" in
    //depot/proj/*)
      rest=${{1#//depot/proj/}}
      rest=$(printf '%s' "$rest" | sed 's/%40/@/g; s/%23/#/g; s/%2A/*/g; s/%2a/*/g; s/%25/%/g')
      printf '... depotFile %s\n... clientFile //ws/proj/%s\n... path %s/%s\n\n' "$1" "$rest" "{ws}" "$rest" ;;
    *)
      printf '... depotFile //depot/proj\n... clientFile //ws/proj\n... path %s\n\n' "$1" ;;
    esac
    shift
  done ;;
files)
  case "$1" in
  //depot/proj/...@1|//depot/proj/...@rel) printf '{one}' ;;
  //depot/proj/...@2|//depot/proj/...#head) printf '{two}' ;;
  //depot/proj/a.txt@1) printf '{a1}' ;;
  //depot/proj/a.txt@2) printf '{a2}' ;;
  //depot/proj/b.txt@1) echo "$1 - no file(s) at that changelist number." >&2 ;;
  //depot/proj/b.txt@2025/01/01) echo "$1 - no file(s) as of that date." >&2 ;;
  //depot/proj/b.txt@2) printf '{b1}' ;;
  //depot/proj/b.txt#9) echo "$1 - no file(s) at that revision." >&2 ;;
  //*) echo "$1 - no such file(s)." >&2; exit 1 ;;
  */...@1|*/...@rel) printf '{one}' ;;
  */...@2|*/...#head) printf '{two}' ;;
  *) echo "$1 - no such file(s)." >&2; exit 1 ;;
  esac ;;
print)
  dest=
  while [ $# -gt 0 ]; do
    case "$1" in
      -q) shift ;;
      -o) dest=$2; shift 2 ;;
      *) break ;;
    esac
  done
  f=$(echo "$1" | sed 's#^//depot/proj/##; s#/#_#g')
  if [ -n "$dest" ]; then
    # The name as it is, its escapes too; a wildcard has to match one in the file's name.
    case "$dest" in *'*'*|*...*) echo "Incompatible wildcards" >&2; exit 1 ;; esac
    cat "{depot}/$f" > "$dest" || exit 1
  else
    cat "{depot}/$f" || exit 1
  fi ;;
*) echo "unexpected $cmd" >&2; exit 1 ;;
esac
"#,
            log = dir.join("log").display(),
            depot = depot.display(),
            ws = dir.join("ws").display(),
            a1 = rec("a.txt", 1, "add"),
            a2 = rec("a.txt", 2, "edit"),
            b1 = rec("b.txt", 1, "add"),
        );
        let p = dir.join("p4");
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn with_stub<T>(extra: &str, f: impl FnOnce(&Path) -> T) -> T {
        let temp = tempfile::tempdir().unwrap();
        // As the program names a folder of the workspace.
        let dir = std::fs::canonicalize(temp.path()).unwrap();
        let p = stub(&dir, extra);
        PROGRAM.with(|s| *s.borrow_mut() = Some(p));
        let out = f(&dir);
        PROGRAM.with(|s| *s.borrow_mut() = None);
        out
    }

    fn p4_req(path: &str, left: &str, right: &str, scope: Scope) -> Request {
        Request {
            path: PathBuf::from(path),
            left: left.into(),
            right: right.into(),
            scope,
            provider: Provider::Perforce,
            ..Request::default()
        }
    }

    /// What `p4` was told to print, in the order of the names.
    fn printed(dir: &Path) -> Vec<String> {
        let log = std::fs::read_to_string(dir.join("log")).unwrap();
        let printed = log.lines().filter(|line| line.starts_with("print"));
        let specs = printed.filter_map(|line| line.rsplit(' ').next());
        let mut specs: Vec<String> = specs.map(str::to_owned).collect();
        specs.sort();
        specs
    }

    /// A file that is at the same number on both sides is the same, and is not read.
    #[test]
    fn files_at_the_same_number_are_not_printed() {
        for path in ["//depot/proj", "ws"] {
            with_stub("", |dir| {
                let there = dir.join("ws");
                std::fs::create_dir_all(&there).unwrap();
                let path = if path.starts_with("//") {
                    path
                } else {
                    there.to_str().unwrap()
                };
                let never = AtomicBool::new(false);
                let got = capture(&p4_req(path, "1", "2", Scope::Changed), &never).unwrap();
                let read = |i: usize, name: &str| std::fs::read(got.paths[i].join(name)).ok();
                assert_eq!(read(0, "a.txt").unwrap(), b"one\n");
                assert_eq!(read(1, "a.txt").unwrap(), b"two\n");
                assert_eq!(read(0, "gone.txt").unwrap(), b"old\n");
                assert_eq!(read(1, "b.txt").unwrap(), b"new\n");
                assert_eq!([0, 1].map(|i| read(i, "sub/x@y.txt")), [None, None]);
                assert_eq!(got.unchanged(), ["sub/x@y.txt"]);
                assert_eq!(got.unchanged_omitted, Some(1));
                assert!(got.skipped.is_empty(), "{:?}", got.skipped);
                assert_eq!(
                    printed(dir),
                    ["a.txt#1", "a.txt#2", "b.txt#1", "gone.txt#1"]
                        .map(|f| format!("//depot/proj/{f}"))
                );
                // Everything is read when all files are asked for.
                capture(&p4_req(path, "1", "2", Scope::Full), &never).unwrap();
                assert_eq!(printed(dir).len(), 4 + 6);
            });
        }
    }

    /// A link that changed is followed to a file that did not, which is read for it.
    #[test]
    fn what_a_changed_perforce_link_leads_to_is_printed() {
        // `a.txt` is a link: to `gone.txt`, then to the file in the folder.
        let extra = r#"case "$*" in
*print*a.txt#1) while [ "$1" != -o ]; do shift; done; ln -s gone.txt "$2"; exit ;;
*print*a.txt#2) while [ "$1" != -o ]; do shift; done; ln -s sub/x@y.txt "$2"; exit ;;
esac"#;
        with_stub(extra, |dir| {
            let never = AtomicBool::new(false);
            let request = p4_req("//depot/proj", "1", "2", Scope::Changed);
            let got = capture(&request, &never).unwrap();
            let read = |i: usize, name: &str| std::fs::read(got.paths[i].join(name)).ok();
            assert_eq!(read(0, "a.txt").unwrap(), b"old\n");
            assert_eq!(read(1, "a.txt").unwrap(), b"at\n");
            // On both sides, else it was shown as being on one only.
            assert_eq!(
                [0, 1].map(|i| read(i, "sub/x@y.txt").unwrap()),
                [b"at\n", b"at\n"]
            );
            assert_eq!(got.unchanged_omitted, Some(0));
            assert_eq!(printed(dir).len(), 5, "{:?}", printed(dir));
        });
    }

    #[test]
    fn a_depot_folder_is_a_release_baseline() {
        use crate::core::baseline::{self, BaselineSpec, Category};
        with_stub("", |_| {
            let never = AtomicBool::new(false);
            let read = |spec: &str| {
                let spec = BaselineSpec::parse(spec).unwrap();
                baseline::capture(&spec, &Default::default(), "*", &never, &Default::default())
            };
            let left = read("p4:rel://depot/proj").unwrap();
            let right = read("p4:2://depot/proj").unwrap();
            assert!(left.files.contains_key("sub/x@y.txt"));
            assert!(left.metadata.working_tree.contains("committed"));
            let summary = baseline::compare(&left, &right, &[], &never).unwrap();
            let of = |path: &str| {
                let change = summary.changes.iter().find(|c| c.path == path);
                change.map(|c| c.category.clone())
            };
            assert!(matches!(of("a.txt"), Some(Category::Modified)));
            assert!(matches!(of("b.txt"), Some(Category::Added)));
            // A file is not a folder, and says so rather than be an empty baseline.
            let file = read("p4:2://depot/proj/a.txt").err().unwrap().to_string();
            assert!(file.contains("not a folder in 2"), "{file}");
        });
    }

    /// A real Perforce server in `dir`, run by `p4` itself for each command, and what runs that
    /// `p4`: change 1 adds files with odd names, a link and one that change 2 deletes, and label
    /// `rel` is change 1. None where Perforce is not installed.
    fn server(dir: &Path) -> Option<PathBuf> {
        let there = |program: &str| std::process::Command::new(program).arg("-V").output();
        if !["p4", "p4d"].map(there).iter().all(|out| out.is_ok()) {
            eprintln!("Perforce is not installed; skipped");
            return None;
        }
        let ws = dir.join("ws");
        std::fs::create_dir_all(dir.join("root")).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        let program = client(dir, "p4", "tickets");
        // What to type at the password prompts of a server that is gone with the test.
        let word = "Only-for-this-test-1\n";
        let ok = |args: &[&str], typed: &str| -> String {
            use std::io::Write;
            let mut run = std::process::Command::new(&program)
                .args(args)
                .current_dir(&ws)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let _ = run.stdin.take().unwrap().write_all(typed.as_bytes());
            let out = run.wait_with_output().unwrap();
            let told = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "p4 {args:?}: {told}");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        ok(&["passwd"], &word.repeat(2));
        ok(&["login"], word);
        let spec = format!("Client: ws\nOwner: tester\nRoot: {}\nView:\n", ws.display());
        ok(&["client", "-i"], &(spec + "\t//depot/... //ws/...\n"));
        let write = |name: &str, text: &str| {
            let to = ws.join("proj").join(name);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, text).unwrap();
        };
        for name in ODD_NAMES {
            write(name, "at\n");
        }
        write("a.txt", "one\n");
        write("gone.txt", "old\n");
        std::os::unix::fs::symlink("/etc/hosts", ws.join("proj/outside")).unwrap();
        let mut add = vec!["add", "-f", "proj/a.txt", "proj/gone.txt", "proj/outside"];
        let odd = ODD_NAMES.map(|name| format!("proj/{name}"));
        add.extend(odd.iter().map(String::as_str));
        ok(&add, "");
        ok(&["submit", "-d", "first"], "");
        ok(&["tag", "-l", "rel", "//depot/proj/..."], "");
        ok(&["edit", "proj/a.txt"], "");
        ok(&["delete", "proj/gone.txt"], "");
        write("a.txt", "two\n");
        write("b.txt", "new\n");
        ok(&["add", "proj/b.txt"], "");
        ok(&["submit", "-d", "second"], "");
        Some(program)
    }

    const ODD_NAMES: [&str; 4] = ["sub/x@y.txt", "sub/n#1.txt", "sub/50%.txt", "a b/é 中.txt"];

    /// `p4` for the server in `dir`, which signs in with the tickets of that name.
    fn client(dir: &Path, name: &str, tickets: &str) -> PathBuf {
        let at = |name: &str| dir.join(name).display().to_string();
        let script = format!(
            "#!/bin/sh\nexport P4PORT='rsh:p4d -r {} -L {} -i'\nexport P4TICKETS='{}' \
             P4TRUST='{}' P4ENVIRO=/dev/null P4CONFIG= P4USER=tester P4CLIENT=ws\n\
             exec p4 \"$@\"\n",
            at("root"),
            at("log"),
            at(tickets),
            at("trust"),
        );
        let program = dir.join(name);
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// What the stand-in above is taken to do, with the programs of Perforce themselves.
    #[test]
    fn a_real_server_gives_its_folders_and_files_at_each_revision() {
        // The way a socket or a folder link is spelled must not matter to `p4 where`.
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().canonicalize().unwrap();
        let Some(program) = server(&d) else {
            return;
        };
        let use_client = |p: Option<PathBuf>| PROGRAM.with(|s| *s.borrow_mut() = p);
        use_client(Some(program));
        let never = AtomicBool::new(false);
        let run = |path: &str, sides: [&str; 2], scope: Scope| {
            capture(&p4_req(path, sides[0], sides[1], scope), &never)
        };
        let local = d.join("ws/proj").display().to_string();
        let mut before: Vec<String> = ODD_NAMES.map(String::from).to_vec();
        before.extend(["a.txt".into(), "gone.txt".into()]);
        before.sort();
        let mut after: Vec<String> = ODD_NAMES.map(String::from).to_vec();
        after.extend(["a.txt".into(), "b.txt".into()]);
        after.sort();
        for path in ["//depot/proj", &local] {
            for sides in [["1", "2"], ["rel", "#head"], ["@1", "ws"]] {
                let c = run(path, sides, Scope::Full).unwrap();
                assert_eq!(files(&c.paths[0]), before, "{path} {sides:?}");
                assert_eq!(files(&c.paths[1]), after, "{path} {sides:?}");
                let read = |side: usize| {
                    let file = c.paths[side].join("a.txt");
                    assert!(std::fs::metadata(&file).unwrap().permissions().readonly());
                    std::fs::read_to_string(file).unwrap()
                };
                assert_eq!([read(0), read(1)], ["one\n", "two\n"]);
                assert_eq!(c.skipped, ["outside"], "{path} {sides:?}");
            }
            let c = run(path, ["1", "2"], Scope::Changed).unwrap();
            assert_eq!(files(&c.paths[0]), ["a.txt", "gone.txt"]);
            assert_eq!(files(&c.paths[1]), ["a.txt", "b.txt"]);
            // The link that leads out did not change either.
            assert_eq!(c.unchanged_omitted, Some(ODD_NAMES.len() + 1));
            assert!(c.skipped.is_empty(), "{:?}", c.skipped);
            // One file, by its own numbers, and one that is not there any more.
            let c = run(&format!("{path}/a.txt"), ["#1", "#2"], Scope::Full).unwrap();
            let texts = [0, 1].map(|side| std::fs::read_to_string(&c.paths[side]).unwrap());
            assert_eq!(texts, ["one\n", "two\n"]);
        }
        let c = run("//depot/proj/gone.txt", ["1", "2"], Scope::Full).unwrap();
        assert_eq!([c.sides[0].empty, c.sides[1].empty], [false, true]);

        let failed = |path: &str, right: &str| {
            let error = run(path, ["1", right], Scope::Full).unwrap_err();
            format!("{error:#}")
        };
        let label = failed("//depot/proj", "no-such-label");
        assert!(label.contains("no-such-label"), "{label}");
        let outside = d.join("root").display().to_string();
        assert!(!failed(&outside, "2").is_empty());
        use_client(Some(client(&d, "stranger", "other-tickets")));
        let sign_in = failed("//depot/proj", "2");
        assert!(sign_in.contains("p4 login"), "{sign_in}");
        use_client(None);
    }

    /// Makes the files and links in folder `ws`, which is `//depot/proj`, a new changelist. `p4
    /// reconcile` would take a folder or a link in the place of a file for an edit of that file.
    fn submit(p4: &dyn Fn(&[&str]) -> String, ws: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let now = crate::core::vcs::changed::tests::files_in(ws);
        let is_link = |name: &String| usize::from(ws.join(name).is_symlink());
        let had = p4(&["-F", "%depotFile%", "files", "-e", "//depot/proj/..."]);
        let name = |file: &str| {
            let name = file.trim_start_matches("//depot/proj/");
            let name = name.replace("%40", "@").replace("%23", "#");
            name.replace("%2A", "*").replace("%25", "%")
        };
        let had: Vec<(&str, String)> = had.lines().map(|file| (file, name(file))).collect();
        let told = |args: &[&str], files: Vec<&str>| {
            if !files.is_empty() {
                p4(&[args, &files].concat());
            }
        };
        let gone = had.iter().filter(|(_, name)| !now.contains(name));
        told(&["delete", "-k"], gone.map(|(file, _)| *file).collect());
        for (i, kind) in ["text", "symlink"].into_iter().enumerate() {
            let there = |name: &String| now.contains(name) && is_link(name) == i;
            let edited = had.iter().filter(|(_, name)| there(name));
            let edited = edited.map(|(file, _)| *file).collect();
            told(&["edit", "-k", "-t", kind], edited);
            let new = now.iter().filter(|name| there(name));
            let new = new.filter(|name| !had.iter().any(|(_, had)| had == *name));
            told(
                &["add", "-f", "-t", kind],
                new.map(String::as_str).collect(),
            );
        }
        let sent = p4(&["submit", "-f", "revertunchanged", "-d", "message"]);
        let done = sent.contains("submitted.") || sent.contains("No files to submit");
        assert!(done || sent.contains("reverted"), "{sent}");
        assert_eq!(p4(&["opened"]).lines().count(), 1, "{sent}");
        // It makes a file read-only, and with a link to a folder that folder.
        for entry in walkdir::WalkDir::new(ws) {
            let entry = entry.unwrap();
            if entry.file_type().is_dir() {
                let all = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(entry.path(), all).unwrap();
            }
        }
    }

    /// Whatever two changelists of a real server have, copies with the changed files only are the
    /// same as whole ones without those that did not change.
    #[test]
    fn a_real_server_gives_all_that_differs_between_two_changelists() {
        use crate::core::vcs::between::tests::check_in;
        use crate::core::vcs::changed::tests::{change, Rng};
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().canonicalize().unwrap();
        let Some(program) = server(&d) else {
            return;
        };
        PROGRAM.with(|s| *s.borrow_mut() = Some(program.clone()));
        let ws = d.join("ws/proj");
        let p4 = |args: &[&str]| {
            let mut run = std::process::Command::new(&program);
            let out = run.args(args).current_dir(&ws).output().unwrap();
            String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()
        };
        // A file may be where a folder was, as in the other systems.
        p4(&["configure", "set", "submit.collision.check=0"]);
        let count = |name: &str| std::env::var(name).ok().and_then(|n| n.parse().ok());
        let first: Option<u64> = count("OXIDEMERGE_TEST_SEED");
        let cases = first.map_or(count("OXIDEMERGE_TEST_CASES").unwrap_or(1), |_| 1);
        for case in 0..cases {
            let seed = first.unwrap_or(1) + case;
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut revs = Vec::new();
            for changes in [12, 4, 7] {
                for _ in 0..changes {
                    // Nothing is told: Perforce finds out itself what changed.
                    change(&mut rng, Vcs::Subversion, &ws, false);
                }
                submit(&p4, &ws);
                let last = p4(&["changes", "-m1", "-s", "submitted"]);
                revs.push(last.split(' ').nth(1).unwrap().to_owned());
            }
            let about = format!("seed {seed}");
            for path in ["//depot/proj", ws.to_str().unwrap()] {
                for (left, right) in [(0, 1), (2, 0), (1, 1)] {
                    let path = (Provider::Perforce, Path::new(path));
                    let got = check_in(path, [&revs[left], &revs[right]], &about);
                    assert!(got.is_some(), "{about}");
                }
            }
        }
        PROGRAM.with(|s| *s.borrow_mut() = None);
    }

    fn files(root: &Path) -> Vec<String> {
        let mut v: Vec<String> = walkdir::WalkDir::new(root)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| {
                e.path()
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_depot_folder_at_a_label_and_a_changelist() {
        with_stub("", |dir| {
            let c = capture(
                &p4_req("//depot/proj", "rel", "2", Scope::Full),
                &AtomicBool::new(false),
            )
            .unwrap();
            assert_eq!(files(&c.paths[0]), ["a.txt", "gone.txt", "sub/x@y.txt"]);
            // deleted at change 2, added there: neither shows on the other side
            assert_eq!(files(&c.paths[1]), ["a.txt", "b.txt", "sub/x@y.txt"]);
            assert_eq!(
                std::fs::read_to_string(c.paths[1].join("a.txt")).unwrap(),
                "two\n"
            );
            assert!(c.sides[0].label.ends_with("@rel"), "{}", c.sides[0].label);
            assert!(std::fs::metadata(c.paths[1].join("a.txt"))
                .unwrap()
                .permissions()
                .readonly());
            // each file printed at the revision listed, and nothing synced or opened
            let log = std::fs::read_to_string(dir.join("log")).unwrap();
            assert!(
                log.lines().any(|l| l.contains("print")
                    && l.contains("-o")
                    && l.contains("//depot/proj/a.txt#2")),
                "{log}"
            );
            for verb in ["sync", "edit", "add ", "delete", "revert", "submit"] {
                assert!(
                    !log.lines().any(|l| l.split(' ').any(|w| w == verb.trim())),
                    "{log}"
                );
            }
            // changed files only
            let c = capture(
                &p4_req("//depot/proj", "1", "@2", Scope::Changed),
                &AtomicBool::new(false),
            )
            .unwrap();
            assert_eq!(files(&c.paths[0]), ["a.txt", "gone.txt"]);
            assert_eq!(files(&c.paths[1]), ["a.txt", "b.txt"]);
            assert_eq!(c.unchanged_omitted, Some(1));
            // not there yet at the left revision: an empty folder, not a file
            let c = capture(
                &p4_req("//depot/proj", "@0", "1", Scope::Changed),
                &AtomicBool::new(false),
            )
            .unwrap();
            assert!(c.paths[0].is_dir() && files(&c.paths[0]).is_empty());
            assert_eq!(files(&c.paths[1]), ["a.txt", "gone.txt", "sub/x@y.txt"]);
        });
    }

    #[test]
    fn a_depot_file_not_there_is_an_empty_side_said_so() {
        with_stub("", |_| {
            let c = capture(
                &p4_req("//depot/proj/a.txt", "1", "2", Scope::Full),
                &AtomicBool::new(false),
            )
            .unwrap();
            assert_eq!(std::fs::read_to_string(&c.paths[0]).unwrap(), "one\n");
            assert_eq!(std::fs::read_to_string(&c.paths[1]).unwrap(), "two\n");
            let c = capture(
                &p4_req("//depot/proj/a.txt", "1", "9", Scope::Full),
                &AtomicBool::new(false),
            )
            .unwrap();
            assert!(c.sides[1].empty && c.sides[1].label.contains("not there"));
            // Added later: p4 has other words for that than for a path it never had.
            for before in ["1", "2025/01/01"] {
                let c = capture(
                    &p4_req("//depot/proj/b.txt", before, "2", Scope::Full),
                    &AtomicBool::new(false),
                )
                .unwrap();
                assert!(c.sides[0].empty && !c.sides[1].empty, "{before}");
                assert_eq!(std::fs::read_to_string(&c.paths[1]).unwrap(), "new\n");
            }
            // A file revision there is none of is a mistake rather than an empty side.
            let e = capture(
                &p4_req("//depot/proj/b.txt", "2", "#9", Scope::Full),
                &AtomicBool::new(false),
            )
            .unwrap_err();
            assert!(format!("{e:#}").contains("at that revision"), "{e:#}");
        });
    }

    /// Two empty sides would be identical, whatever the misspelled path was meant to be.
    #[test]
    fn a_depot_path_in_neither_revision_is_an_error() {
        with_stub("", |_| {
            let e = capture(
                &p4_req("//depot/porj/a.txt", "1", "2", Scope::Full),
                &AtomicBool::new(false),
            )
            .unwrap_err();
            assert!(format!("{e:#}").contains("is in neither 1 nor 2"), "{e:#}");
        });
    }

    #[test]
    fn a_local_workspace_folder_is_read_through_its_mapping() {
        with_stub("", |dir| {
            let ws = dir.join("ws");
            std::fs::create_dir(&ws).unwrap();
            let c = capture(
                &p4_req(&ws.display().to_string(), "1", "2", Scope::Full),
                &AtomicBool::new(false),
            )
            .unwrap();
            assert_eq!(files(&c.paths[1]), ["a.txt", "b.txt", "sub/x@y.txt"]);
            let log = std::fs::read_to_string(dir.join("log")).unwrap();
            let where_calls = log
                .lines()
                .filter(|l| l.split_whitespace().any(|w| w == "where"))
                .count();
            // One mapping of the folder, then one batched `where` of its files, not one per file.
            assert!(
                where_calls <= 4,
                "local folder capture asked p4 where once per file:\n{log}"
            );
        });
    }

    #[test]
    fn a_protections_denial_that_exits_zero_is_an_error() {
        with_stub(
            r#"echo "//depot/proj - protected namespace - access denied." >&2; exit 0"#,
            |_| {
                let e = capture(
                    &p4_req("//depot/proj", "1", "2", Scope::Full),
                    &AtomicBool::new(false),
                )
                .unwrap_err();
                assert!(format!("{e:#}").contains("access denied"), "{e:#}");
            },
        );
    }

    #[test]
    fn signing_in_and_a_slow_server_are_said_plainly() {
        with_stub(
            r#"echo "Perforce password (P4PASSWD) invalid or unset." >&2; exit 1"#,
            |_| {
                let e = capture(
                    &p4_req("//depot/proj", "1", "2", Scope::Full),
                    &AtomicBool::new(false),
                )
                .unwrap_err();
                assert!(format!("{e:#}").contains("p4 login"), "{e:#}");
            },
        );
        with_stub(
            r#"printf "The authenticity of 'p4:1666' can't be established,\nthis may be your first attempt to connect to this P4PORT.\n" >&2; exit 1"#,
            |_| {
                let e = capture(
                    &p4_req("//depot/proj", "1", "2", Scope::Full),
                    &AtomicBool::new(false),
                )
                .unwrap_err();
                assert!(format!("{e:#}").contains("p4 trust"), "{e:#}");
            },
        );
        // The reason is under a line that says nothing.
        with_stub(
            r#"printf 'Perforce client error:\n\tConnect to server failed; check $P4PORT.\n\tTCP connect to p4:1666 failed.\n' >&2; exit 1"#,
            |_| {
                let e = capture(
                    &p4_req("//depot/proj", "1", "2", Scope::Full),
                    &AtomicBool::new(false),
                )
                .unwrap_err();
                let said = format!("{e:#}");
                assert!(
                    said.contains("could not be reached") && said.contains("check $P4PORT"),
                    "{said}"
                );
            },
        );
        with_stub("sleep 5", |_| {
            let started = Instant::now();
            let slow = Request {
                timeout: Some(Duration::from_millis(300)),
                ..p4_req("//depot/proj", "1", "2", Scope::Full)
            };
            let e = capture(&slow, &AtomicBool::new(false)).unwrap_err();
            assert!(format!("{e:#}").contains("seconds"), "{e:#}");
            assert!(
                started.elapsed() < Duration::from_secs(4),
                "stopped, not waited out"
            );
        });
    }
}
