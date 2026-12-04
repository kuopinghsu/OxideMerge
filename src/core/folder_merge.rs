//! Automatic 3-way folder merge. The middle folder is the common ancestor and receives the
//! result: changes made on one side only (or the same on both) are copied into it, and text
//! files changed on both sides are merged line by line when their changes do not overlap.
//! Only the listed items are touched, so files the filter hides are left alone, and so are
//! symbolic links and names that are a file on one side and a folder on another.

use super::diff::merge3;
use super::folder::{self, delete_path, CmpStatus, DirItem, Folds};
use super::fsutil;
use super::text::{self, TextDoc};
use crate::i18n::tr;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const BASE: usize = 1;

pub enum Step {
    /// Copy the file of this side over the middle one, or create the folder.
    Copy(usize),
    /// Delete the middle file: the other sides removed it without changing it.
    Delete,
    /// Remove the middle folder once its listed contents are deleted, if nothing is left in it.
    Prune,
    /// Save this merge of both sides' changes as the middle file.
    Merge(TextDoc),
    /// Left as it is: changed differently on both sides, changed on one and removed on the
    /// other, unreadable, binary or not text that saves back the same, a symbolic link, or a
    /// file on one side and a folder on another.
    Conflict,
}

/// What is at a path, without following a symbolic link there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Missing,
    File,
    Dir,
    Link,
    /// A device, pipe or socket.
    Other,
}

fn kind(p: &Path) -> Kind {
    match std::fs::symlink_metadata(p) {
        Err(_) => Kind::Missing,
        Ok(m) if m.file_type().is_symlink() => Kind::Link,
        Ok(m) if m.is_dir() => Kind::Dir,
        Ok(m) if m.is_file() => Kind::File,
        Ok(_) => Kind::Other,
    }
}

// Directory timestamps change as the merge writes children, so use identity for directories.
#[derive(PartialEq, Eq)]
enum PathStamp {
    Missing,
    Dir(Option<SystemTime>, super::folder_sync::ObjectId),
    File(
        u64,
        Option<SystemTime>,
        std::fs::Permissions,
        [u8; 32],
        super::folder_sync::ObjectId,
    ),
}

fn path_stamp(path: &Path) -> Option<PathStamp> {
    use sha2::{Digest, Sha256};

    let md = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(PathStamp::Missing),
        Err(_) => return None,
    };
    if md.is_dir() {
        return Some(PathStamp::Dir(
            md.created().ok(),
            super::folder_sync::ObjectId::at(path).ok()?,
        ));
    }
    if !md.is_file() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000);
    }
    let mut file = options.open(path).ok()?;
    let opened = file.metadata().ok()?;
    if !opened.is_file() {
        return None;
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).ok()?;
    let id = super::folder_sync::ObjectId::from_file(&file).ok()?;
    let after = std::fs::symlink_metadata(path).ok()?;
    if !after.is_file()
        || after.len() != opened.len()
        || after.modified().ok() != opened.modified().ok()
        || id != super::folder_sync::ObjectId::at(path).ok()?
    {
        return None;
    }
    Some(PathStamp::File(
        after.len(),
        after.modified().ok(),
        after.permissions(),
        hash.finalize().into(),
        id,
    ))
}

/// Fingerprint every regular input so same-size edits with restored timestamps are detected.
type Stamp = [Option<(u64, Option<SystemTime>, [u8; 32])>; 3];

fn stamp(it: &DirItem, roots: &[PathBuf]) -> Option<Stamp> {
    let mut stamps = [None; 3];
    for side in 0..3 {
        let path = it.path(&roots[side]);
        if let Ok(md) = std::fs::symlink_metadata(&path) {
            if !md.is_file() {
                stamps[side] = Some((md.len(), md.modified().ok(), [0; 32]));
                continue;
            }
        }
        stamps[side] = match path_stamp(&path)? {
            PathStamp::Missing => None,
            PathStamp::File(len, modified, _, digest, _) => Some((len, modified, digest)),
            PathStamp::Dir(..) => return None,
        };
    }
    Some(stamps)
}

#[derive(Default)]
pub struct Plan {
    /// Item index and what to do with it, in item order.
    pub steps: Vec<(usize, Step)>,
    /// The files of the steps as they were planned, so files changed since are left alone.
    stamps: BTreeMap<usize, Stamp>,
    /// Items that are not on disk as the folder compare found them: the plan is not to be
    /// carried out before comparing again.
    pub stale: Vec<usize>,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Counts {
    pub copies: usize,
    pub deletes: usize,
    pub merges: usize,
    pub conflicts: usize,
}

impl Plan {
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for (_, s) in &self.steps {
            match s {
                Step::Copy(_) => c.copies += 1,
                Step::Delete | Step::Prune => c.deletes += 1,
                Step::Merge(_) => c.merges += 1,
                Step::Conflict => c.conflicts += 1,
            }
        }
        c
    }

    pub fn changes(&self) -> usize {
        let c = self.counts();
        c.copies + c.deletes + c.merges
    }

    /// The items of the steps `which` picks, in item order.
    pub fn items_where(&self, which: impl Fn(&Step) -> bool) -> Vec<usize> {
        self.steps
            .iter()
            .filter(|(_, s)| which(s))
            .map(|(i, _)| *i)
            .collect()
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    if ma.len() != mb.len() {
        return false;
    }
    let (Ok(mut fa), Ok(mut fb)) = (fsutil::open_regular(a), fsutil::open_regular(b)) else {
        return false;
    };
    let (mut ba, mut bb) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    loop {
        let Ok(n) = fa.read(&mut ba) else {
            return false;
        };
        if n == 0 {
            return true;
        }
        if fb.read_exact(&mut bb[..n]).is_err() || ba[..n] != bb[..n] {
            return false;
        }
    }
}

/// A text file that saving would write back byte for byte: no NUL bytes outside UTF-16, one
/// kind of line ending, and characters its encoding holds.
fn load_text(path: &Path) -> Option<TextDoc> {
    let bytes = std::fs::read(path).ok()?;
    let utf16 = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
    if !utf16 && bytes.contains(&0) {
        return None;
    }
    let doc = text::doc_from_bytes(Some(path.to_path_buf()), &bytes, None);
    let same = !doc.mixed_eol && text::encode(&doc.text(), doc.encoding, doc.bom) == bytes;
    same.then_some(doc)
}

/// What the merge keeps of a setting both sides may have changed: the changed side's, or
/// nothing when they changed it differently.
fn merged<T: PartialEq + Copy>(left: T, base: T, right: T) -> Option<T> {
    if left == base || left == right {
        Some(right)
    } else if right == base {
        Some(left)
    } else {
        None
    }
}

/// The middle file with both sides' changes, when they are text and do not overlap. The
/// encoding, byte order mark, line ending and final newline are merged too.
fn merge_text(paths: &[PathBuf]) -> Option<TextDoc> {
    let docs: Vec<TextDoc> = paths.iter().map(|p| load_text(p)).collect::<Option<_>>()?;
    let [l, b, r] = [&docs[0], &docs[BASE], &docs[2]];
    let lines = merge3(&l.lines, &b.lines, &r.lines)?;
    let mut doc = b.clone();
    // Merged together: UTF-16 written without its byte order mark would read as binary.
    let enc = |d: &TextDoc| (d.encoding, d.bom);
    (doc.encoding, doc.bom) = merged(enc(l), enc(b), enc(r))?;
    // A side without a line break says nothing of its line ending, nor an empty one of its
    // final newline: they count as unchanged.
    let eol = |d: &TextDoc| {
        let breaks = d.lines.len() > 1 || (d.lines.len() == 1 && d.final_newline);
        if breaks {
            d.eol
        } else {
            b.eol
        }
    };
    let nl = |d: &TextDoc| {
        if d.lines.is_empty() {
            b.final_newline
        } else {
            d.final_newline
        }
    };
    doc.eol = merged(eol(l), b.eol, eol(r))?;
    doc.final_newline = merged(nl(l), b.final_newline, nl(r))?;
    doc.lines = lines;
    Some(doc)
}

/// Whether what is on disk at the paths of `it` is what the folder compare listed.
fn as_listed(it: &DirItem, kinds: &[Kind; 3]) -> bool {
    kinds.iter().zip(it.exists).all(|(&k, exists)| match k {
        Kind::Missing => !exists,
        Kind::Dir => exists && it.is_dir,
        Kind::File | Kind::Link | Kind::Other => exists && !it.is_dir,
    })
}

/// Items whose name is a file in some folder and a folder in another.
fn type_clashes(items: &[DirItem], folds: &Folds) -> HashSet<usize> {
    let mut by_name: HashMap<(Option<usize>, String), Vec<usize>> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        by_name
            .entry((it.parent, folds.key(&it.rel_dir, &it.name)))
            .or_default()
            .push(i);
    }
    by_name
        .into_values()
        .filter(|v| v.iter().any(|&i| items[i].is_dir) && v.iter().any(|&i| !items[i].is_dir))
        .flatten()
        .collect()
}

/// Decides what the merge does with every item. Files are compared byte for byte: the
/// folder compare may have called them identical under its ignore options. Items inside a
/// folder left as a conflict get no step of their own.
pub fn plan(items: &[DirItem], roots: &[PathBuf]) -> Plan {
    let mut steps: BTreeMap<usize, Step> = BTreeMap::new();
    if roots.len() != 3 {
        return Plan::default();
    }
    // Names as the folders' file systems tell them apart.
    let clashes = type_clashes(items, &Folds::new(roots));
    let mut stale = Vec::new();
    let mut stamps = BTreeMap::new();
    for (i, it) in items.iter().enumerate() {
        let covered = std::iter::successors(it.parent, |&p| items[p].parent)
            .any(|p| matches!(steps.get(&p), Some(Step::Conflict)));
        if covered {
            continue;
        }
        if it.status == CmpStatus::Error {
            steps.insert(i, Step::Conflict);
            continue;
        }
        // A file and a folder of one name share their paths, so neither is as listed.
        if clashes.contains(&i) {
            steps.insert(i, Step::Conflict);
            continue;
        }
        // Taken before the files are read, so a change while they are is seen as one.
        if !it.is_dir {
            let Some(signature) = stamp(it, roots) else {
                stale.push(i);
                continue;
            };
            stamps.insert(i, signature);
        }
        let path = |s: usize| it.path(&roots[s]);
        let kinds: [Kind; 3] = std::array::from_fn(|s| kind(&path(s)));
        if !as_listed(it, &kinds) {
            stale.push(i);
            continue;
        }
        let odd = kinds.iter().any(|k| matches!(k, Kind::Link | Kind::Other));
        if odd {
            steps.insert(i, Step::Conflict);
            continue;
        }
        let step = match it.exists {
            [true, true, true] if it.is_dir => None,
            [true, true, true] => {
                let paths: Vec<PathBuf> = (0..3).map(path).collect();
                let left_same = same_file(&paths[0], &paths[BASE]);
                let right_same = same_file(&paths[2], &paths[BASE]);
                match (left_same, right_same) {
                    (true, true) => None,
                    (false, true) => Some(Step::Copy(0)),
                    (true, false) => Some(Step::Copy(2)),
                    (false, false) if same_file(&paths[0], &paths[2]) => Some(Step::Copy(0)),
                    (false, false) if it.binary => Some(Step::Conflict),
                    (false, false) => Some(merge_text(&paths).map_or(Step::Conflict, Step::Merge)),
                }
            }
            [true, false, false] => Some(Step::Copy(0)),
            [false, false, true] => Some(Step::Copy(2)),
            // removed on both sides: a folder goes once its listed contents went
            [false, true, false] if it.is_dir => Some(Step::Prune),
            [false, true, false] => Some(Step::Delete),
            // added on both sides: their folders' contents are merged item by item
            [true, false, true] if it.is_dir => Some(Step::Copy(0)),
            [true, false, true] if same_file(&path(0), &path(2)) => Some(Step::Copy(0)),
            [true, false, true] => Some(Step::Conflict),
            // removed on one side: deleted when the other side did not change it
            [l, true, r] if it.is_dir && l != r => None,
            [l, true, r] if l != r => {
                let kept = if l { 0 } else { 2 };
                Some(if same_file(&path(kept), &path(BASE)) {
                    Step::Delete
                } else {
                    Step::Conflict
                })
            }
            _ => None,
        };
        if let Some(step) = step {
            steps.insert(i, step);
        }
    }
    // A folder removed on one side whose listed contents all go is removed after them.
    for (i, it) in items.iter().enumerate().rev() {
        let removed_on_one_side = it.is_dir && it.exists[BASE] && it.exists[0] != it.exists[2];
        if removed_on_one_side
            && !steps.contains_key(&i)
            && it
                .children
                .iter()
                .all(|c| matches!(steps.get(c), Some(Step::Delete | Step::Prune)))
        {
            steps.insert(i, Step::Prune);
        }
    }
    stamps.retain(|i, _| steps.contains_key(i));
    Plan {
        steps: steps.into_iter().collect(),
        stamps,
        stale,
    }
}

/// Whether `target`, the path of an item under `root`, would be written outside it: through
/// a name that is not a plain one, or a folder on the way replaced by a symbolic link.
pub(crate) fn escapes(root: &Path, rel: &str, target: &Path) -> bool {
    if rel.is_empty()
        || !Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return true;
    }
    let Ok(relative) = target.strip_prefix(root) else {
        return true;
    };
    let Some(parent) = relative.parent() else {
        return true;
    };
    if !root.is_dir() {
        return true;
    }
    let mut path = root.to_path_buf();
    for component in parent.components() {
        let Component::Normal(name) = component else {
            return true;
        };
        path.push(name);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() && !folder::destination_link(&m) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            _ => return true,
        }
    }
    false
}

/// What a path held before the merge changed it, to put back if the merge does not finish.
enum Before {
    Missing,
    Dir(fsutil::Access, fsutil::LinuxXattrs, fsutil::NativeAcl),
    File {
        copy: PathBuf,
        access: fsutil::Access,
        acl: fsutil::NativeAcl,
    },
}

/// The paths a merge changes, each with what it held before, in the order they changed.
struct Journal {
    /// The folder the copies are made in, on the volume of the files merged.
    near: PathBuf,
    root: Option<same_file::Handle>,
    /// Copies of the files changed, made on first use.
    dir: Option<tempfile::TempDir>,
    entries: Vec<(PathBuf, Before)>,
    seen: HashSet<PathBuf>,
    written: HashMap<PathBuf, Option<PathStamp>>,
    parents: HashMap<PathBuf, Option<super::folder_sync::ObjectId>>,
}

impl Journal {
    fn new(root: &Path) -> Journal {
        Journal {
            near: root.to_path_buf(),
            root: same_file::Handle::from_path(root).ok(),
            dir: None,
            entries: Vec::new(),
            seen: HashSet::new(),
            written: HashMap::new(),
            parents: HashMap::new(),
        }
    }

    fn check_destination(&self, path: &Path) -> std::io::Result<()> {
        let outside = || std::io::Error::other(tr("msg.outside_folder"));
        let rel = path.strip_prefix(&self.near).map_err(|_| outside())?;
        if rel.as_os_str().is_empty()
            || !rel.components().all(|c| matches!(c, Component::Normal(_)))
            || self.root.is_none()
            || self.root != same_file::Handle::from_path(&self.near).ok()
        {
            return Err(outside());
        }
        for component in path.ancestors().take_while(|p| *p != self.near) {
            match std::fs::symlink_metadata(component) {
                Ok(m) if !folder::destination_link(&m) && (component == path || m.is_dir()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
                Ok(_) => return Err(outside()),
            }
            if component != path {
                self.check_parent_identity(component)?;
            }
        }
        Ok(())
    }

    fn check_parent_identity(&self, path: &Path) -> std::io::Result<()> {
        if let Some(expected) = self.parents.get(path) {
            let observed = match super::folder_sync::ObjectId::at(path) {
                Ok(id) => Some(id),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            };
            if observed != *expected {
                return Err(std::io::Error::other(tr("msg.changed_since_plan")));
            }
        }
        Ok(())
    }

    fn remember_parents(&mut self, path: &Path) -> std::io::Result<()> {
        self.check_destination(path)?;
        for parent in path.ancestors().skip(1).take_while(|p| *p != self.near) {
            if !self.parents.contains_key(parent) {
                let identity = match super::folder_sync::ObjectId::at(parent) {
                    Ok(id) => Some(id),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(e) => return Err(e),
                };
                self.parents.insert(parent.to_path_buf(), identity);
            }
        }
        Ok(())
    }

    /// Where the copy of the next entry goes. The copies are kept next to the files merged, so
    /// they need no room on another disk and a deleted file is only moved; the system's
    /// temporary folder is used when that folder cannot be written.
    fn next_copy(&mut self, of: &Path) -> std::io::Result<PathBuf> {
        let dir = match &mut self.dir {
            Some(d) => d,
            none => {
                let near = tempfile::Builder::new()
                    .prefix(folder::UNDO_PREFIX)
                    .tempdir_in(&self.near);
                none.insert(match near {
                    Ok(d) => d,
                    Err(_) => tempfile::Builder::new()
                        .prefix(folder::UNDO_PREFIX)
                        .tempdir()?,
                })
            }
        };
        // Named after the file, so a copy kept after a failed undo can be told apart, but
        // short enough for any file system however long the file's name is.
        let name = of
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let mut end = name.len().min(MAX_COPY_NAME);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        Ok(dir
            .path()
            .join(format!("{}-{}", self.entries.len(), &name[..end])))
    }

    /// Keeps what `path` holds now, unless it was kept already.
    fn remember(&mut self, path: &Path) -> std::io::Result<()> {
        self.remember_parents(path)?;
        if self.seen.contains(path) {
            return Ok(());
        }
        let before = match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Before::Missing,
            Err(e) => return Err(e),
            Ok(m) if m.is_dir() => Before::Dir(
                fsutil::Access::of(&m),
                fsutil::LinuxXattrs::read(path, fsutil::Xattrs::All),
                fsutil::NativeAcl::read(path)?,
            ),
            Ok(m) if m.is_file() => {
                let acl = fsutil::NativeAcl::read(path)?;
                let copy = self.next_copy(path)?;
                std::fs::copy(path, &copy)?;
                // With its extended attributes, which a copy of the contents leaves behind.
                // Those of the user need it writable, and an access list given last may make
                // it read-only again.
                fsutil::writable_for_owner(&copy);
                if let Ok(kept) = std::fs::File::open(&copy) {
                    fsutil::copy_linux_xattrs(path, &kept, fsutil::Xattrs::All);
                }
                fsutil::writable_for_owner(&copy);
                if let Ok(modified) = m.modified() {
                    std::fs::File::options()
                        .write(true)
                        .open(&copy)?
                        .set_modified(modified)?;
                }
                Before::File {
                    copy,
                    access: fsutil::Access::of(&m),
                    acl,
                }
            }
            Ok(_) => return Err(std::io::Error::other(tr("msg.outside_folder"))),
        };
        self.seen.insert(path.to_path_buf());
        self.entries.push((path.to_path_buf(), before));
        Ok(())
    }

    /// Deletes the file `path`, moving it to the copies when it was not kept already.
    fn take(&mut self, path: &Path) -> anyhow::Result<()> {
        self.remember_parents(path)?;
        let m = std::fs::symlink_metadata(path)?;
        if !self.seen.contains(path) && m.is_file() {
            let acl = fsutil::NativeAcl::read(path)?;
            let copy = self.next_copy(path)?;
            if std::fs::rename(path, &copy).is_ok() {
                // writable, as the copies `remember` makes, for putting it back
                fsutil::make_writable(&copy);
                self.seen.insert(path.to_path_buf());
                self.entries.push((
                    path.to_path_buf(),
                    Before::File {
                        copy,
                        access: fsutil::Access::of(&m),
                        acl,
                    },
                ));
                return Ok(());
            }
        }
        self.remember(path)?;
        delete_path(path, false)
    }

    /// Keeps `path` and its `<name>.bak` when one is made, the `.bak` first so that it is put
    /// back after the file.
    fn remember_with_backup(&mut self, path: &Path, backup: bool) -> std::io::Result<()> {
        if fsutil::backs_up(path, backup) {
            self.remember(&fsutil::backup_path(path))?;
        }
        self.remember(path)
    }

    /// Keeps the folders missing on the way to `dir`, outermost first.
    fn remember_new_dirs(&mut self, dir: &Path) -> std::io::Result<()> {
        let missing: Vec<&Path> = dir
            .ancestors()
            .take_while(|d| std::fs::symlink_metadata(d).is_err())
            .collect();
        missing.into_iter().rev().try_for_each(|d| self.remember(d))
    }

    fn record_written(&mut self, since: usize) {
        for (path, before) in &self.entries[since..] {
            let written = self
                .check_destination(path)
                .ok()
                .and_then(|()| path_stamp(path));
            match (&written, before) {
                (Some(PathStamp::Dir(_, id)), Before::Missing) => {
                    self.parents.insert(path.clone(), Some(*id));
                }
                (Some(PathStamp::Missing), Before::Dir(..)) if self.parents.contains_key(path) => {
                    self.parents.insert(path.clone(), None);
                }
                _ => {}
            }
            self.written.insert(path.clone(), written);
        }
    }

    /// Puts back every path kept, the last changed first. Returns the paths it could not, and
    /// then where the copies are kept for putting them back by hand.
    fn roll_back(mut self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut failed: HashSet<PathBuf> = HashSet::new();
        let index: String = self
            .entries
            .iter()
            .filter_map(|(path, before)| match before {
                Before::File { copy, .. } => Some(format!(
                    "{}\t{}\n",
                    copy.file_name()?.to_string_lossy(),
                    path.display()
                )),
                _ => None,
            })
            .collect();
        for (path, before) in std::mem::take(&mut self.entries).into_iter().rev() {
            // A `.bak` the merge made is the other copy of a file not put back.
            if matches!(before, Before::Missing)
                && failed.iter().any(|f| fsutil::backup_path(f) == path)
            {
                continue;
            }
            let result = if let Err(e) = self
                .check_destination(&path)
                .and_then(|()| self.check_parent_identity(&path))
            {
                Err(e)
            } else if self
                .written
                .get(&path)
                .is_some_and(|expected| expected.is_none() || *expected != path_stamp(&path))
            {
                Err(std::io::Error::other(tr("msg.changed_since_plan")))
            } else {
                let restored_dir = matches!(&before, Before::Dir(..));
                restore(&path, before).and_then(|()| {
                    if restored_dir && self.parents.contains_key(&path) {
                        self.parents
                            .insert(path.clone(), Some(super::folder_sync::ObjectId::at(&path)?));
                    }
                    Ok(())
                })
            };
            if let Err(e) = result {
                errors.push(crate::i18n::trf(
                    "msg.folder_merge_undo_failed",
                    &[
                        ("file", path.display().to_string()),
                        ("error", e.to_string()),
                    ],
                ));
                failed.insert(path);
            }
        }
        if !errors.is_empty() {
            if let Some(dir) = self.dir.take() {
                // which file each copy was, as the copies are named after the file only
                let _ = std::fs::write(dir.path().join(COPY_INDEX), index);
                errors.push(crate::i18n::trf(
                    "msg.folder_merge_copies_kept",
                    &[("folder", dir.keep().display().to_string())],
                ));
            }
        }
        errors
    }

    /// Removes the copies after a merge that needs no undo; a warning if they stay.
    fn finish(mut self) -> Option<String> {
        let dir = self.dir.take()?;
        let folder = dir.path().display().to_string();
        dir.close().err().map(|e| {
            crate::i18n::trf(
                "msg.folder_merge_copies_left",
                &[("folder", folder), ("error", e.to_string())],
            )
        })
    }
}

/// The longest file name part of a copy's name, in bytes.
const MAX_COPY_NAME: usize = 100;
/// The file in a kept copies folder that names the file each copy was.
const COPY_INDEX: &str = "index.txt";

fn restore(path: &Path, before: Before) -> std::io::Result<()> {
    let now = std::fs::symlink_metadata(path);
    if let Err(e) = &now {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(std::io::Error::new(e.kind(), e.to_string()));
        }
    }
    let now = now.ok();
    match before {
        Before::Missing => match now {
            None => Ok(()),
            Some(m) if m.is_dir() => std::fs::remove_dir(path),
            Some(_) => {
                // Only Windows keeps a read-only file from being deleted.
                if cfg!(windows) {
                    fsutil::make_writable(path);
                }
                std::fs::remove_file(path)
            }
        },
        Before::Dir(access, xattrs, acl) => match now {
            None => {
                std::fs::create_dir(path)?;
                // Its default access list and labels too, before its owner and permissions.
                xattrs.give_to_path(path);
                access.restore(path)?;
                acl.restore(path)
            }
            Some(m) if m.is_dir() => Ok(()),
            Some(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        },
        Before::File { copy, access, acl } => {
            if now.as_ref().is_some_and(|m| m.is_dir()) {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            // Moved back when nothing is there, so it is the same file with its links and
            // extended attributes; otherwise replaced in one step, so a failure leaves the
            // file as the merge left it.
            let copied = now.is_some() || super::folder_sync::move_new(&copy, path).is_err();
            if copied {
                if now.is_some() {
                    fsutil::copy_atomic(&copy, path, false)
                } else {
                    fsutil::copy_atomic_new(&copy, path)
                }
                .map_err(std::io::Error::other)?;
                // Writable for its attributes; its permissions are put back last.
                fsutil::writable_for_owner(path);
            }
            if copied {
                // The copy has those of the file the merge wrote: the kept ones go back, and
                // an access list the kept file did not have goes.
                if let Ok(file) = std::fs::File::open(path) {
                    if !fsutil::copy_linux_xattrs(&copy, &file, fsutil::Xattrs::All) {
                        fsutil::drop_linux_acl(&file);
                    }
                }
            }
            access.restore(path)?;
            if copied {
                acl.restore(path)?;
            }
            Ok(())
        }
    }
}

/// Carries out the plan, with the setting for backups. Returns how many items changed and
/// the errors, each naming its item.
#[cfg(test)]
pub fn apply(
    plan: Plan,
    items: &[DirItem],
    roots: &[PathBuf],
    use_recycle_bin: bool,
) -> (usize, Vec<String>) {
    apply_with(plan, items, roots, use_recycle_bin, fsutil::backup_on())
}

/// [`apply`], keeping the middle files it replaces as `<name>.bak` with `backup`.
#[cfg(test)]
pub fn apply_with(
    plan: Plan,
    items: &[DirItem],
    roots: &[PathBuf],
    use_recycle_bin: bool,
    backup: bool,
) -> (usize, Vec<String>) {
    apply_until(plan, items, roots, use_recycle_bin, backup, &|| false)
}

/// Carries out the plan all or nothing, keeping the middle files it replaces as `<name>.bak`
/// with `backup`. Every item is checked before anything is written, and when a change fails
/// or `stop` returns true, the changes made so far are undone. A file whose `<name>.bak` is
/// itself listed is not merged with `backup`. A file sent to the trash is put back from a
/// copy, so the trash keeps one too. Returns how many items changed and the errors.
pub fn apply_until(
    plan: Plan,
    items: &[DirItem],
    roots: &[PathBuf],
    use_recycle_bin: bool,
    backup: bool,
    stop: &dyn Fn() -> bool,
) -> (usize, Vec<String>) {
    let mut perf = crate::perf_monitor::op("folder.merge").always().total();
    perf.set("steps", plan.steps.len());
    if !plan.stale.is_empty() {
        perf.set("done", 0);
        let errors = plan.stale.iter().map(|&i| {
            format!(
                "{}: {}",
                items[i].rel_path(),
                tr("msg.changed_since_compare")
            )
        });
        return (0, errors.collect());
    }
    let folds = Folds::new(roots);
    let listed: HashSet<(Option<usize>, String)> = items
        .iter()
        .map(|it| (it.parent, folds.key(&it.rel_dir, &it.name)))
        .collect();
    let mut errors = Vec::new();
    let mut journal = Journal::new(&roots[BASE]);
    for (i, step) in &plan.steps {
        let it = &items[*i];
        let target = it.path(&roots[BASE]);
        let bak = (
            it.parent,
            folds.key(&it.rel_dir, &format!("{}.bak", it.name)),
        );
        let replaces = matches!(step, Step::Copy(_) | Step::Merge(_)) && target.is_file();
        let problem = if backup && replaces && listed.contains(&bak) {
            Some("msg.backup_listed")
        } else if !matches!(step, Step::Conflict)
            && plan
                .stamps
                .get(i)
                .is_some_and(|s| Some(*s) != stamp(it, roots))
        {
            // a conflict is left as it is, so a change to it does no harm
            Some("msg.changed_since_plan")
        } else if !matches!(step, Step::Conflict) && journal.check_destination(&target).is_err() {
            Some("msg.outside_folder")
        } else if matches!(step, Step::Copy(_)) && !it.is_dir && target.is_dir() {
            // A folder there now is not replaced: it may hold files the merge does not list.
            Some("msg.changed_since_plan")
        } else {
            None
        };
        if let Some(key) = problem {
            errors.push(format!("{}: {}", it.rel_path(), tr(key)));
        }
    }
    if !errors.is_empty() {
        errors.push(tr("msg.folder_merge_not_applied").to_string());
        perf.set("done", 0);
        return (0, errors);
    }

    let mut done = 0;
    let mut prune = Vec::new();
    let mut failure = None;
    let mut warnings = Vec::new();
    let backup_note = |path: &str, error: &dyn std::fmt::Display| {
        format!(
            "{path}: {}",
            crate::i18n::trf("msg.backup_warning", &[("error", error.to_string())])
        )
    };
    for (i, step) in plan.steps {
        if stop() {
            failure = Some(tr("msg.folder_merge_stopped").to_string());
            break;
        }
        let it = &items[i];
        let target = it.path(&roots[BASE]);
        // again just before writing: another program may have changed it since the check
        if !it.is_dir
            && !matches!(step, Step::Conflict)
            && plan
                .stamps
                .get(&i)
                .is_some_and(|s| Some(*s) != stamp(it, roots))
        {
            failure = Some(format!(
                "{}: {}",
                it.rel_path(),
                tr("msg.changed_since_plan")
            ));
            break;
        }
        if !matches!(step, Step::Conflict) {
            if let Err(e) = journal.check_destination(&target) {
                failure = Some(format!("{}: {e}", it.rel_path()));
                break;
            }
        }
        let since = journal.entries.len();
        let r = match step {
            Step::Copy(_) if it.is_dir => journal
                .remember_new_dirs(&target)
                .and_then(|()| std::fs::create_dir_all(&target))
                .map_err(Into::into),
            Step::Copy(from) => {
                let copied = target
                    .parent()
                    .map_or(Ok(()), |p| journal.remember_new_dirs(p))
                    .and_then(|()| journal.remember_with_backup(&target, backup))
                    .map_err(Into::into)
                    .and_then(|()| {
                        fsutil::copy_atomic_with_backup_warning(
                            &it.path(&roots[from]),
                            &target,
                            backup,
                        )
                    });
                match copied {
                    Ok(warning) => {
                        if let Some(warning) = warning {
                            warnings.push(backup_note(&it.rel_path(), &warning));
                        }
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            Step::Delete if use_recycle_bin => journal
                .remember(&target)
                .map_err(Into::into)
                .and_then(|()| delete_path(&target, true)),
            Step::Delete => journal.take(&target),
            Step::Prune => {
                prune.push(i);
                continue;
            }
            Step::Merge(mut doc) => {
                match journal
                    .remember_with_backup(&target, backup)
                    .map_err(Into::into)
                    .and_then(|()| doc.save_with(backup))
                {
                    Ok(warning) => {
                        if let Some(warning) = warning {
                            warnings.push(backup_note(&it.rel_path(), &warning));
                        }
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            Step::Conflict => continue,
        };
        journal.record_written(since);
        match r {
            Ok(()) => done += 1,
            Err(e) => {
                failure = Some(format!("{}: {e:#}", it.rel_path()));
                break;
            }
        }
    }
    // innermost folders first; a folder still holding files the filter hides stays
    for i in prune.into_iter().rev() {
        if failure.is_some() {
            break;
        }
        if stop() {
            failure = Some(tr("msg.folder_merge_stopped").to_string());
            break;
        }
        let dir = items[i].path(&roots[BASE]);
        let since = journal.entries.len();
        let result = journal
            .check_destination(&dir)
            .and_then(|()| journal.check_parent_identity(&dir))
            .and_then(|()| journal.remember(&dir))
            .and_then(|()| std::fs::remove_dir(&dir));
        journal.record_written(since);
        match result {
            Ok(()) => done += 1,
            Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => failure = Some(format!("{}: {e}", items[i].rel_path())),
        }
    }
    let Some(failure) = failure else {
        perf.set("done", done);
        warnings.extend(journal.finish());
        return (done, warnings);
    };
    perf.set("done", 0);
    let mut errors = vec![failure];
    let undo = journal.roll_back();
    if undo.is_empty() {
        errors.push(tr("msg.folder_merge_undone").to_string());
    }
    errors.extend(undo);
    (0, errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::DiffOptions;
    use crate::core::filter::FileFilter;
    use crate::core::folder::{FolderOptions, Progress, Scanner};

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn scan(roots: &[PathBuf]) -> Vec<DirItem> {
        Scanner {
            roots,
            filter: &FileFilter::parse_mask("!*.log"),
            fopts: &FolderOptions::default(),
            dopts: &DiffOptions::default(),
            progress: &Progress::default(),
        }
        .run()
    }

    /// Three empty folders: left, middle (the common ancestor) and right.
    fn folders() -> (Vec<tempfile::TempDir>, Vec<PathBuf>) {
        let dirs: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let roots = dirs.iter().map(|d| d.path().to_path_buf()).collect();
        (dirs, roots)
    }

    fn step_of<'a>(plan: &'a Plan, items: &[DirItem], rel: &str) -> Option<&'a Step> {
        plan.steps
            .iter()
            .find(|(i, _)| items[*i].rel_path() == rel)
            .map(|(_, s)| s)
    }

    fn read(root: &Path, rel: &str) -> String {
        std::fs::read_to_string(root.join(rel)).unwrap()
    }

    #[test]
    fn confirmation_rejects_same_size_destination_edits_even_when_mtime_is_restored() {
        let (_dirs, roots) = folders();
        write(&roots[0], "a.txt", "LEFT\n");
        write(&roots[1], "a.txt", "base\n");
        write(&roots[2], "a.txt", "base\n");
        let items = scan(&roots);
        let plan = plan(&items, &roots);
        let path = roots[1].join("a.txt");
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        write(&roots[1], "a.txt", "user\n");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let (changed, errors) = apply_with(plan, &items, &roots, false, false);
        assert_eq!(changed, 0);
        assert!(!errors.is_empty());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "user\n");
    }

    #[test]
    fn failed_root_scan_never_turns_into_merge_deletions() {
        let (_dirs, roots) = folders();
        write(&roots[1], "keep.txt", "keep\n");
        write(&roots[2], "keep.txt", "keep\n");
        std::fs::remove_dir(&roots[0]).unwrap();
        let items = scan(&roots);
        assert!(items.iter().any(|it| it.status == CmpStatus::Error));
        let p = plan(&items, &roots);
        assert_eq!(p.counts().deletes, 0);
        assert_eq!(p.counts().conflicts, 1);
        apply(p, &items, &roots, false);
        assert_eq!(read(&roots[1], "keep.txt"), "keep\n");
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_subtrees_are_errors_instead_of_missing_files() {
        use std::os::unix::fs::PermissionsExt;
        let (_dirs, roots) = folders();
        for root in &roots {
            write(root, "sub/keep.txt", "keep\n");
        }
        let sub = roots[0].join("sub");
        let perms = std::fs::metadata(&sub).unwrap().permissions();
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
        let denied = std::fs::read_dir(&sub).is_err();
        let items = scan(&roots);
        std::fs::set_permissions(&sub, perms).unwrap();
        // Root users can enumerate mode-000 directories.
        if !denied {
            return;
        }
        let it = items.iter().find(|it| it.name == "sub").unwrap();
        assert_eq!(it.status, CmpStatus::Error);
        assert!(it.error.is_some());
        assert_eq!(crate::core::folder::status_counts(&items).3, 1);
        assert!(!items.iter().any(|it| it.name == "keep.txt"));
        let p = plan(&items, &roots);
        assert_eq!(p.counts().deletes, 0);
        assert_eq!(p.counts().conflicts, 1);
        apply(p, &items, &roots, false);
        assert_eq!(read(&roots[1], "sub/keep.txt"), "keep\n");
    }

    #[test]
    fn merges_folders_into_the_middle() {
        let dirs: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let [l, b, r] = [dirs[0].path(), dirs[1].path(), dirs[2].path()];
        for root in [l, b, r] {
            write(root, "same.txt", "same\n");
            write(root, "gone/old.txt", "old\n");
        }
        write(b, "left_changed.txt", "base\n");
        write(l, "left_changed.txt", "left\n");
        write(r, "left_changed.txt", "base\n");
        write(b, "both.txt", "1\n2\n3\n4\n5\n");
        write(l, "both.txt", "one\n2\n3\n4\n5\n");
        write(r, "both.txt", "1\n2\n3\n4\nfive\n");
        write(b, "conflict.txt", "x\n");
        write(l, "conflict.txt", "left\n");
        write(r, "conflict.txt", "right\n");
        write(r, "new/added.txt", "new\n");
        write(b, "removed.txt", "keep?\n");
        write(l, "removed.txt", "keep?\n");
        for root in [b, r] {
            write(root, "spaces.txt", "a b\n");
        }
        write(l, "spaces.txt", "a  b\n");
        std::fs::remove_dir_all(r.join("gone")).unwrap();
        // hidden by the filter: left alone
        write(b, "gone/hidden.log", "keep\n");
        write(l, "only_left/hidden.log", "not copied\n");
        write(l, "only_left/shown.txt", "copied\n");

        let roots: Vec<PathBuf> = [l, b, r].iter().map(|p| p.to_path_buf()).collect();
        let mut items = scan(&roots);
        // as a compare ignoring whitespace would report it
        let spaces = items.iter().position(|i| i.name == "spaces.txt").unwrap();
        items[spaces].status = CmpStatus::Identical;
        assert!(items.iter().all(|i| !i.name.ends_with(".log")));
        let plan = plan(&items, &roots);
        assert_eq!(
            plan.counts(),
            Counts {
                copies: 6,
                deletes: 3,
                merges: 1,
                conflicts: 1
            }
        );
        let (done, errors) = apply(plan, &items, &roots, false);
        // every step but the pruned folder, which still holds the hidden file
        assert_eq!((done, errors.len()), (9, 0), "{errors:?}");
        assert_eq!(read(b, "left_changed.txt"), "left\n");
        assert_eq!(read(b, "spaces.txt"), "a  b\n");
        assert_eq!(read(b, "both.txt"), "one\n2\n3\n4\nfive\n");
        assert_eq!(read(b, "conflict.txt"), "x\n");
        assert_eq!(read(b, "new/added.txt"), "new\n");
        assert!(!b.join("removed.txt").exists());
        assert!(!b.join("gone/old.txt").exists());
        assert_eq!(read(b, "gone/hidden.log"), "keep\n");
        assert_eq!(read(b, "only_left/shown.txt"), "copied\n");
        assert!(!b.join("only_left/hidden.log").exists());

        // a folder whose listed contents all go is removed once empty
        let fresh: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let fresh_roots: Vec<PathBuf> = fresh.iter().map(|d| d.path().to_path_buf()).collect();
        for root in &fresh_roots[..2] {
            write(root, "d/x.txt", "x\n");
        }
        let items = scan(&fresh_roots);
        let p = super::plan(&items, &fresh_roots);
        assert_eq!(apply(p, &items, &fresh_roots, false), (2, Vec::new()));
        assert!(!fresh_roots[BASE].join("d").exists());

        // a file changed after planning is not overwritten
        write(l, "late.txt", "left\n");
        let items = scan(&roots);
        let p = super::plan(&items, &roots);
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(b, "late.txt", "edited meanwhile\n");
        let (_, errors) = apply(p, &items, &roots, false);
        assert!(errors[0].starts_with("late.txt"), "{errors:?}");
        assert_eq!(read(b, "late.txt"), "edited meanwhile\n");
    }

    #[test]
    fn text_merges_keep_bytes_and_settings_of_either_side() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        let put = |root: &Path, rel: &str, bytes: &[u8]| {
            std::fs::write(root.join(rel), bytes).unwrap();
        };
        // binary, as Size, Date or Quick contents compares report it: never merged as text
        put(b, "data.bin", b"a\nb\0\nc\nd\ne\n");
        put(l, "data.bin", b"A\nb\0\nc\nd\ne\n");
        put(r, "data.bin", b"a\nb\0\nc\nd\nE\n");
        // the left side's line endings with the right side's edit
        put(b, "eol.txt", b"a\r\nb\r\nc\r\nd\r\ne\r\n");
        put(l, "eol.txt", b"a\nb\nc\nd\ne\n");
        put(r, "eol.txt", b"a\r\nb\r\nc\r\nd\r\nE\r\n");
        // a final newline added on one side, a byte order mark on the other
        put(b, "end.txt", b"a\nb\nc\nd\ne");
        put(l, "end.txt", b"A\nb\nc\nd\ne\n");
        put(r, "end.txt", b"\xEF\xBB\xBFa\nb\nc\nd\nE");
        // mixed line endings would come back as one kind
        put(b, "mixed.txt", b"a\nb\r\nc\nd\ne\n");
        put(l, "mixed.txt", b"A\nb\r\nc\nd\ne\n");
        put(r, "mixed.txt", b"a\nb\r\nc\nd\nE\n");
        // line endings changed differently on both sides
        put(b, "apart.txt", b"a\nb\nc\nd\ne\n");
        put(l, "apart.txt", b"A\r\nb\r\nc\r\nd\r\ne\r\n");
        put(r, "apart.txt", b"a\rb\rc\rd\rE\r");
        // a side left without line breaks keeps the others' line endings
        put(b, "oneline.txt", b"a\r\nb");
        put(l, "oneline.txt", b"a");
        put(r, "oneline.txt", b"z\r\na\r\nb");
        // UTF-16 on one side, the byte order mark dropped on the other
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("a\nb\nc\nd\ne\n".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        put(b, "utf16.txt", b"\xEF\xBB\xBFa\nb\nc\nd\ne\n");
        put(l, "utf16.txt", &utf16);
        put(r, "utf16.txt", b"a\nb\nc\nd\nE\n");
        // folders added empty on both sides
        for root in [l, r] {
            std::fs::create_dir(root.join("empty")).unwrap();
        }
        let mut items = scan(&roots);
        for it in &mut items {
            it.binary = false;
        }
        let plan = plan(&items, &roots);
        for name in ["data.bin", "mixed.txt", "apart.txt", "utf16.txt"] {
            assert!(
                matches!(step_of(&plan, &items, name), Some(Step::Conflict)),
                "{name}"
            );
        }
        let (_, errors) = apply_with(plan, &items, &roots, false, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            std::fs::read(b.join("data.bin")).unwrap(),
            b"a\nb\0\nc\nd\ne\n"
        );
        assert_eq!(read(b, "eol.txt"), "a\nb\nc\nd\nE\n");
        assert_eq!(
            std::fs::read(b.join("end.txt")).unwrap(),
            b"\xEF\xBB\xBFA\nb\nc\nd\nE\n"
        );
        assert_eq!(read(b, "mixed.txt"), "a\nb\r\nc\nd\ne\n");
        assert_eq!(read(b, "apart.txt"), "a\nb\nc\nd\ne\n");
        assert_eq!(read(b, "oneline.txt"), "z\r\na");
        assert!(b.join("empty").is_dir());
    }

    #[test]
    fn backups_never_replace_compared_files() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        for root in [l, b, r] {
            write(root, "a.txt.bak", "precious\n");
        }
        write(b, "a.txt", "old\n");
        write(r, "a.txt", "old\n");
        write(l, "a.txt", "new\n");
        let items = scan(&roots);
        let (done, errors) = apply_with(plan(&items, &roots), &items, &roots, false, true);
        assert_eq!((done, errors.len()), (0, 2), "{errors:?}");
        assert_eq!(read(b, "a.txt"), "old\n");
        assert_eq!(read(b, "a.txt.bak"), "precious\n");
        let (done, errors) = apply_with(plan(&items, &roots), &items, &roots, false, false);
        assert_eq!((done, errors.len()), (1, 0), "{errors:?}");
        assert_eq!(read(b, "a.txt"), "new\n");
    }

    #[test]
    fn changes_of_each_side_alone_and_of_both() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        write(l, "added_left.txt", "L\n");
        write(r, "added_right.txt", "R\n");
        for root in [l, r] {
            write(root, "added_same.txt", "same\n");
        }
        write(l, "added_apart.txt", "left\n");
        write(r, "added_apart.txt", "right\n");
        for root in [b, r] {
            write(root, "deleted_left.txt", "base\n");
        }
        write(b, "deleted_both.txt", "base\n");
        write(b, "deleted_changed.txt", "base\n");
        write(r, "deleted_changed.txt", "changed\n");
        write(b, "changed_same.txt", "base\n");
        for root in [l, r] {
            write(root, "changed_same.txt", "new\n");
        }
        // renamed on the left, and to other names on both sides
        for root in [b, r] {
            write(root, "renamed.txt", "moved\n");
        }
        write(l, "renamed_left.txt", "moved\n");
        write(b, "renamed_apart.txt", "body\n");
        write(l, "renamed_l.txt", "body\n");
        write(r, "renamed_r.txt", "body\n");
        // the same bytes, written at other times
        for root in [l, b, r] {
            write(root, "touched.txt", "same\n");
        }
        let past = SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(l.join("touched.txt"))
            .unwrap()
            .set_modified(past)
            .unwrap();

        let items = scan(&roots);
        let plan = plan(&items, &roots);
        assert!(plan.stale.is_empty());
        let conflicts: Vec<String> = plan
            .items_where(|s| matches!(s, Step::Conflict))
            .into_iter()
            .map(|i| items[i].rel_path())
            .collect();
        assert_eq!(conflicts, ["added_apart.txt", "deleted_changed.txt"]);
        assert!(step_of(&plan, &items, "touched.txt").is_none());
        let (_, errors) = apply(plan, &items, &roots, false);
        assert!(errors.is_empty(), "{errors:?}");
        let mut names: Vec<String> = std::fs::read_dir(b)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "added_left.txt",
                "added_right.txt",
                "added_same.txt",
                "changed_same.txt",
                "deleted_changed.txt",
                "renamed_l.txt",
                "renamed_left.txt",
                "renamed_r.txt",
                "touched.txt",
            ]
        );
        // a conflict keeps the middle as it was; nothing of either side is lost
        assert_eq!(read(b, "deleted_changed.txt"), "base\n");
        assert_eq!(read(l, "added_apart.txt"), "left\n");
        assert_eq!(read(r, "added_apart.txt"), "right\n");
        assert_eq!(read(b, "changed_same.txt"), "new\n");
    }

    #[test]
    fn binary_files_and_nested_and_empty_folders() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        let bin =
            |root: &Path, rel: &str, bytes: &[u8]| std::fs::write(root.join(rel), bytes).unwrap();
        bin(b, "both.bin", b"\0base");
        bin(l, "both.bin", b"\0left");
        bin(r, "both.bin", b"\0right");
        bin(b, "one.bin", b"\0base");
        bin(l, "one.bin", b"\0base");
        bin(r, "one.bin", b"\0right");
        write(r, "deep/er/still/x.txt", "x\n");
        std::fs::create_dir_all(l.join("empty")).unwrap();
        // removed on both sides: the listed file goes, the hidden one and its folder stay
        write(b, "dropped/a.txt", "a\n");
        write(b, "dropped/keep.log", "log\n");
        write(b, "dropped/inner/b.txt", "b\n");

        let items = scan(&roots);
        let plan = plan(&items, &roots);
        assert!(matches!(
            step_of(&plan, &items, "both.bin"),
            Some(Step::Conflict)
        ));
        let (_, errors) = apply(plan, &items, &roots, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(std::fs::read(b.join("both.bin")).unwrap(), b"\0base");
        assert_eq!(std::fs::read(b.join("one.bin")).unwrap(), b"\0right");
        assert_eq!(read(b, "deep/er/still/x.txt"), "x\n");
        assert!(b.join("empty").is_dir());
        assert!(!b.join("dropped/a.txt").exists() && !b.join("dropped/inner").exists());
        assert_eq!(read(b, "dropped/keep.log"), "log\n");
    }

    #[test]
    fn a_file_and_a_folder_of_one_name_are_left_alone() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        for root in [b, r] {
            write(root, "x", "file\n");
        }
        write(l, "x/inside.txt", "now a folder\n");
        for root in [l, b, r] {
            write(root, "y/kept.txt", "folder\n");
        }
        std::fs::remove_dir_all(r.join("y")).unwrap();
        write(r, "y", "now a file\n");

        let items = scan(&roots);
        let plan = plan(&items, &roots);
        assert!(plan.stale.is_empty());
        assert_eq!(plan.changes(), 0, "{:?}", plan.counts());
        assert_eq!(plan.counts().conflicts, 4);
        let (_, errors) = apply(plan, &items, &roots, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(read(b, "x"), "file\n");
        assert_eq!(read(b, "y/kept.txt"), "folder\n");
    }

    #[test]
    fn results_older_than_the_files_stop_the_merge() {
        let (_dirs, roots) = folders();
        let [l, b] = [&roots[0], &roots[1]];
        write(l, "new.txt", "left\n");
        write(l, "other.txt", "left\n");
        let items = scan(&roots);
        // made in the middle after the compare: the left one is not copied over it
        write(b, "new.txt", "mine\n");
        let plan = plan(&items, &roots);
        assert_eq!(plan.stale.len(), 1);
        let (done, errors) = apply(plan, &items, &roots, false);
        assert_eq!((done, errors.len()), (0, 1), "{errors:?}");
        assert!(errors[0].starts_with("new.txt"));
        assert_eq!(read(b, "new.txt"), "mine\n");
        assert!(!b.join("other.txt").exists());
    }

    #[test]
    fn errors_of_the_compare_are_conflicts() {
        let (_dirs, roots) = folders();
        for root in &roots {
            write(root, "a.txt", "a\n");
        }
        write(&roots[0], "a.txt", "changed\n");
        let mut items = scan(&roots);
        items[0].status = CmpStatus::Error;
        let plan = plan(&items, &roots);
        assert_eq!(plan.counts().conflicts, 1);
        assert_eq!(plan.changes(), 0);
    }

    #[test]
    fn names_that_leave_the_folder_are_refused() {
        let (_dirs, roots) = folders();
        write(&roots[0], "x.txt", "x\n");
        let mut items = scan(&roots);
        let target = items[0].path(&roots[BASE]);
        assert!(!escapes(&roots[BASE], &items[0].rel_path(), &target));
        items[0].rel_dir = "..".into();
        let target = items[0].path(&roots[BASE]);
        assert!(escapes(&roots[BASE], &items[0].rel_path(), &target));
    }

    #[test]
    fn replaced_files_are_kept_as_backups() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        for root in [b, r] {
            write(root, "a.txt", "old\n");
        }
        write(l, "a.txt", "new\n");
        let mut perm = std::fs::metadata(b.join("a.txt")).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(b.join("a.txt"), perm).unwrap();
        let items = scan(&roots);
        let plan = plan(&items, &roots);
        let (done, errors) = apply_with(plan, &items, &roots, false, true);
        assert_eq!((done, errors.len()), (1, 0), "{errors:?}");
        assert_eq!(read(b, "a.txt"), "new\n");
        assert_eq!(read(b, "a.txt.bak"), "old\n");
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_not_followed() {
        use std::os::unix::fs::symlink;
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "outside\n").unwrap();
        symlink(&secret, b.join("link.txt")).unwrap();
        symlink(&secret, r.join("link.txt")).unwrap();
        write(l, "link.txt", "replaced\n");
        for root in [l, b, r] {
            write(root, "sub/same.txt", "s\n");
        }
        write(l, "sub/new.txt", "new\n");

        let items = scan(&roots);
        let plan = plan(&items, &roots);
        assert!(matches!(
            step_of(&plan, &items, "link.txt"),
            Some(Step::Conflict)
        ));
        // a folder of the middle turned into a link to elsewhere after planning
        std::fs::remove_dir_all(b.join("sub")).unwrap();
        symlink(outside.path(), b.join("sub")).unwrap();
        let (done, errors) = apply(plan, &items, &roots, false);
        assert_eq!(done, 0);
        assert!(
            errors.iter().any(|e| e.starts_with("sub/new.txt")),
            "{errors:?}"
        );
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "outside\n");
        assert!(!outside.path().join("new.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_step_undoes_the_whole_merge() {
        use std::os::unix::fs::PermissionsExt;
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        for root in [b, r] {
            write(root, "locked/a.txt", "old\n");
            write(root, "b.txt", "old\n");
        }
        write(l, "locked/a.txt", "old\n");
        write(l, "locked/new.txt", "new\n");
        write(l, "b.txt", "new\n");
        let items = scan(&roots);
        let plan = plan(&items, &roots);
        let locked = b.join("locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Root may write anyway; then there is nothing to test.
        let writable = std::fs::write(locked.join("probe"), "").is_ok();
        let (done, errors) = apply(plan, &items, &roots, false);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if writable {
            return;
        }
        assert_eq!(done, 0);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].starts_with("locked/new.txt"), "{errors:?}");
        assert_eq!(errors[1], tr("msg.folder_merge_undone").to_string());
        assert!(!b.join("locked/new.txt").exists());
        assert_eq!(read(b, "b.txt"), "old\n");
    }

    #[test]
    fn a_stopped_merge_puts_everything_back() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        for root in [b, r] {
            write(root, "a.txt", "old\n");
            write(root, "removed.txt", "rm\n");
            write(root, "gone/old.txt", "g\n");
        }
        write(l, "a.txt", "new\n");
        write(l, "new/deep/added.txt", "added\n");
        let a = b.join("a.txt");
        let mtime = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(&a)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        let mut perm = std::fs::metadata(&a).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&a, perm).unwrap();
        let items = scan(&roots);
        let plan = plan(&items, &roots);
        assert!(matches!(step_of(&plan, &items, "gone"), Some(Step::Prune)));

        // stopped at the first folder to remove, once every file has changed
        let steps = plan.steps.len();
        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > steps
        };
        let (done, errors) = apply_until(plan, &items, &roots, false, true, &stop);
        assert_eq!(done, 0);
        assert_eq!(
            errors,
            [
                tr("msg.folder_merge_stopped"),
                tr("msg.folder_merge_undone")
            ]
        );
        assert_eq!(read(b, "a.txt"), "old\n");
        let md = std::fs::metadata(&a).unwrap();
        assert!(md.permissions().readonly());
        assert_eq!(md.modified().unwrap(), mtime);
        assert!(!b.join("a.txt.bak").exists());
        assert_eq!(read(b, "removed.txt"), "rm\n");
        assert_eq!(read(b, "gone/old.txt"), "g\n");
        assert!(!b.join("new").exists());

        // stopped before it starts
        let items = scan(&roots);
        let plan = super::plan(&items, &roots);
        let (done, errors) = apply_until(plan, &items, &roots, false, true, &|| true);
        assert_eq!(done, 0);
        assert_eq!(errors[0], tr("msg.folder_merge_stopped").to_string());
        assert_eq!(read(b, "a.txt"), "old\n");
    }

    #[test]
    fn a_conflicted_file_changed_during_the_merge_is_left_alone() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        write(b, "a.txt", "old\n");
        write(r, "a.txt", "old\n");
        write(l, "a.txt", "new\n");
        write(b, "z.txt", "base\n");
        write(l, "z.txt", "left\n");
        write(r, "z.txt", "right\n");
        let items = scan(&roots);
        let plan = plan(&items, &roots);
        assert!(matches!(
            step_of(&plan, &items, "z.txt"),
            Some(Step::Conflict)
        ));
        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                write(b, "z.txt", "resolved by hand\n");
            }
            false
        };
        let (done, errors) = apply_until(plan, &items, &roots, false, false, &stop);
        assert_eq!(done, 1, "{errors:?}");
        assert_eq!(read(b, "a.txt"), "new\n");
        assert_eq!(read(b, "z.txt"), "resolved by hand\n");
    }

    #[test]
    fn a_file_changed_during_the_merge_stops_it() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        for root in [b, r] {
            write(root, "a.txt", "old\n");
            write(root, "z.txt", "old\n");
        }
        write(l, "a.txt", "new\n");
        write(l, "z.txt", "new\n");
        let items = scan(&roots);
        let plan = plan(&items, &roots);
        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            if asked.get() == 2 {
                write(b, "z.txt", "edited meanwhile\n");
            }
            false
        };
        let (done, errors) = apply_until(plan, &items, &roots, false, false, &stop);
        assert_eq!(done, 0);
        assert!(errors[0].starts_with("z.txt"), "{errors:?}");
        assert_eq!(errors[1], tr("msg.folder_merge_undone").to_string());
        assert_eq!(read(b, "a.txt"), "old\n");
        assert_eq!(read(b, "z.txt"), "edited meanwhile\n");
        let left: Vec<_> = std::fs::read_dir(b)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".oxidemerge-undo"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[cfg(unix)]
    #[test]
    fn merge_refuses_a_destination_parent_redirected_after_preflight() {
        let (_dirs, roots) = folders();
        let outside = tempfile::tempdir().unwrap();
        for root in &roots {
            std::fs::create_dir(root.join("nested")).unwrap();
        }
        write(&roots[0], "nested/new.txt", "new");
        let items = scan(&roots);
        let plan = plan(&items, &roots);
        let parent = roots[BASE].join("nested");
        let swapped = std::cell::Cell::new(false);
        let (done, errors) = apply_until(plan, &items, &roots, false, false, &|| {
            if !swapped.replace(true) {
                std::fs::remove_dir(&parent).unwrap();
                std::os::unix::fs::symlink(outside.path(), &parent).unwrap();
            }
            false
        });
        assert_eq!(done, 0);
        assert!(errors.iter().any(|e| e.contains("new.txt")), "{errors:?}");
        assert!(!outside.path().join("new.txt").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_merge_recovery_copy_restores_its_original_acl() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file.txt");
        std::fs::write(&target, "old").unwrap();
        let status = std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone deny write"])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success());
        let acl = |path: &Path| fsutil::mac_acl(&std::fs::File::open(path).unwrap());
        let initial = acl(&target).unwrap();
        let mut journal = Journal::new(dir.path());
        journal.remember(&target).unwrap();
        std::fs::remove_file(&target).unwrap();
        std::fs::write(&target, "replacement").unwrap();
        assert!(std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone deny write"])
            .arg(&target)
            .status()
            .unwrap()
            .success());
        journal.record_written(0);
        let errors = journal.roll_back();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
        assert_eq!(acl(&target), Some(initial));
    }

    #[cfg(unix)]
    #[test]
    fn rollback_refuses_a_destination_parent_redirected_after_a_delete() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let parent = dir.path().join("nested");
        let target = parent.join("deleted.txt");
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(&target, b"old").unwrap();
        let mut journal = Journal::new(dir.path());
        journal.take(&target).unwrap();
        journal.record_written(0);
        std::fs::remove_dir(&parent).unwrap();
        std::os::unix::fs::symlink(outside.path(), &parent).unwrap();

        let errors = journal.roll_back();
        assert!(
            errors.iter().any(|e| e.contains("deleted.txt")),
            "{errors:?}"
        );
        assert!(!outside.path().join("deleted.txt").exists());
    }

    #[test]
    fn rollback_keeps_a_deleted_file_out_of_a_replacement_parent() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("nested");
        let target = parent.join("deleted.txt");
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(&target, "original").unwrap();
        let mut journal = Journal::new(root.path());
        journal.take(&target).unwrap();
        journal.record_written(0);
        let Before::File { copy, .. } = &journal.entries[0].1 else {
            panic!("missing recovery copy")
        };
        let copy = copy.clone();
        std::fs::rename(&parent, root.path().join("original-parent")).unwrap();
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(parent.join("unrelated.txt"), "unrelated").unwrap();

        let errors = journal.roll_back();
        assert!(
            errors.iter().any(|error| error.contains("deleted.txt")),
            "{errors:?}"
        );
        assert!(!target.exists());
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "original");
        assert_eq!(
            std::fs::read_to_string(parent.join("unrelated.txt")).unwrap(),
            "unrelated"
        );
    }

    #[test]
    fn rollback_can_restore_a_parent_removed_by_the_merge() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("nested");
        let target = parent.join("deleted.txt");
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(&target, "original").unwrap();
        let mut journal = Journal::new(root.path());
        journal.take(&target).unwrap();
        journal.record_written(0);
        journal.remember(&parent).unwrap();
        std::fs::remove_dir(&parent).unwrap();
        journal.record_written(1);

        let errors = journal.roll_back();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
    }

    #[test]
    fn rollback_keeps_an_edit_made_after_a_merge_step() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        for name in ["a.txt", "z.txt"] {
            write(b, name, "old\n");
            write(r, name, "old\n");
            write(l, name, "new\n");
        }
        let items = scan(&roots);
        let plan = plan(&items, &roots);
        let calls = std::cell::Cell::new(0);
        let (done, errors) = apply_until(plan, &items, &roots, false, false, &|| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                write(b, "a.txt", "edited after copy\n");
                return true;
            }
            false
        });
        assert_eq!(done, 0);
        assert_eq!(read(b, "a.txt"), "edited after copy\n");
        assert!(errors.iter().any(|e| e.contains("a.txt")), "{errors:?}");
        let undo = std::fs::read_dir(b)
            .unwrap()
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(folder::UNDO_PREFIX)
            })
            .unwrap();
        let copy = std::fs::read_dir(undo.path())
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().ends_with("-a.txt"))
            .unwrap();
        assert_eq!(std::fs::read_to_string(copy.path()).unwrap(), "old\n");
    }

    #[test]
    fn rollback_keeps_a_replacement_file_with_the_same_contents_and_metadata() {
        use crate::core::folder_sync::ObjectId;

        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("merged.txt");
        let other = root.path().join("other.tmp");
        std::fs::write(&target, "original").unwrap();
        let mut journal = Journal::new(root.path());
        journal.remember(&target).unwrap();
        let Before::File { copy, .. } = &journal.entries[0].1 else {
            panic!("missing recovery copy");
        };
        let copy = copy.clone();
        std::fs::write(&target, "merged").unwrap();
        journal.record_written(0);

        let published_id = ObjectId::at(&target).unwrap();
        let modified = std::fs::metadata(&target).unwrap().modified().unwrap();
        std::fs::copy(&target, &other).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&other)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let replacement_id = ObjectId::at(&other).unwrap();
        assert_ne!(published_id, replacement_id);
        std::fs::rename(&other, &target).unwrap();
        assert_eq!(
            std::fs::metadata(&target).unwrap().modified().unwrap(),
            modified
        );

        let errors = journal.roll_back();
        assert!(
            errors.iter().any(|error| error.contains("merged.txt")),
            "{errors:?}"
        );
        assert_eq!(ObjectId::at(&target).unwrap(), replacement_id);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "merged");
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "original");
    }

    #[cfg(unix)]
    #[test]
    fn deleted_files_are_moved_beside_the_merge() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "old\n").unwrap();
        // read-only, as in a Perforce workspace
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
        let inode = std::fs::metadata(&file).unwrap().ino();
        let mut journal = Journal::new(dir.path());
        journal.take(&file).unwrap();
        assert!(!file.exists());
        let Before::File { copy, .. } = &journal.entries[0].1 else {
            panic!("not kept as a file");
        };
        assert!(copy.starts_with(dir.path()));
        assert_eq!(std::fs::metadata(copy).unwrap().ino(), inode);
        assert!(copy
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("-a.txt"));
        let errors = journal.roll_back();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(read(dir.path(), "a.txt"), "old\n");
        assert_eq!(std::fs::metadata(&file).unwrap().ino(), inode, "moved back");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o444);
    }

    #[test]
    fn files_with_the_longest_names_are_deleted_and_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("{}.txt", "é".repeat(125));
        let file = dir.path().join(&name);
        std::fs::write(&file, "old\n").unwrap();
        let mut journal = Journal::new(dir.path());
        journal.take(&file).unwrap();
        assert!(!file.exists());
        let Before::File { copy, .. } = &journal.entries[0].1 else {
            panic!("not kept as a file");
        };
        assert!(copy.file_name().unwrap().len() <= 2 + MAX_COPY_NAME);
        assert!(journal.roll_back().is_empty());
        assert_eq!(read(dir.path(), &name), "old\n");
    }

    #[test]
    fn copies_kept_after_a_failed_undo_are_never_merged_away() {
        let (_dirs, roots) = folders();
        for root in &roots {
            write(root, "a.txt", "same\n");
        }
        let kept = format!("{}abc123", folder::UNDO_PREFIX);
        write(&roots[1], &format!("{kept}/0-a.txt"), "the only copy\n");
        // only a folder at the top is taken for one, not the user's own files
        let own = [
            format!("{}notes.txt", folder::UNDO_PREFIX),
            format!("sub/{kept}/x.txt"),
        ];
        for root in &roots {
            for rel in &own {
                write(root, rel, "mine\n");
            }
        }
        let items = scan(&roots);
        assert!(
            items.iter().all(|it| it.rel_path() != kept),
            "the copies are listed"
        );
        for rel in &own {
            assert!(items.iter().any(|it| &it.rel_path() == rel), "{rel}");
        }
        let (_, errors) = apply_with(plan(&items, &roots), &items, &roots, false, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            read(&roots[1], &format!("{kept}/0-a.txt")),
            "the only copy\n"
        );
    }

    #[test]
    fn a_failed_undo_keeps_the_copies_and_the_backup() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "old\n").unwrap();
        let mut journal = Journal::new(dir.path());
        journal.remember_with_backup(&file, true).unwrap();
        std::fs::rename(&file, fsutil::backup_path(&file)).unwrap();
        // something put a folder where the file was, so it cannot be put back
        std::fs::create_dir(&file).unwrap();
        let errors = journal.roll_back();
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].contains("a.txt"), "{errors:?}");
        assert_eq!(read(dir.path(), "a.txt.bak"), "old\n");
        let kept = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".oxidemerge-undo")
            })
            .expect("copies kept");
        assert!(
            errors[1].contains(&kept.display().to_string()),
            "{errors:?}"
        );
        let index = std::fs::read_to_string(kept.join(COPY_INDEX)).unwrap();
        assert!(
            index.ends_with(&format!("-a.txt\t{}\n", file.display())),
            "{index}"
        );
        let copies: Vec<_> = std::fs::read_dir(&kept)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| !p.ends_with(COPY_INDEX))
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect();
        assert_eq!(copies, ["old\n"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_removed_folder_comes_back_with_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        std::fs::create_dir(&gone).unwrap();
        std::fs::set_permissions(&gone, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut journal = Journal::new(dir.path());
        journal.remember(&gone).unwrap();
        std::fs::remove_dir(&gone).unwrap();
        assert!(journal.roll_back().is_empty());
        let mode = std::fs::metadata(&gone).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    /// A file put back over the one the merge wrote, or where it is gone, has its extended
    /// attributes again, a read-only one too; so does a folder put back.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn what_is_put_back_has_its_extended_attributes_again() {
        use crate::core::fsutil::tests::{get_xattr, set_xattr};
        use std::os::unix::fs::PermissionsExt;
        let name = "user.oxidemerge.test";
        for (mode, merged) in [
            (0o644, true),
            (0o444, true),
            (0o444, false),
            (0o464, true),
            (0o464, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("tagged.txt");
            std::fs::write(&file, "old\n").unwrap();
            if !set_xattr(&file, name, b"kept") {
                eprintln!("skipped: this file system takes no user attributes");
                return;
            }
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            let mut journal = Journal::new(dir.path());
            journal.remember(&file).unwrap();
            std::fs::remove_file(&file).unwrap();
            if merged {
                std::fs::write(&file, "merged\n").unwrap();
            }
            assert!(journal.roll_back().is_empty());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "old\n");
            assert_eq!(
                get_xattr(&file, name).unwrap(),
                b"kept",
                "{mode:o} {merged}"
            );
            let now = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(now & 0o777, mode);
        }

        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        if !set_xattr(&folder, name, b"kept") {
            eprintln!("skipped: this file system takes no user attributes");
            return;
        }
        let mut journal = Journal::new(dir.path());
        journal.remember(&folder).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        assert!(journal.roll_back().is_empty());
        assert_eq!(get_xattr(&folder, name).unwrap(), b"kept");
    }

    /// A file put back over one the merge wrote with an access list has none, as before.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn a_file_put_back_loses_an_access_list_it_did_not_have() {
        use crate::core::fsutil::tests::{acl_for_4242, get_xattr, set_xattr};
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plain.txt");
        std::fs::write(&file, "old\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        let mut journal = Journal::new(dir.path());
        journal.remember(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, "merged\n").unwrap();
        if !set_xattr(&file, "system.posix_acl_access", &acl_for_4242()) {
            eprintln!("skipped: this file system takes no access lists");
            return;
        }
        assert!(journal.roll_back().is_empty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "old\n");
        assert_eq!(get_xattr(&file, "system.posix_acl_access"), None);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
    }

    /// A file put back has its group again, here one of the user's other groups.
    #[cfg(unix)]
    #[test]
    fn a_file_put_back_has_its_group_again() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shared.txt");
        std::fs::write(&file, "old\n").unwrap();
        let mine = std::fs::metadata(&file).unwrap().gid();
        let Some(other) = crate::core::fsutil::tests::other_group(mine) else {
            eprintln!("skipped: this user is in no group but the file's");
            return;
        };
        std::os::unix::fs::chown(&file, None, Some(other)).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o2640)).unwrap();
        let before = std::fs::metadata(&file).unwrap().mode() & 0o7777;
        let mut journal = Journal::new(dir.path());
        journal.remember(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(journal.roll_back().is_empty());
        let md = std::fs::metadata(&file).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "old\n");
        assert_eq!(md.gid(), other);
        assert_eq!(md.permissions().mode() & 0o7777, before);
    }

    #[test]
    fn nothing_is_written_when_an_item_fails_its_checks() {
        let (_dirs, roots) = folders();
        let [l, b, r] = [&roots[0], &roots[1], &roots[2]];
        for root in [b, r] {
            write(root, "a.txt", "old\n");
        }
        write(l, "a.txt", "new\n");
        write(l, "late.txt", "left\n");
        let items = scan(&roots);
        let plan = plan(&items, &roots);
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(b, "late.txt", "edited meanwhile\n");
        let (done, errors) = apply(plan, &items, &roots, false);
        assert_eq!(done, 0);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].starts_with("late.txt"), "{errors:?}");
        assert_eq!(errors[1], tr("msg.folder_merge_not_applied").to_string());
        assert_eq!(read(b, "a.txt"), "old\n");
    }
}
