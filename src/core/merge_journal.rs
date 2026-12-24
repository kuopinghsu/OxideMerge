//! A durable record of an automatic 3-way folder merge, so a merge the program did not finish
//! (a crash, a power loss, a killed process) can still be undone the next time.
//!
//! The merge keeps what each path held before it changes it: a copy of each file it replaces
//! or deletes, in a `.oxidemerge-undo-*` folder beside the merged files (see
//! [`super::folder_merge`]). This journal, kept in the settings folder, names each of those
//! paths and copies, and is flushed to disk before the change it describes. After each change
//! it records what the path then holds, so recovery puts back only what the merge wrote and
//! never a file another program changed since.
//!
//! Recovery is undo only: it puts back, last change first, what the journal shows was changed.
//! A path whose present state is neither what the merge wrote, nor what it was about to write,
//! nor what was there before is left alone and reported. Undoing twice is harmless: a path
//! already as it was before is left as it is. Contents and Unix permission bits are put back;
//! access control lists and extended attributes are put back only by the undo the program does
//! while it is still running, not from this journal.

use super::folder_sync::ObjectId;
use super::fsutil::{hex, Locked};
use crate::i18n::{tr, trf};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// The journal format. A newer journal is listed but not undone.
pub const VERSION: u32 = 1;
const HEADER_FILE: &str = "header.json";
const JOURNAL_FILE: &str = "journal.jsonl";
const RUN_PREFIX: &str = "merge-";

/// Where merge journals are kept: in the settings folder, never in a merged folder.
pub fn root() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("merge-recovery"))
}

#[derive(Serialize, Deserialize)]
struct Header {
    version: u32,
    /// Left, middle (the folder merged into) and right.
    roots: Vec<PathBuf>,
    /// The identity of the middle folder, so recovery refuses another folder of that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_id: Option<ObjectId>,
    /// Milliseconds since 1970.
    started: u64,
    /// SHA-256 of the planned steps and the states of the files they were planned from, so a
    /// journal tells which plan it carried out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<String>,
    /// How many steps the plan has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    steps: Option<usize>,
}

/// What a path holds, as recorded before and after a change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum State {
    Missing,
    Dir,
    File {
        sha256: String,
    },
    /// A symbolic link, device or anything else the merge does not write.
    Other,
}

/// What a path held before the merge changed it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Before {
    Missing,
    Dir {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
    },
    File {
        /// The copy kept, by its name in the copies folder.
        copy: String,
        sha256: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Record {
    /// The folder the copies are kept in.
    Copies { dir: PathBuf },
    /// A path about to change, relative to the middle folder, with what it held and, where
    /// known, what the change will leave there.
    Change {
        path: String,
        before: Before,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        intended: Option<State>,
    },
    /// What change `entry` left at its path.
    Written { entry: usize, after: State },
    /// Change `entry` was not made.
    Dropped { entry: usize },
}

/// A change as read back from a journal.
#[derive(Clone, Debug)]
pub struct Change {
    pub path: String,
    pub before: Before,
    pub intended: Option<State>,
    pub after: Option<State>,
}

/// The SHA-256 of the file at `path`, without following a symbolic link there.
fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = super::fsutil::open_regular(path)?;
    Ok(hex(&super::fsutil::sha256_of(&mut file)?))
}

pub fn bytes_sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// What `path` holds now.
pub fn state_of(path: &Path) -> std::io::Result<State> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::Missing),
        Err(e) => Err(e),
        Ok(m) if m.file_type().is_symlink() => Ok(State::Other),
        Ok(m) if m.is_dir() => Ok(State::Dir),
        Ok(m) if m.is_file() => Ok(State::File {
            sha256: file_sha256(path)?,
        }),
        Ok(_) => Ok(State::Other),
    }
}

/// The Unix permission bits of `path`.
pub fn mode_of(m: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(m.permissions().mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        None
    }
}

fn set_mode(path: &Path, mode: Option<u32>) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

/// Makes the file at `path` last through a power failure. Windows flushes a file only through
/// a handle that may write to it, and refuses a read-only one as access denied; elsewhere a
/// handle to read is enough, which a read-only file allows too.
pub fn sync_file(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    let file = std::fs::OpenOptions::new().write(true).open(path)?;
    #[cfg(not(windows))]
    let file = std::fs::File::open(path)?;
    file.sync_all()
}

/// Makes the names just created in `dir` last through a power failure.
pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// The journal of a merge being carried out. Its file stays locked while the merge runs, so
/// a recovery started meanwhile does not take it for one that did not finish.
pub struct Writer {
    dir: PathBuf,
    file: Locked,
    changes: usize,
}

impl Writer {
    /// Starts the journal of a merge of `roots` into `roots[1]` under `journal_root`.
    #[cfg(test)]
    pub fn create(journal_root: &Path, roots: &[PathBuf]) -> std::io::Result<Writer> {
        Writer::create_for(journal_root, roots, None)
    }

    /// [`Writer::create`], naming the plan carried out: its fingerprint and number of steps.
    pub fn create_for(
        journal_root: &Path,
        roots: &[PathBuf],
        plan: Option<(String, usize)>,
    ) -> std::io::Result<Writer> {
        std::fs::create_dir_all(journal_root)?;
        let dir = tempfile::Builder::new()
            .prefix(RUN_PREFIX)
            .rand_bytes(16)
            .tempdir_in(journal_root)?;
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .append(true)
            .open(dir.path().join(JOURNAL_FILE))?;
        file.lock()?;
        let file = Locked(file);
        let roots: Vec<PathBuf> = roots
            .iter()
            .map(|r| std::path::absolute(r).unwrap_or_else(|_| r.clone()))
            .collect();
        let header = Header {
            version: VERSION,
            base_id: roots.get(1).and_then(|b| ObjectId::at(b).ok()),
            roots,
            started: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            steps: plan.as_ref().map(|p| p.1),
            plan: plan.map(|p| p.0),
        };
        // Written last: a journal without its header is not offered for recovery.
        let json = serde_json::to_vec(&header).map_err(std::io::Error::other)?;
        let mut h = std::fs::File::create(dir.path().join(HEADER_FILE))?;
        h.write_all(&json)?;
        h.sync_all()?;
        sync_dir(dir.path())?;
        sync_dir(journal_root)?;
        Ok(Writer {
            dir: dir.keep(),
            file,
            changes: 0,
        })
    }

    fn append(&mut self, record: &Record) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(record).map_err(std::io::Error::other)?;
        line.push(b'\n');
        self.file.write_all(&line)?;
        self.file.sync_data()
    }

    /// Records where the copies are kept, once they have a folder.
    pub fn copies(&mut self, dir: &Path) -> std::io::Result<()> {
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        self.append(&Record::Copies { dir })
    }

    /// Records a change about to be made; its number for [`Self::written`].
    pub fn change(
        &mut self,
        path: &str,
        before: Before,
        intended: Option<State>,
    ) -> std::io::Result<usize> {
        self.append(&Record::Change {
            path: path.to_string(),
            before,
            intended,
        })?;
        self.changes += 1;
        Ok(self.changes - 1)
    }

    /// Records what change `entry` left at its path.
    pub fn written(&mut self, entry: usize, after: State) -> std::io::Result<()> {
        self.append(&Record::Written { entry, after })
    }

    /// Records that change `entry` was not made after all.
    pub fn dropped(&mut self, entry: usize) -> std::io::Result<()> {
        self.append(&Record::Dropped { entry })
    }

    /// Removes the journal of a merge that finished, or was undone in full.
    /// When the folder cannot be removed entirely, the header is still dropped (or the
    /// run directory renamed) so recovery will not offer to undo a finished merge.
    pub fn close(self) -> std::io::Result<()> {
        let Writer { dir, file, .. } = self;
        match remove(&dir, file) {
            Ok(()) => Ok(()),
            Err(e) => {
                forget_finished(&dir);
                Err(e)
            }
        }
    }

    /// Leaves the journal for recovery, as when undoing did not put everything back.
    pub fn keep(self) -> PathBuf {
        self.dir
    }
}

fn remove(dir: &Path, file: Locked) -> std::io::Result<()> {
    // The header first, so a journal half removed is not offered for recovery.
    std::fs::remove_file(dir.join(HEADER_FILE))?;
    let _ = sync_dir(dir);
    drop(file);
    std::fs::remove_dir_all(dir)
}

/// Makes a finished merge's journal unlistable when a full [`remove`] could not finish.
fn forget_finished(dir: &Path) {
    let header = dir.join(HEADER_FILE);
    if header.exists() {
        let _ = std::fs::remove_file(&header);
    }
    if header.exists() {
        // Break the `merge-*` name so [`unfinished`] skips the folder.
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("merge");
        let broken = dir.with_file_name(format!("done-{name}"));
        let _ = std::fs::rename(dir, broken);
    }
}

/// A folder merge that did not finish.
#[derive(Clone, Debug)]
pub struct Unfinished {
    pub dir: PathBuf,
    pub roots: Vec<PathBuf>,
    pub version: u32,
    pub started: u64,
    /// The changes recorded, some of which may not have been made.
    pub changes: usize,
    /// Where the copies of the files changed are kept.
    pub copies: Option<PathBuf>,
    /// Why the journal cannot be read: it is listed, kept, and not undone.
    pub error: Option<String>,
    /// The fingerprint of the plan carried out, and its number of steps.
    pub plan: Option<String>,
    pub steps: Option<usize>,
}

impl Unfinished {
    pub fn base(&self) -> Option<&Path> {
        self.roots.get(1).map(PathBuf::as_path)
    }
}

fn read_header(dir: &Path) -> std::io::Result<Header> {
    let header: Header = serde_json::from_slice(&std::fs::read(dir.join(HEADER_FILE))?)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if header.roots.len() != 3 || header.roots.iter().any(|r| !r.is_absolute()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            tr("merge_recovery.err_journal"),
        ));
    }
    Ok(header)
}

/// The copies folder and changes of a journal file. A last line cut short by the end of the
/// program is a change not recorded, so not made.
fn read_changes(file: &std::fs::File) -> std::io::Result<(Option<PathBuf>, Vec<Change>)> {
    use std::io::{Seek, SeekFrom};
    let mut reader = std::io::BufReader::new(file);
    reader.seek(SeekFrom::Start(0))?;
    let mut copies = None;
    let mut changes: Vec<Option<Change>> = Vec::new();
    let mut line = Vec::new();
    let bad = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
    while reader.read_until(b'\n', &mut line)? != 0 {
        if line.last() != Some(&b'\n') {
            break;
        }
        match serde_json::from_slice::<Record>(&line).map_err(|e| bad(e.to_string()))? {
            Record::Copies { dir } => copies = Some(dir),
            Record::Change {
                path,
                before,
                intended,
            } => changes.push(Some(Change {
                path,
                before,
                intended,
                after: None,
            })),
            Record::Written { entry, after } => match changes.get_mut(entry) {
                Some(Some(c)) => c.after = Some(after),
                _ => return Err(bad(tr("merge_recovery.err_journal").to_string())),
            },
            Record::Dropped { entry } => match changes.get_mut(entry) {
                Some(c) => *c = None,
                None => return Err(bad(tr("merge_recovery.err_journal").to_string())),
            },
        }
        line.clear();
    }
    Ok((copies, changes.into_iter().flatten().collect()))
}

/// Opens and locks the journal file of `dir`; `None` while a merge uses it.
fn claim(dir: &Path) -> std::io::Result<Option<Locked>> {
    let file = open_journal(dir)?;
    for tries in 1..=10 {
        match file.try_lock() {
            Ok(()) => return Ok(Some(Locked(file))),
            Err(std::fs::TryLockError::WouldBlock) if tries < 10 => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    Ok(None)
}

/// [`claim`] without waiting: for UI previews that must not stall the frame.
fn try_claim(dir: &Path) -> std::io::Result<Option<Locked>> {
    let file = open_journal(dir)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Locked(file))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

fn open_journal(dir: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .open(dir.join(JOURNAL_FILE))
}

fn is_run_dir(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix(RUN_PREFIX))
        .is_some_and(|nonce| nonce.len() == 16 && nonce.bytes().all(|c| c.is_ascii_alphanumeric()))
}

/// The unfinished folder merges recorded under `journal_root`, oldest first. Journals a merge
/// running now holds are left out, and so are those it never recorded a change in, which are
/// removed.
pub fn unfinished(journal_root: &Path) -> Vec<Unfinished> {
    let Ok(rd) = std::fs::read_dir(journal_root) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for e in rd.filter_map(Result::ok) {
        let dir = e.path();
        if !e.file_type().is_ok_and(|t| t.is_dir()) || !is_run_dir(&dir) {
            continue;
        }
        let Ok(Some(file)) = claim(&dir) else {
            continue;
        };
        // Read again under the lock: a merge that finished meanwhile removed its header.
        let Ok(header) = read_header(&dir) else {
            continue;
        };
        let (copies, changes, error) = match read_changes(&file) {
            Ok((copies, changes)) => (copies, changes, None),
            // Kept for whoever can tell what it holds: never removed as if it held nothing.
            Err(e) => (None, Vec::new(), Some(e.to_string())),
        };
        if changes.is_empty() && error.is_none() && header.version <= VERSION {
            // Nothing recorded, so nothing changed: not worth offering.
            let _ = remove(&dir, file);
            continue;
        }
        found.push(Unfinished {
            dir,
            roots: header.roots,
            version: header.version,
            started: header.started,
            changes: changes.len(),
            copies,
            error,
            plan: header.plan,
            steps: header.steps,
        });
    }
    found.sort_by_key(|u| u.started);
    found
}

#[derive(Debug, Default)]
pub struct RecoveryOutcome {
    /// Paths put back.
    pub restored: usize,
    /// Paths already as they were before the merge.
    pub unchanged: usize,
    /// Paths not put back, and why.
    pub failed: Vec<(String, String)>,
    /// The journal, kept while something was not put back.
    pub journal: Option<PathBuf>,
}

impl RecoveryOutcome {
    pub fn complete(&self) -> bool {
        self.failed.is_empty() && self.journal.is_none()
    }
}

/// The path of `rel` under `base`, refused when it would leave it: a name that is not a plain
/// one, or a folder on the way replaced by a symbolic link.
fn target(base: &Path, rel: &str) -> std::io::Result<PathBuf> {
    let outside = || std::io::Error::other(tr("msg.outside_folder"));
    if rel.is_empty()
        || !Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(outside());
    }
    let path = base.join(rel);
    if super::folder_merge::escapes(base, rel, &path) {
        return Err(outside());
    }
    Ok(path)
}

/// A plain file name in the copies folder.
fn copy_path(copies: Option<&Path>, name: &str) -> std::io::Result<PathBuf> {
    let missing = || std::io::Error::other(tr("merge_recovery.err_copy_missing"));
    let copies = copies.ok_or_else(missing)?;
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) => Ok(copies.join(name)),
        _ => Err(missing()),
    }
}

/// Undoes the change `c` at `path`; whether anything had to be done.
fn undo(c: &Change, path: &Path, copies: Option<&Path>) -> std::io::Result<bool> {
    let now = state_of(path)?;
    let not_ours = || std::io::Error::other(tr("merge_recovery.err_changed_after"));
    // What the merge may have left there: what it recorded after the change, or, when it ended
    // before recording that, what it was about to write.
    let ours = |s: &State| {
        c.after.as_ref() == Some(s) || (c.after.is_none() && c.intended.as_ref() == Some(s))
    };
    match &c.before {
        Before::Missing => match &now {
            State::Missing => Ok(false),
            // Same `ours` rule as files: an empty directory that appeared later is not
            // removed just because the merge once planned something at this path.
            State::Dir if ours(&State::Dir) => match std::fs::remove_dir(path) {
                Ok(()) => Ok(true),
                // Holding files the merge did not record: not removed.
                Err(_) => Err(not_ours()),
            },
            s @ State::File { .. } if ours(s) => {
                if cfg!(windows) {
                    super::fsutil::make_writable(path);
                }
                std::fs::remove_file(path)?;
                Ok(true)
            }
            _ => Err(not_ours()),
        },
        Before::Dir { mode } => match &now {
            State::Dir => Ok(false),
            State::Missing => {
                std::fs::create_dir(path)?;
                set_mode(path, *mode)?;
                Ok(true)
            }
            _ => Err(not_ours()),
        },
        Before::File { copy, sha256, mode } => {
            if matches!(&now, State::File { sha256: s } if s == sha256) {
                return Ok(false);
            }
            // Missing is the merge's delete only when it meant to leave the path gone.
            // If it intended a write and never recorded `after`, a later delete by the
            // user must not restore the pre-merge copy (`err_changed_after`).
            let deleted_by_merge = matches!(now, State::Missing) && ours(&State::Missing);
            if !deleted_by_merge && !ours(&now) {
                return Err(not_ours());
            }
            let copy = copy_path(copies, copy)?;
            if state_of(&copy)?
                != (State::File {
                    sha256: sha256.clone(),
                })
            {
                return Err(std::io::Error::other(tr("merge_recovery.err_copy_missing")));
            }
            if matches!(now, State::Missing) {
                // The copy may be the file itself, moved aside: moved back, or copied when
                // that cannot be done.
                if super::folder_sync::move_new(&copy, path).is_err() {
                    super::fsutil::copy_atomic_new(&copy, path).map_err(std::io::Error::other)?;
                }
            } else {
                super::fsutil::writable_for_owner(path);
                super::fsutil::copy_atomic(&copy, path, false).map_err(std::io::Error::other)?;
            }
            set_mode(path, *mode)?;
            Ok(true)
        }
    }
}

/// Undoes an unfinished folder merge from its journal, last change first.
pub fn recover(u: &Unfinished) -> RecoveryOutcome {
    let failed = |e: String| RecoveryOutcome {
        failed: vec![(u.dir.display().to_string(), e)],
        journal: Some(u.dir.clone()),
        ..RecoveryOutcome::default()
    };
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let file = match claim(&u.dir) {
        Ok(Some(f)) => f,
        Ok(None) => return failed(tr("merge_recovery.err_in_use").to_string()),
        Err(e) if gone(&e) => return RecoveryOutcome::default(),
        Err(e) => return failed(e.to_string()),
    };
    let header = match read_header(&u.dir) {
        Ok(h) if h.version > VERSION => {
            return failed(tr("merge_recovery.err_newer_journal").to_string())
        }
        Ok(h) => h,
        Err(e) if gone(&e) => return RecoveryOutcome::default(),
        Err(e) => return failed(e.to_string()),
    };
    let base = &header.roots[1];
    let same_base = match (&header.base_id, ObjectId::at(base)) {
        (Some(recorded), Ok(live)) => recorded.identifies(&live),
        (None, Ok(_)) => base.is_dir(),
        _ => false,
    };
    if !same_base {
        return failed(tr("merge_recovery.err_root").to_string());
    }
    let (copies, changes) = match read_changes(&file) {
        Ok(c) => c,
        Err(e) => return failed(e.to_string()),
    };
    let mut out = RecoveryOutcome::default();
    // A path may be recorded more than once; only its first record holds what it was before.
    let mut done = std::collections::HashSet::new();
    let firsts: Vec<&Change> = changes
        .iter()
        .filter(|c| done.insert(c.path.clone()))
        .collect();
    for c in firsts.into_iter().rev() {
        let result = target(base, &c.path).and_then(|p| undo(c, &p, copies.as_deref()));
        match result {
            Ok(true) => out.restored += 1,
            Ok(false) => out.unchanged += 1,
            Err(e) => out.failed.push((c.path.clone(), e.to_string())),
        }
    }
    if out.failed.is_empty() {
        if let Err(e) = remove(&u.dir, file) {
            out.failed
                .push((u.dir.display().to_string(), e.to_string()));
            out.journal = Some(u.dir.clone());
        } else if let Some(copies) = &copies {
            // The copies of a merge undone in full are no longer needed. Only a folder the
            // merge made for them, by its name, is removed.
            let ours = copies
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(super::folder::UNDO_PREFIX));
            if ours {
                let _ = std::fs::remove_dir_all(copies);
            }
        }
    } else {
        out.journal = Some(u.dir.clone());
    }
    out
}

/// Forgets an unfinished folder merge, leaving the folders and the copies as they are now.
pub fn discard(u: &Unfinished) -> std::io::Result<()> {
    match claim(&u.dir) {
        Ok(Some(file)) => remove(&u.dir, file),
        Ok(None) => Err(std::io::Error::other(tr("merge_recovery.err_in_use"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Lines describing what recovering `u` would do, for a preview.
pub fn preview(u: &Unfinished) -> Vec<String> {
    let mut lines = vec![trf(
        "merge_recovery.preview_base",
        &[(
            "folder",
            u.base()
                .map(|b| b.display().to_string())
                .unwrap_or_default(),
        )],
    )];
    if let Some(copies) = &u.copies {
        lines.push(trf(
            "merge_recovery.preview_copies",
            &[("folder", copies.display().to_string())],
        ));
    }
    // No wait: Operation History draws this every frame; a lock held by Recover
    // must not sleep the UI thread.
    if let Ok(Some(file)) = try_claim(&u.dir) {
        if let Ok((_, changes)) = read_changes(&file) {
            for c in changes.iter().take(50) {
                let what = match (&c.before, c.after.is_some()) {
                    (Before::Missing, _) => "+",
                    (Before::Dir { .. }, _) => "d",
                    (Before::File { .. }, true) => "~",
                    (Before::File { .. }, false) => "?",
                };
                lines.push(format!("{what} {}", c.path));
            }
            if changes.len() > 50 {
                lines.push(format!("… (+{})", changes.len() - 50));
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots() -> (Vec<tempfile::TempDir>, Vec<PathBuf>) {
        let dirs: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let roots = dirs.iter().map(|d| d.path().to_path_buf()).collect();
        (dirs, roots)
    }

    #[test]
    fn a_closed_file_is_flushed_and_kept_as_it_was() {
        // Windows flushes only through a handle that may write: one opened to read is
        // refused, which stopped every merge there at the first copy it kept.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("copy");
        std::fs::write(&file, b"kept\n").unwrap();
        sync_file(&file).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"kept\n");
    }

    /// A program being started holds a copy of every open file until it runs, here one that
    /// takes long: a journal the merge or a recovery is done with is free all the same.
    #[test]
    fn a_journal_let_go_of_is_free_while_a_program_starts() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let writer = Writer::create(journal.path(), &roots).unwrap();
        let held_by_the_merge = writer.file.try_clone().unwrap();
        let dir = writer.keep();
        let claimed = claim(&dir).unwrap().expect("free after the merge");
        let held_by_a_recovery = claimed.try_clone().unwrap();
        assert!(try_claim(&dir).unwrap().is_none());
        drop(claimed);
        assert!(try_claim(&dir).unwrap().is_some());
        drop((held_by_the_merge, held_by_a_recovery));
    }

    #[test]
    fn a_journal_without_changes_is_not_offered_and_goes() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let w = Writer::create(journal.path(), &roots).unwrap();
        let dir = w.keep();
        assert!(unfinished(journal.path()).is_empty());
        assert!(!dir.exists());
    }

    #[test]
    fn forget_finished_unlistable_when_header_cannot_be_removed() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        w.change("a.txt", Before::Missing, None).unwrap();
        let dir = w.keep();
        assert_eq!(unfinished(journal.path()).len(), 1);
        // Header is a directory, so remove_file fails and the run folder is renamed.
        std::fs::remove_file(dir.join(HEADER_FILE)).unwrap();
        std::fs::create_dir(dir.join(HEADER_FILE)).unwrap();
        forget_finished(&dir);
        assert!(
            unfinished(journal.path()).is_empty(),
            "a finished merge must not stay recoverable"
        );
    }

    #[test]
    fn a_journal_in_use_is_not_offered() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        w.change("a.txt", Before::Missing, None).unwrap();
        assert!(unfinished(journal.path()).is_empty());
        w.keep();
        assert_eq!(unfinished(journal.path()).len(), 1);
    }

    #[test]
    fn recovery_undoes_a_created_file_and_restores_a_replaced_one() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let base = &roots[1];
        let copies = base.join(format!("{}test", super::super::folder::UNDO_PREFIX));
        std::fs::create_dir(&copies).unwrap();
        std::fs::write(base.join("old.txt"), "before\n").unwrap();
        std::fs::copy(base.join("old.txt"), copies.join("0-old.txt")).unwrap();
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        w.copies(&copies).unwrap();
        let e = w
            .change(
                "old.txt",
                Before::File {
                    copy: "0-old.txt".into(),
                    sha256: bytes_sha256(b"before\n"),
                    mode: None,
                },
                Some(State::File {
                    sha256: bytes_sha256(b"after\n"),
                }),
            )
            .unwrap();
        std::fs::write(base.join("old.txt"), "after\n").unwrap();
        w.written(e, state_of(&base.join("old.txt")).unwrap())
            .unwrap();
        // ended before recording what it wrote
        w.change(
            "new.txt",
            Before::Missing,
            Some(State::File {
                sha256: bytes_sha256(b"new\n"),
            }),
        )
        .unwrap();
        std::fs::write(base.join("new.txt"), "new\n").unwrap();
        w.keep();

        let found = unfinished(journal.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].changes, 2);
        let out = recover(&found[0]);
        assert!(out.complete(), "{:?}", out.failed);
        assert_eq!(out.restored, 2);
        assert_eq!(
            std::fs::read_to_string(base.join("old.txt")).unwrap(),
            "before\n"
        );
        assert!(!base.join("new.txt").exists());
        assert!(!copies.exists());
        assert!(unfinished(journal.path()).is_empty());
        // again: nothing left to do, nothing harmed
        let again = recover(&found[0]);
        assert!(again.complete());
        assert_eq!(again.restored, 0);
    }

    #[test]
    fn recovery_leaves_a_file_changed_after_the_merge() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let base = &roots[1];
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        let e = w.change("new.txt", Before::Missing, None).unwrap();
        std::fs::write(base.join("new.txt"), "merged\n").unwrap();
        w.written(e, state_of(&base.join("new.txt")).unwrap())
            .unwrap();
        w.keep();
        std::fs::write(base.join("new.txt"), "edited by the user\n").unwrap();
        let found = unfinished(journal.path());
        let out = recover(&found[0]);
        assert!(!out.complete());
        assert_eq!(out.failed.len(), 1);
        assert_eq!(
            std::fs::read_to_string(base.join("new.txt")).unwrap(),
            "edited by the user\n"
        );
        // kept for another try
        assert_eq!(unfinished(journal.path()).len(), 1);
    }

    #[test]
    fn recovery_leaves_an_empty_directory_it_did_not_create() {
        // Merge meant to add a file; an empty directory sits there instead. Recovery must
        // not treat that directory as the merge's and remove it.
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let base = &roots[1];
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        let e = w
            .change(
                "new",
                Before::Missing,
                Some(State::File {
                    sha256: bytes_sha256(b"merged\n"),
                }),
            )
            .unwrap();
        std::fs::write(base.join("new"), "merged\n").unwrap();
        w.written(e, state_of(&base.join("new")).unwrap()).unwrap();
        w.keep();
        std::fs::remove_file(base.join("new")).unwrap();
        std::fs::create_dir(base.join("new")).unwrap();
        let out = recover(&unfinished(journal.path())[0]);
        assert!(!out.complete(), "{:?}", out.failed);
        assert!(base.join("new").is_dir());
        assert_eq!(unfinished(journal.path()).len(), 1);
    }

    #[test]
    fn recovery_leaves_a_replacement_deleted_after_a_crash_before_written() {
        // Merge replaced a file (intended a write) but never recorded Written; the user
        // then deleted that path. Recovery must not put the old copy back.
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let base = &roots[1];
        let copies = tempfile::tempdir_in(base).unwrap();
        std::fs::write(base.join("old.txt"), "before\n").unwrap();
        std::fs::write(copies.path().join("old.txt"), "before\n").unwrap();
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        w.copies(copies.path()).unwrap();
        w.change(
            "old.txt",
            Before::File {
                copy: "old.txt".into(),
                sha256: bytes_sha256(b"before\n"),
                mode: None,
            },
            Some(State::File {
                sha256: bytes_sha256(b"after\n"),
            }),
        )
        .unwrap();
        std::fs::write(base.join("old.txt"), "after\n").unwrap();
        // crash: no Written; user deletes the replacement
        std::fs::remove_file(base.join("old.txt")).unwrap();
        w.keep();
        let out = recover(&unfinished(journal.path())[0]);
        assert!(!out.complete(), "{:?}", out.failed);
        assert!(!base.join("old.txt").exists());
        assert_eq!(unfinished(journal.path()).len(), 1);
    }

    #[test]
    fn recovery_refuses_paths_outside_the_folder() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let outside = roots[0].join("victim.txt");
        std::fs::write(&outside, "keep\n").unwrap();
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        let rel = format!(
            "../{}/victim.txt",
            roots[0].file_name().unwrap().to_string_lossy()
        );
        w.change(&rel, Before::Missing, None).unwrap();
        w.keep();
        let out = recover(&unfinished(journal.path())[0]);
        assert_eq!(out.failed.len(), 1);
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
    }

    #[test]
    fn recovery_refuses_another_folder_in_place_of_the_middle_one() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        w.change("a.txt", Before::Missing, None).unwrap();
        w.keep();
        std::fs::remove_dir_all(&roots[1]).unwrap();
        std::fs::create_dir(&roots[1]).unwrap();
        std::fs::write(roots[1].join("a.txt"), "x").unwrap();
        let out = recover(&unfinished(journal.path())[0]);
        assert!(!out.complete());
        assert!(roots[1].join("a.txt").exists());
    }

    #[test]
    fn a_change_cut_short_is_not_read() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        w.change("a.txt", Before::Missing, None).unwrap();
        let dir = w.keep();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(JOURNAL_FILE))
            .unwrap();
        f.write_all(br#"{"op":"change","path":"b.t"#).unwrap();
        assert_eq!(unfinished(journal.path())[0].changes, 1);
    }

    #[test]
    fn a_newer_journal_is_listed_but_not_undone() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        w.change("a.txt", Before::Missing, None).unwrap();
        let dir = w.keep();
        let mut h: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(HEADER_FILE)).unwrap()).unwrap();
        h["version"] = serde_json::json!(VERSION + 1);
        std::fs::write(dir.join(HEADER_FILE), serde_json::to_vec(&h).unwrap()).unwrap();
        std::fs::write(roots[1].join("a.txt"), "x").unwrap();
        let found = unfinished(journal.path());
        assert_eq!(found.len(), 1);
        assert!(!recover(&found[0]).complete());
        assert!(roots[1].join("a.txt").exists());
    }

    #[test]
    fn a_malformed_journal_is_listed_and_kept_not_removed() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let w = Writer::create(journal.path(), &roots).unwrap();
        let dir = w.keep();
        std::fs::write(dir.join(JOURNAL_FILE), "not json\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "x").unwrap();
        let found = unfinished(journal.path());
        assert_eq!(found.len(), 1);
        assert!(found[0].error.is_some());
        assert!(!recover(&found[0]).complete());
        assert!(dir.exists());
        assert!(roots[1].join("a.txt").exists());
    }

    #[test]
    fn discard_forgets_without_touching_the_folder() {
        let journal = tempfile::tempdir().unwrap();
        let (_d, roots) = roots();
        let mut w = Writer::create(journal.path(), &roots).unwrap();
        w.change("a.txt", Before::Missing, None).unwrap();
        w.keep();
        std::fs::write(roots[1].join("a.txt"), "x").unwrap();
        discard(&unfinished(journal.path())[0]).unwrap();
        assert!(unfinished(journal.path()).is_empty());
        assert!(roots[1].join("a.txt").exists());
    }
}
