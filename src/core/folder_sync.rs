//! Folder synchronization by mirroring, updating, or reconciling against a common ancestor.
//! A plan is built from a finished folder compare and
//! does not change once built. It records what each path it touches held, as kind, size,
//! time and SHA-256, and applying it refuses a path changed since, even one edited with its
//! size and time put back. Content decides: a newer time alone never replaces a file.
//!
//! Applying is not atomic across files. Each file is copied to a temporary file beside its
//! destination, checked against the planned fingerprint and then renamed into place, and the
//! file it replaces or deletes is first copied into a recovery journal kept outside both
//! folders. When applying fails or is stopped, what was done is undone in reverse order;
//! when that fails too, or the program ends first, the journal stays and is offered for
//! recovery the next time.
//!
//! A file renamed or moved in the source, whose contents a file the plan deletes still has, is
//! moved in the destination rather than copied again: renamed to a temporary name recorded in
//! the journal first, then to its new name, so a rename is undone even after a crash, and a
//! rename only in case or Unicode form works on file systems that take both for one name.
//!
//! Symbolic links are never followed. They are left alone, unless the plan copies links: then a
//! link is synchronized as the link itself, with the text of its target as its contents, and a
//! link facing a file or folder of the same name is still left alone (Unix only). Other names
//! that may stand for another file on the destination's file system are left alone: those reaching an existing entry
//! under another case or Unicode form, and source names alike but for case or for accents on
//! Latin letters, composed or not.

use super::analysis;
use super::folder::{CmpStatus, DirItem};
use super::folder_merge::escapes;
use super::fsutil;
use super::problem::Problem;
use crate::i18n::{tr, trf};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;

/// The version of the plan file format; newer plans are refused.
pub const PLAN_VERSION: u32 = 1;
/// Version 11 records a creation time and, on Linux, an inode generation with each
/// object, so a reused inode is not taken for the recorded file. An older program
/// refuses a journal of this version. Version 10 records which root a two-way
/// operation changes.
const JOURNAL_VERSION: u32 = 11;
const SINGLE_DESTINATION_JOURNAL_VERSION: u32 = 9;
const JOURNAL_FILE: &str = "journal.jsonl";
const HEADER_FILE: &str = "header.json";
/// Deleting at least this many items asks a second time.
const LARGE_DELETION: usize = 50;
/// For reading that is not to be stopped, as when undoing.
static NEVER: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn index(self) -> usize {
        match self {
            Side::Left => 0,
            Side::Right => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    /// The destination ends up holding what the source holds: files only in the destination
    /// are deleted.
    Mirror,
    /// Files new or changed in the source are copied; nothing is deleted.
    Update,
    /// Reconcile both folders against a separate common ancestor.
    TwoWay,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SyncPolicy {
    pub mode: SyncMode,
    pub source: Side,
}

impl SyncPolicy {
    pub const TWO_WAY: Self = Self {
        mode: SyncMode::TwoWay,
        source: Side::Left,
    };
    pub const ALL: [SyncPolicy; 4] = [
        SyncPolicy {
            mode: SyncMode::Mirror,
            source: Side::Left,
        },
        SyncPolicy {
            mode: SyncMode::Mirror,
            source: Side::Right,
        },
        SyncPolicy {
            mode: SyncMode::Update,
            source: Side::Left,
        },
        SyncPolicy {
            mode: SyncMode::Update,
            source: Side::Right,
        },
    ];

    pub fn source(self) -> usize {
        self.source.index()
    }

    pub fn destination(self) -> usize {
        1 - self.source.index()
    }

    pub fn key(self) -> &'static str {
        match (self.mode, self.source) {
            (SyncMode::Mirror, Side::Left) => "folder_sync.mirror_right",
            (SyncMode::Mirror, Side::Right) => "folder_sync.mirror_left",
            (SyncMode::Update, Side::Left) => "folder_sync.update_right",
            (SyncMode::Update, Side::Right) => "folder_sync.update_left",
            (SyncMode::TwoWay, _) => "folder_sync.two_way",
        }
    }
}

/// What is at a path, without following a symbolic link there.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Missing,
    File,
    Dir,
    Link,
    /// A device, pipe or socket.
    Other,
    /// There, but not to be read now.
    Unreadable,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    CreateDir,
    Copy,
    Replace,
    Delete,
    /// Remove the destination folder once its listed contents are deleted, if it is empty.
    RemoveDir,
    /// Left alone by the policy.
    Skip,
    /// Left alone because it is not safe to decide.
    Conflict,
}

impl Action {
    pub const ALL: [Action; 7] = [
        Action::CreateDir,
        Action::Copy,
        Action::Replace,
        Action::Delete,
        Action::RemoveDir,
        Action::Skip,
        Action::Conflict,
    ];

    pub fn changes(self) -> bool {
        !matches!(self, Action::Skip | Action::Conflict)
    }

    /// Whether it removes or overwrites something in the destination.
    pub fn destructive(self) -> bool {
        matches!(self, Action::Replace | Action::Delete | Action::RemoveDir)
    }

    pub fn key(self) -> &'static str {
        match self {
            Action::CreateDir => "folder_sync.action_create_dir",
            Action::Copy => "folder_sync.action_copy",
            Action::Replace => "folder_sync.action_replace",
            Action::Delete => "folder_sync.action_delete",
            Action::RemoveDir => "folder_sync.action_remove_dir",
            Action::Skip => "folder_sync.action_skip",
            Action::Conflict => "folder_sync.action_conflict",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    OnlyInSource,
    /// The contents differ.
    Changed,
    OnlyInDestination,
    Unreadable,
    Link,
    Special,
    /// A file on one side and a folder on the other.
    TypeDiffers,
    /// The name differs only in case or Unicode form from another, which a file system may
    /// take for the same name.
    NameClash,
    /// Not on disk as the folder compare found it.
    ChangedSinceCompare,
    BothChanged,
}

impl Reason {
    pub fn key(self) -> &'static str {
        match self {
            Reason::OnlyInSource => "folder_sync.reason_only_in_source",
            Reason::Changed => "folder_sync.reason_changed",
            Reason::OnlyInDestination => "folder_sync.reason_only_in_destination",
            Reason::Unreadable => "folder_sync.reason_unreadable",
            Reason::Link => "folder_sync.reason_link",
            Reason::Special => "folder_sync.reason_special",
            Reason::TypeDiffers => "folder_sync.reason_type_differs",
            Reason::NameClash => "folder_sync.reason_name_clash",
            Reason::ChangedSinceCompare => "folder_sync.reason_changed_since_compare",
            Reason::BothChanged => "folder_sync.reason_both_changed",
        }
    }
}

/// What a path held when the plan was made.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Precondition {
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Nanoseconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Volume of the path when read (planning only; not stored in plans).
    #[serde(skip)]
    device: Option<u64>,
    /// Change time, nanoseconds since 1970. Planning only. A rewrite that puts the
    /// modification time back still moves this on Unix. Absent where the listing has none.
    #[serde(skip)]
    changed: Option<u64>,
}

impl PartialEq for Precondition {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.size == other.size
            && self.modified == other.modified
            && self.sha256 == other.sha256
    }
}

impl Eq for Precondition {}

impl Precondition {
    fn of(kind: Kind) -> Precondition {
        Precondition {
            kind,
            size: None,
            modified: None,
            sha256: None,
            device: None,
            changed: None,
        }
    }

    /// What is at `path` now; with `hash`, a regular file is fingerprinted too.
    fn read(path: &Path, hash: bool) -> Precondition {
        Precondition::read_until(path, hash, &NEVER)
    }

    /// As [`Precondition::read`]; a fingerprint cut short by `stop` makes it unreadable.
    fn read_until(path: &Path, hash: bool, stop: &AtomicBool) -> Precondition {
        let md = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Precondition::of(Kind::Missing)
            }
            Err(_) => return Precondition::of(Kind::Unreadable),
        };
        let kind = if md.file_type().is_symlink() {
            Kind::Link
        } else if md.is_dir() {
            Kind::Dir
        } else if md.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        if kind == Kind::Link {
            // The target is the link's contents; nothing is read through it.
            let Ok(target) = std::fs::read_link(path) else {
                return Precondition::of(Kind::Unreadable);
            };
            let sha256 = if hash {
                match link_hash(&target) {
                    Some(h) => Some(h),
                    None => return Precondition::of(Kind::Unreadable),
                }
            } else {
                None
            };
            return Precondition {
                kind,
                size: Some(target.as_os_str().len() as u64),
                modified: None,
                sha256,
                device: None,
                changed: None,
            };
        }
        if kind != Kind::File {
            return Precondition::of(kind);
        }
        let mut p = Precondition {
            kind,
            size: Some(md.len()),
            modified: nanos(md.modified().ok()),
            sha256: None,
            device: volume_of(&md, path),
            changed: nanos(super::folder::change_time(&md)),
        };
        if hash {
            match hash_file(path, &md, stop) {
                Some(h) => p.sha256 = Some(h),
                None => return Precondition::of(Kind::Unreadable),
            }
        }
        p
    }

    /// Whether `now` holds what this did. Times are not compared: a file touched but not
    /// changed is still the planned one, and one edited with its time put back is not.
    fn matches(&self, now: &Precondition) -> bool {
        self.kind == now.kind
            && self.size == now.size
            && (self.sha256.is_none() || self.sha256 == now.sha256)
    }
}

/// The fingerprint of a symbolic link's target text, which no file's contents share. Only a
/// target written as UTF-8 is taken, so the journal can record it as it is.
fn link_hash(target: &Path) -> Option<String> {
    let text = target.to_str()?;
    let mut h = Sha256::new();
    h.update(b"symlink\0");
    h.update(text.as_bytes());
    Some(super::fsutil::hex(&h.finalize()))
}

/// The target of the link `path`, refused unless it is still the planned `expected` one.
fn planned_link(path: &Path, expected: &str) -> std::io::Result<PathBuf> {
    let target = std::fs::read_link(path).map_err(|_| changed_since_preview())?;
    if link_hash(&target).as_deref() != Some(expected) {
        return Err(changed_since_preview());
    }
    Ok(target)
}

/// Makes a symbolic link to `target` at `at`, where nothing may be.
fn make_link(target: &Path, at: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, at).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                changed_since_preview()
            } else {
                e
            }
        })?;
        if let Some(dir) = at.parent() {
            let _ = sync_dir(dir);
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (target, at);
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// Puts a link to `target` in place of the link `at`, while that still has the fingerprint
/// `expected`: made beside it under a temporary name starting with `prefix`, then renamed over.
fn replace_link(
    target: &Path,
    at: &Path,
    expected: &str,
    original: ObjectId,
    prefix: &str,
    prepare: impl FnOnce(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let dir = at
        .parent()
        .ok_or_else(|| std::io::Error::other(tr("folder_sync.err_not_file")))?;
    let tmp = (0..)
        .map(|k| dir.join(format!("{prefix}link-{k}")))
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .expect("a free name");
    make_link(target, &tmp)?;
    if let Err(e) = prepare(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let still = std::fs::read_link(at)
        .ok()
        .and_then(|t| link_hash(&t))
        .is_some_and(|h| h == expected);
    if !still
        || !ObjectId::at(at)
            .ok()
            .is_some_and(|current| original.identifies(&current))
    {
        let _ = std::fs::remove_file(&tmp);
        return Err(changed_since_preview());
    }
    if let Err(e) = std::fs::rename(&tmp, at) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let _ = sync_dir(dir);
    Ok(())
}

fn nanos(t: Option<SystemTime>) -> Option<u64> {
    let d = t?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    u64::try_from(d.as_nanos()).ok()
}

/// Gives the folder `path` the time `modified`, in nanoseconds since 1970.
fn set_dir_time(path: &Path, modified: u64) -> std::io::Result<()> {
    #[cfg(not(windows))]
    let folder = std::fs::File::open(path)?;
    // Windows opens a folder only with FILE_FLAG_BACKUP_SEMANTICS, and its times only for
    // writing.
    #[cfg(windows)]
    let folder = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(0x0200_0000)
            .open(path)?
    };
    folder.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(modified))
}

/// Opens a file for reading without following a symbolic link at its name.
fn open_nofollow(path: &Path) -> std::io::Result<std::fs::File> {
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
        // FILE_FLAG_OPEN_REPARSE_POINT
        options.custom_flags(0x00200000);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other(tr("folder_sync.err_not_file")));
    }
    Ok(file)
}

/// Copies `from` into `to`, returning the SHA-256 of what was copied.
fn copy_hashing(
    from: &mut impl Read,
    to: &mut impl Write,
    stop: &AtomicBool,
) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                tr("folder_sync.err_stopped"),
            ));
        }
        let count = from.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        to.write_all(&buffer[..count])?;
    }
    Ok(super::fsutil::hex(&hash.finalize()))
}

/// A file's identity, size, and time must still match just before it is overwritten.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp(u64, Option<SystemTime>, ObjectId);

impl Stamp {
    fn of(md: &std::fs::Metadata, id: ObjectId) -> Self {
        Self(md.len(), md.modified().ok(), id)
    }

    fn at(path: &Path) -> Option<Self> {
        let md = std::fs::symlink_metadata(path)
            .ok()
            .filter(std::fs::Metadata::is_file)?;
        Some(Self::of(&md, ObjectId::at(path).ok()?))
    }
}

/// Identity of a staged file, directory or link, which survives a same-volume rename.
///
/// The device and inode are not enough. A file system may give a new directory the inode of
/// one just removed, and recovery would then put the old children into it. The creation time,
/// and on Linux the inode generation, tell those apart. Equality compares every field.
/// [`ObjectId::identifies`] is what a recorded id uses against a live one, and a journal
/// written before either extra field was stored can only check the device and inode.
#[derive(Clone, Copy, Debug)]
pub(super) struct ObjectId {
    device: u64,
    inode: u64,
    created: Option<u64>,
    generation: Option<u64>,
}

impl PartialEq for ObjectId {
    fn eq(&self, other: &Self) -> bool {
        self.device == other.device
            && self.inode == other.inode
            && self.created == other.created
            && self.generation == other.generation
    }
}

impl Eq for ObjectId {}

impl ObjectId {
    /// Whether `current` is the object this id recorded.
    ///
    /// The device and inode must match. A creation time or generation stored here must
    /// match too, so an inode number handed out again does not. A journal written before
    /// those were stored has neither, and can only check the device and inode.
    pub(super) fn identifies(&self, current: &Self) -> bool {
        if self.device != current.device || self.inode != current.inode {
            return false;
        }
        if let Some(generation) = self.generation {
            if current.generation != Some(generation) {
                return false;
            }
        }
        if let Some(created) = self.created {
            if current.created != Some(created) {
                return false;
            }
        }
        true
    }
}

impl Serialize for ObjectId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        // Older journals are two numbers. The extra two are written only when one is known,
        // so a journal that never saw them stays readable by the same shape.
        let extra = self.created.is_some() || self.generation.is_some();
        let mut seq = serializer.serialize_seq(Some(if extra { 4 } else { 2 }))?;
        seq.serialize_element(&self.device)?;
        seq.serialize_element(&self.inode)?;
        if extra {
            seq.serialize_element(&self.created)?;
            seq.serialize_element(&self.generation)?;
        }
        seq.end()
    }
}

impl<'de> Deserialize<'de> for ObjectId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = ObjectId;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter
                    .write_str("a device and inode, optionally with a creation time and generation")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let device = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::invalid_length(0, &self))?;
                let inode = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::invalid_length(1, &self))?;
                let created = seq.next_element::<Option<u64>>()?.flatten();
                let generation = seq.next_element::<Option<u64>>()?.flatten();
                Ok(ObjectId {
                    device,
                    inode,
                    created,
                    generation,
                })
            }
        }
        deserializer.deserialize_seq(Visit)
    }
}

impl ObjectId {
    fn birth(md: &std::fs::Metadata) -> Option<u64> {
        // A zero birth time is the file system saying it has none.
        let n = nanos(md.created().ok())?;
        (n != 0).then_some(n)
    }

    /// The inode generation on Linux. It increases when the inode number is handed out again.
    #[cfg(target_os = "linux")]
    fn generation(file: &std::fs::File) -> Option<u64> {
        use std::os::unix::io::AsRawFd;
        let mut version: libc::c_long = 0;
        // SAFETY: `version` is a live `c_long` and FS_IOC_GETVERSION only writes that word.
        // The libc constant uses the ioctl layout of this architecture.
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), libc::FS_IOC_GETVERSION, &mut version) };
        if rc != 0 {
            return None;
        }
        // The kernel stores an unsigned generation in that word. On 64-bit this keeps the bits.
        #[allow(clippy::cast_sign_loss)]
        Some(version as u64)
    }

    #[cfg(unix)]
    pub(super) fn at(path: &Path) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        // Linux needs an open file for the inode generation. Other Unix systems take the
        // identity from `lstat`, and a symbolic link is never followed: its identity is itself.
        #[cfg(target_os = "linux")]
        if let Some(id) = Self::from_opened(path) {
            return Ok(id);
        }
        let md = std::fs::symlink_metadata(path)?;
        Ok(Self {
            device: md.dev(),
            inode: md.ino(),
            created: Self::birth(&md),
            generation: None,
        })
    }

    /// Opens `path` without following a symbolic link and reads its identity, generation included.
    #[cfg(target_os = "linux")]
    fn from_opened(path: &Path) -> Option<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let file = options.open(path).ok()?;
        Self::from_file(&file).ok()
    }

    #[cfg(windows)]
    pub(super) fn at(path: &Path) -> std::io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        // A scanner or indexer can briefly lock a file just written. Sharing (32) and lock
        // (33) violations clear in a few milliseconds.
        let mut last = None;
        for _ in 0..20 {
            match std::fs::OpenOptions::new()
                .access_mode(0)
                .share_mode(0x7) // FILE_SHARE_READ | WRITE | DELETE
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
            {
                Ok(file) => return Self::from_file(&file),
                Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) => {
                    last = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(e) => return Err(e),
            }
        }
        Err(last.expect("retry left an error"))
    }

    #[cfg(unix)]
    pub(super) fn from_file(file: &std::fs::File) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let md = file.metadata()?;
        #[cfg(target_os = "linux")]
        let generation = Self::generation(file);
        #[cfg(not(target_os = "linux"))]
        let generation = None;
        Ok(Self {
            device: md.dev(),
            inode: md.ino(),
            created: Self::birth(&md),
            generation,
        })
    }

    #[cfg(windows)]
    pub(super) fn from_file(file: &std::fs::File) -> std::io::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle;
        let mut info = std::mem::MaybeUninit::uninit();
        // SAFETY: the handle is open and the system fills the output on success.
        let info = unsafe {
            if GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            info.assume_init()
        };
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        if index == 0 {
            return Err(std::io::ErrorKind::Unsupported.into());
        }
        Ok(Self {
            device: u64::from(info.dwVolumeSerialNumber),
            inode: index,
            created: Self::birth(&file.metadata()?),
            generation: None,
        })
    }
}

#[derive(PartialEq, Eq)]
struct RootId {
    object: ObjectId,
    created: Option<u64>,
    #[cfg(unix)]
    filesystem: [u8; 8],
}

/// The header form an older program can still read: `object` stays two numbers, and the
/// creation time and generation are fields that program ignores. It then sees a newer
/// `version` and refuses the journal instead of failing to parse it.
#[derive(Serialize, Deserialize)]
struct RootIdWire {
    object: [u64; 2],
    created: Option<u64>,
    #[cfg(unix)]
    filesystem: [u8; 8],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    object_created: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generation: Option<u64>,
}

impl Serialize for RootId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        RootIdWire {
            object: [self.object.device, self.object.inode],
            created: self.created,
            #[cfg(unix)]
            filesystem: self.filesystem,
            object_created: self.object.created,
            generation: self.object.generation,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RootId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = RootIdWire::deserialize(deserializer)?;
        Ok(Self {
            object: ObjectId {
                device: wire.object[0],
                inode: wire.object[1],
                created: wire.object_created,
                generation: wire.generation,
            },
            created: wire.created,
            #[cfg(unix)]
            filesystem: wire.filesystem,
        })
    }
}

impl RootId {
    fn at(path: &Path) -> std::io::Result<Self> {
        let path = std::fs::canonicalize(path)?;
        let md = std::fs::metadata(&path)?;
        if !md.is_dir() {
            return Err(std::io::ErrorKind::NotADirectory.into());
        }
        #[cfg(unix)]
        let filesystem = {
            use std::os::unix::ffi::OsStrExt;
            let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
            let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
            // RootId stores eight bytes; fail the build if a target's fsid_t is not that size.
            const _: () = assert!(std::mem::size_of::<libc::fsid_t>() == 8);
            // SAFETY: the name is nul terminated, and statfs initializes its output
            // on success. fsid_t is eight bytes of plain integers on the supported targets.
            unsafe {
                if libc::statfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let fsid = stat.assume_init().f_fsid;
                let mut bytes = [0u8; 8];
                std::ptr::copy_nonoverlapping(
                    (&fsid as *const libc::fsid_t).cast::<u8>(),
                    bytes.as_mut_ptr(),
                    8,
                );
                bytes
            }
        };
        Ok(Self {
            object: ObjectId::at(&path)?,
            created: nanos(md.created().ok()),
            #[cfg(unix)]
            filesystem,
        })
    }
}

/// Makes the names just created in `dir` last through a power failure.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Deletes the file `path`; on Windows also a read-only one.
fn remove_file(path: &Path) -> std::io::Result<()> {
    let original = std::fs::symlink_metadata(path).map(|md| md.permissions());
    let unlocked = cfg!(windows) && fsutil::make_writable(path);
    let removed = std::fs::remove_file(path);
    if let (true, Err(_), Ok(p)) = (unlocked, &removed, original) {
        let _ = std::fs::set_permissions(path, p);
    }
    removed
}

/// Version 6 and earlier named temporary files from the plan id, which every run of one plan shares.
fn plan_temp_prefix(plan_id: &str) -> String {
    format!(".oxidemerge-sync-{}-", plan_id.get(..12).unwrap_or(plan_id))
}

/// The SHA-256 of the regular file `path` that `md` describes, unless it changes meanwhile.
fn hash_file(path: &Path, md: &std::fs::Metadata, stop: &AtomicBool) -> Option<String> {
    let mut file = open_nofollow(path).ok()?;
    let digest = copy_hashing(&mut file, &mut std::io::sink(), stop).ok()?;
    let after = std::fs::symlink_metadata(path).ok()?;
    (after.is_file() && after.len() == md.len() && after.modified().ok() == md.modified().ok())
        .then_some(digest)
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SyncOperation {
    /// Relative to the compared folders, with `/` between names.
    pub path: String,
    pub action: Action,
    pub reason: Reason,
    /// The bytes copied, replaced or deleted.
    pub bytes: u64,
    pub source: Precondition,
    pub destination: Precondition,
    /// For a copy, the path of a deleted destination file with the same contents; for that
    /// deletion, the path of the copy. Together they are a file renamed or moved in the
    /// source, applied by moving the destination file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Side>,
}

impl SyncOperation {
    pub fn direction(&self, policy: SyncPolicy) -> (usize, usize) {
        let source = self.from.unwrap_or(policy.source).index();
        (source, 1 - source)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanWarning {
    /// The filter or hidden-file option left items out, so a mirror does not delete them
    /// and the destination may keep files the source does not have.
    Excluded,
    Conflicts {
        count: usize,
    },
    LargeDeletion {
        count: usize,
    },
}

impl PlanWarning {
    pub fn text(&self) -> String {
        match self {
            PlanWarning::Excluded => tr("folder_sync.warn_excluded").to_string(),
            PlanWarning::Conflicts { count } => {
                trf("folder_sync.warn_conflicts", &[("n", count.to_string())])
            }
            PlanWarning::LargeDeletion { count } => trf(
                "folder_sync.warn_large_deletion",
                &[("n", count.to_string())],
            ),
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Estimate {
    pub create_dirs: usize,
    pub copies: usize,
    pub replaces: usize,
    pub deletes: usize,
    pub skips: usize,
    pub conflicts: usize,
    /// Copies paired with a deletion of the same contents, counted in both as well.
    #[serde(default)]
    pub renames: usize,
    /// Bytes to copy, new files and replacements together.
    pub bytes: u64,
    pub deleted_bytes: u64,
    /// Files and folders in the destination when planned.
    pub destination_entries: usize,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SyncPlan {
    pub version: u32,
    /// A SHA-256 over the policy, the operations, the filter and the folders, so a plan file
    /// that was altered, or one made for folders that have changed since, is refused.
    pub id: String,
    pub policy: SyncPolicy,
    /// The filter of the compare, which decides what a mirror leaves alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub filter: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_hidden: bool,
    /// A SHA-256 over the full paths of the two folders, so the plan is applied only to the
    /// folders it was made for without naming them.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folders: String,
    /// Symbolic links are synchronized as links, never followed. Plans without it leave links
    /// alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub copy_links: bool,
    pub operations: Vec<SyncOperation>,
    pub warnings: Vec<PlanWarning>,
    pub estimate: Estimate,
}

impl SyncPlan {
    fn identity(&self) -> String {
        let base = (self.version, &self.policy, &self.operations, &self.warnings);
        let all = (base, &self.filter, self.skip_hidden, &self.folders);
        // Left out while off, so plans made before it keep their identity.
        if self.copy_links {
            analysis::identity(&(all, "copy_links"))
        } else {
            analysis::identity(&all)
        }
    }

    pub fn changes(&self) -> usize {
        self.operations
            .iter()
            .filter(|o| o.action.changes())
            .count()
    }

    pub fn deletions(&self) -> usize {
        self.estimate.deletes
    }

    pub fn count(&self, action: Action) -> usize {
        self.operations
            .iter()
            .filter(|o| o.action == action)
            .count()
    }

    /// Whether `fresh`, planned again, makes the same changes to files with the same
    /// contents. Times are left out, as applying leaves them out.
    pub fn agrees_with(&self, fresh: &SyncPlan) -> bool {
        let timeless = |p: &SyncPlan| {
            let mut ops = p.operations.clone();
            for o in &mut ops {
                (o.source.modified, o.destination.modified) = (None, None);
            }
            (
                p.policy,
                ops,
                p.warnings.clone(),
                (p.filter.clone(), p.skip_hidden),
            )
        };
        timeless(self) == timeless(fresh)
    }

    /// Whether the deletions are many enough to confirm a second time.
    pub fn large_deletion(&self) -> bool {
        let d = self.deletions();
        d >= LARGE_DELETION || (d >= 10 && d * 4 >= self.estimate.destination_entries)
    }

    /// The plan as JSON: paths relative to the folders, which are not named.
    pub fn to_json(&self) -> anyhow::Result<String> {
        analysis::json(self)
    }

    /// Reads a plan file, refusing a newer format or one whose id does not match it.
    pub fn from_json(text: &str) -> Result<SyncPlan, String> {
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| format!("{}: {e}", tr("folder_sync.err_plan_file")))?;
        let version = value.get("version").and_then(serde_json::Value::as_u64);
        match version {
            Some(v) if v > u64::from(PLAN_VERSION) => {
                return Err(trf(
                    "folder_sync.err_future_version",
                    &[("n", v.to_string())],
                ))
            }
            Some(_) => {}
            None => return Err(tr("folder_sync.err_plan_file").to_string()),
        }
        let plan: SyncPlan = serde_json::from_value(value)
            .map_err(|e| format!("{}: {e}", tr("folder_sync.err_plan_file")))?;
        if plan.id != plan.identity() {
            return Err(tr("folder_sync.err_plan_altered").to_string());
        }
        Ok(plan)
    }
}

/// What the folder compare the plan starts from covered.
#[derive(Clone, Default)]
pub struct Scope {
    /// The compare finished and listed every folder.
    pub complete: bool,
    /// The filter or hidden-file option may have left items out.
    pub excluded: bool,
    /// The filter as written, recorded in the plan.
    pub filter: String,
    pub skip_hidden: bool,
    /// Synchronize symbolic links as links rather than leave them alone.
    pub copy_links: bool,
    /// The compare established matching bytes (quick or binary). A date, size, or full compare
    /// did not, so the plan hashes every pair.
    pub content_checked: bool,
    /// When the compare started. Used so a same-size rewrite after a file was read, still
    /// within the file system's time resolution, is hashed rather than trusted. Missing means
    /// hash.
    pub compared_at: Option<SystemTime>,
    /// Each root's filesystem clock as of [`Self::compared_at`] (temp-file probe, skewed back
    /// from sync/plan time). Indexed left then right. Missing means that side is hashed.
    pub root_clocks: [Option<SystemTime>; 2],
    /// Device id of each root when probed. Pairs on another volume under the root are hashed
    /// (a nested mount can have a different clock).
    pub root_devs: [Option<u64>; 2],
}

/// Probes each root for its filesystem clock and device id, projecting the clock back to
/// `at` (compare start) via local-clock skew. Call when a sync is about to be planned—not on
/// every compare—so ordinary compares stay read-only. `sides[i]` false skips that root
/// (e.g. marked read-only), leaving `None` so pairs there are hashed.
pub fn probe_compare_roots(
    roots: &[PathBuf],
    sides: [bool; 2],
    at: SystemTime,
) -> ([Option<SystemTime>; 2], [Option<u64>; 2]) {
    let mut clocks = [None, None];
    let mut devs = [None, None];
    for (i, root) in roots.iter().take(2).enumerate() {
        if !sides[i] {
            continue;
        }
        let local_now = SystemTime::now();
        clocks[i] = share_clock(root).and_then(|probe| match probe.duration_since(local_now) {
            Ok(ahead) => at.checked_add(ahead),
            Err(e) => at.checked_sub(e.duration()),
        });
        devs[i] = volume_id(root);
    }
    (clocks, devs)
}

/// Folders known in plans by a name rather than by where they are: copies of folders on a
/// server, fetched afresh to a new place each time, by their address there.
static FOLDER_NAMES: std::sync::Mutex<Vec<(PathBuf, String)>> = std::sync::Mutex::new(Vec::new());

/// Has plans know the folder at `local` as `name`, so one made against a copy of a folder on a
/// server applies to the next copy of it.
pub fn name_folder(local: &Path, name: &str) {
    let real = std::fs::canonicalize(local).unwrap_or_else(|_| local.to_path_buf());
    if let Ok(mut names) = FOLDER_NAMES.lock() {
        names.retain(|(p, _)| *p != real);
        names.push((real, name.to_string()));
    }
}

/// The SHA-256 of the two folders' full paths (or names, see [`name_folder`]), as recorded in
/// a plan.
fn folders_digest(roots: &[PathBuf]) -> String {
    let names = FOLDER_NAMES.lock().map(|n| n.clone()).unwrap_or_default();
    let real: Vec<String> = roots
        .iter()
        .map(|r| {
            let real = std::fs::canonicalize(r).unwrap_or_else(|_| r.clone());
            match names.iter().find(|(p, _)| *p == real) {
                Some((_, name)) => name.clone(),
                None => real.to_string_lossy().into_owned(),
            }
        })
        .collect();
    analysis::identity(&real)
}

/// Links each copy to the deletion of the same contents when no other copy or deletion has
/// them. Empty files are left alone, as their contents say nothing.
fn pair_renames(operations: &mut [SyncOperation]) {
    let mut by_hash: HashMap<&str, (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, o) in operations
        .iter()
        .enumerate()
        .filter(|(_, o)| o.renamed.is_none())
    {
        let (side, copy) = match o.action {
            Action::Copy => (&o.source, true),
            Action::Delete => (&o.destination, false),
            _ => continue,
        };
        if side.kind != Kind::File {
            continue;
        }
        if let (Some(h), Some(1..)) = (&side.sha256, side.size) {
            let (copies, deletes) = by_hash.entry(h.as_str()).or_default();
            let list = if copy { copies } else { deletes };
            list.push(i);
        }
    }
    let pairs: Vec<(usize, usize)> = by_hash
        .into_values()
        .filter_map(|(c, d)| (c.len() == 1 && d.len() == 1).then(|| (c[0], d[0])))
        .collect();
    for (c, d) in pairs {
        operations[c].renamed = Some(operations[d].path.clone());
        operations[d].renamed = Some(operations[c].path.clone());
    }
}

/// Refuses folders that are the same, one inside the other, or one reached through another
/// name, so a synchronization never copies a folder into itself.
pub fn check_roots(roots: &[PathBuf]) -> Result<(), String> {
    if roots.len() != 2 {
        return Err(tr("folder_sync.err_two_folders").to_string());
    }
    let mut real = Vec::new();
    for r in roots {
        let md = std::fs::symlink_metadata(r);
        let c = std::fs::canonicalize(r);
        match (md, c) {
            (Ok(_), Ok(c)) if c.is_dir() => real.push(c),
            _ => {
                return Err(trf(
                    "folder_sync.err_root_unreadable",
                    &[("path", r.display().to_string())],
                ))
            }
        }
    }
    if real[0] == real[1] {
        return Err(tr("folder_sync.err_same_folder").to_string());
    }
    if real[0].starts_with(&real[1]) || real[1].starts_with(&real[0]) {
        return Err(tr("folder_sync.err_nested").to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (std::fs::metadata(&real[0]), std::fs::metadata(&real[1])) {
            if a.dev() == b.dev() && a.ino() == b.ino() {
                return Err(tr("folder_sync.err_same_folder").to_string());
            }
        }
    }
    Ok(())
}

/// A map by path that hashes and compares the path's bytes. `Path` hashes and compares one
/// component at a time, which was nearly half of a plan's own time over a tree of small files.
/// A plan looks up only paths built as its keys were, a root joined with a relative path from
/// the compare or the parent of one, so the bytes match wherever the paths do.
struct ByPath<T>(HashMap<OsString, T>);

impl<T> Default for ByPath<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T> ByPath<T> {
    fn with_capacity(capacity: usize) -> Self {
        Self(HashMap::with_capacity(capacity))
    }

    fn get(&self, path: &Path) -> Option<&T> {
        self.0.get(path.as_os_str())
    }

    fn contains_key(&self, path: &Path) -> bool {
        self.0.contains_key(path.as_os_str())
    }

    fn insert(&mut self, path: PathBuf, value: T) {
        self.0.insert(path.into_os_string(), value);
    }

    fn remove(&mut self, path: &Path) -> Option<T> {
        self.0.remove(path.as_os_str())
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.0.len()
    }

    #[cfg(test)]
    fn iter(&self) -> impl Iterator<Item = (&Path, &T)> {
        self.0.iter().map(|(path, value)| (Path::new(path), value))
    }
}

impl<T> FromIterator<(PathBuf, T)> for ByPath<T> {
    fn from_iter<I: IntoIterator<Item = (PathBuf, T)>>(entries: I) -> Self {
        Self(
            entries
                .into_iter()
                .map(|(path, value)| (path.into_os_string(), value))
                .collect(),
        )
    }
}

/// The names in each folder, to tell whether a path names its entry exactly or only reaches
/// it through a file system that ignores case or Unicode form.
#[derive(Default)]
struct Names {
    listed: ByPath<Option<HashSet<OsString>>>,
    /// Folded name to the one spelling that folds to it, or `None` when several do.
    /// Built once per folder: a mirror asks this for every file, and folding every sibling
    /// each time is most of the cost on a wide directory.
    folded: ByPath<HashMap<String, Option<String>>>,
}

impl Names {
    /// Names and folded spellings already taken from a directory listing, so the plan does not
    /// list those folders again.
    #[cfg(any(windows, target_os = "macos"))]
    fn with_cache(
        listed: HashMap<PathBuf, HashSet<OsString>>,
        folded: ByPath<HashMap<String, Option<String>>>,
    ) -> Self {
        Self {
            listed: listed
                .into_iter()
                .map(|(dir, names)| (dir, Some(names)))
                .collect(),
            folded,
        }
    }

    /// The names in the folders `paths` are in, each folder listed and folded once, the
    /// folders in parallel. A mirror asks for every folder, and listing them one at a time in
    /// the plan's loop was a fifth of a plan's time on Linux.
    fn of_parents(paths: &[PathBuf]) -> Self {
        let mut seen = HashSet::new();
        let parents: Vec<&Path> = paths
            .iter()
            .filter_map(|p| p.parent())
            .filter(|dir| seen.insert(dir.as_os_str()))
            .collect();
        let listed = par_map(&parents, &|dir| {
            let names = list_names(dir);
            let folded = fold_spellings(names.as_ref());
            (names, folded)
        });
        let mut all = Self {
            listed: ByPath::with_capacity(parents.len()),
            folded: ByPath::with_capacity(parents.len()),
        };
        for (dir, (names, folded)) in parents.into_iter().zip(listed) {
            all.listed.insert(dir.to_path_buf(), names);
            all.folded.insert(dir.to_path_buf(), folded);
        }
        all
    }

    fn of(&mut self, dir: &Path) -> Option<&HashSet<OsString>> {
        if !self.listed.contains_key(dir) {
            self.listed.insert(dir.to_path_buf(), list_names(dir));
        }
        self.listed.get(dir).and_then(Option::as_ref)
    }

    fn exact(&mut self, path: &Path) -> bool {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return true;
        };
        self.of(dir).is_none_or(|names| names.contains(name))
    }

    /// How the one entry in `path`'s folder whose name folds as `path`'s does is spelled, if
    /// exactly one does.
    fn spelling(&mut self, path: &Path) -> Option<String> {
        let dir = path.parent()?;
        let name = path.file_name()?.to_str()?;
        if !self.folded.contains_key(dir) {
            let map = fold_spellings(self.of(dir));
            self.folded.insert(dir.to_path_buf(), map);
        }
        let key = fold(name);
        self.folded.get(dir)?.get(&key)?.clone()
    }
}

/// The names in `dir`; `None` when it cannot be listed.
fn list_names(dir: &Path) -> Option<HashSet<OsString>> {
    std::fs::read_dir(dir)
        .ok()
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.file_name())).collect())
}

/// Folded name to the one spelling that folds to it, or `None` when several do.
fn fold_spellings(names: Option<&HashSet<OsString>>) -> HashMap<String, Option<String>> {
    let Some(names) = names else {
        return HashMap::new();
    };
    let mut map = HashMap::with_capacity(names.len());
    for text in names.iter().filter_map(|n| n.to_str()) {
        match map.entry(fold(text)) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(Some(text.to_string()));
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                *slot.get_mut() = None;
            }
        }
    }
    map
}

/// Whether the entry `path` names is in its folder under exactly that name, not only reached
/// through a file system that ignores case or Unicode form. A folder that cannot be listed
/// does not say otherwise.
fn named_exactly(path: &Path) -> bool {
    Names::default().exact(path)
}

/// As [`Precondition::read_until`], but a name reaching an entry only under another case or
/// Unicode form is missing.
fn read_exact(path: &Path, hash: bool, stop: &AtomicBool) -> Precondition {
    if named_exactly(path) {
        Precondition::read_until(path, hash, stop)
    } else {
        Precondition::of(Kind::Missing)
    }
}

/// Whether `o` is half of a rename only in case or Unicode form, whose two names a file
/// system may take for one: its paths are then read only as spelled.
fn respelled(o: &SyncOperation) -> bool {
    o.renamed
        .as_deref()
        .is_some_and(|r| r != o.path && fold(r) == fold(&o.path))
}

/// `path` with its nearest existing folder resolved, as it will be once the rest is created.
fn real_path(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            return rest.iter().rev().fold(real, |p, part| p.join(part));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                at = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// `name` without case or accents on Latin letters, composed or not: two names alike here
/// may be one name to a file system that ignores case or Unicode form. Some different names
/// fold alike too, which only leaves them alone.
fn fold(name: &str) -> String {
    // ASCII has no accents and its case fold is the lowercase byte. A folder plan folds every
    // name, and almost all of them are ASCII.
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    name.to_lowercase()
        .chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'ď' => 'd',
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'ĥ' => 'h',
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => 'i',
            'ĵ' => 'j',
            'ķ' => 'k',
            'ĺ' | 'ļ' | 'ľ' => 'l',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ò'..='ö' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'ś' | 'ŝ' | 'ş' | 'š' => 's',
            'ţ' | 'ť' => 't',
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ŵ' => 'w',
            'ý' | 'ÿ' | 'ŷ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c => c,
        })
        .collect()
}

fn under(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in rel.split('/') {
        p.push(part);
    }
    p
}

/// How many threads read metadata and fingerprints while a plan is built. The same cap as a
/// folder compare: past eight, more threads add little and cost more.
fn io_workers() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8)
}

fn par_map<T, R>(items: &[T], f: &(impl Fn(&T) -> R + Sync)) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    let workers = io_workers().min(n);
    let chunk = n.div_ceil(workers);
    std::thread::scope(|scope| {
        let mut joins = Vec::with_capacity(workers);
        for (w, part) in items.chunks(chunk).enumerate() {
            let start = w * chunk;
            joins.push(scope.spawn(move || {
                part.iter()
                    .enumerate()
                    .map(|(i, item)| (start + i, f(item)))
                    .collect::<Vec<_>>()
            }));
        }
        let mut slots: Vec<Option<R>> = Vec::with_capacity(n);
        slots.resize_with(n, || None);
        for join in joins {
            for (i, value) in join.join().unwrap() {
                slots[i] = Some(value);
            }
        }
        slots.into_iter().map(|v| v.unwrap()).collect()
    })
}

fn kind_at(meta: &ByPath<Precondition>, path: &Path) -> Kind {
    meta.get(path)
        .map(|found| found.kind)
        .unwrap_or_else(|| Precondition::read(path, false).kind)
}

/// Metadata of both sides, read together. The plan used to stat each file as it reached it.
fn prefetch_meta(
    items: &[DirItem],
    roots: &[PathBuf],
    source: usize,
    dest: usize,
) -> (ByPath<Precondition>, Names) {
    let paths: Vec<PathBuf> = items
        .iter()
        .flat_map(|it| {
            let rel = it.rel_path();
            [under(&roots[source], &rel), under(&roots[dest], &rel)]
        })
        .collect();
    // A stat per file, and on Windows an open per file to read its volume, dominates a plan of
    // many small files. One listing of each directory carries the size, time, device and names
    // the plan would otherwise ask for one by one, and again while it checks spellings.
    #[cfg(any(windows, target_os = "macos"))]
    if let Some((found, names)) = meta_from_listings(&paths) {
        return (paths.into_iter().zip(found).collect(), names);
    }
    // On Linux a stat costs less than finding the file in a listing, so only the names are
    // listed.
    let found = par_map(&paths, &|path| Precondition::read(path, false));
    let names = Names::of_parents(&paths);
    (paths.into_iter().zip(found).collect(), names)
}

/// One directory as a plan needs it: metadata by name, and the spellings of those names.
#[cfg(any(windows, target_os = "macos"))]
struct ListedDir {
    by_name: HashMap<String, super::folder::PlanEntry>,
    names: HashSet<OsString>,
    folded: HashMap<String, Option<String>>,
}

/// `None` when bulk listing is unavailable, so the caller stats each path.
#[cfg(any(windows, target_os = "macos"))]
fn meta_from_listings(paths: &[PathBuf]) -> Option<(Vec<Precondition>, Names)> {
    let mut parents: Vec<PathBuf> = paths
        .iter()
        .filter_map(|p| p.parent().map(|d| d.to_path_buf()))
        .collect();
    parents.sort();
    parents.dedup();
    let listed = par_map(&parents, &|dir| {
        let list = super::folder::list_for_plan(dir).ok()?;
        let mut names = HashSet::with_capacity(list.len());
        let mut by_name = HashMap::with_capacity(list.len());
        let mut folded = HashMap::with_capacity(list.len());
        for e in list {
            names.insert(OsString::from(e.name.as_str()));
            match folded.entry(fold(&e.name)) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(Some(e.name.clone()));
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    *slot.get_mut() = None;
                }
            }
            by_name.insert(e.name.clone(), e);
        }
        Some(ListedDir {
            by_name,
            names,
            folded,
        })
    });
    if !parents.is_empty() && listed.iter().all(Option::is_none) {
        return None;
    }
    let mut by_dir: ByPath<Option<HashMap<String, super::folder::PlanEntry>>> =
        ByPath::with_capacity(parents.len());
    let mut name_sets = HashMap::with_capacity(parents.len());
    let mut folded = ByPath::with_capacity(parents.len());
    for (dir, entries) in parents.into_iter().zip(listed) {
        match entries {
            Some(listed) => {
                name_sets.insert(dir.clone(), listed.names);
                folded.insert(dir.clone(), listed.folded);
                by_dir.insert(dir, Some(listed.by_name));
            }
            None => {
                by_dir.insert(dir, None);
            }
        }
    }
    let found = paths
        .iter()
        .map(|path| precondition_listed(path, &by_dir))
        .collect();
    Some((found, Names::with_cache(name_sets, folded)))
}

#[cfg(any(windows, target_os = "macos"))]
fn precondition_listed(
    path: &Path,
    by_dir: &ByPath<Option<HashMap<String, super::folder::PlanEntry>>>,
) -> Precondition {
    let Some((parent, name)) = path.parent().zip(path.file_name().and_then(|n| n.to_str())) else {
        return Precondition::read(path, false);
    };
    let Some(listed) = by_dir.get(parent) else {
        return Precondition::read(path, false);
    };
    let Some(listed) = listed else {
        return Precondition::read(path, false);
    };
    match listed.get(name) {
        // The path may spell a name the directory stores in another case or Unicode form.
        // A stat still finds it; treating it as missing would hide that rename.
        None => Precondition::read(path, false),
        Some(e) if e.is_dir => Precondition::of(Kind::Dir),
        // A link's size is the target text, and anything else is not a regular file: both are
        // rare next to the files this listing is for, so they go through the usual stat.
        Some(e) if e.is_file => Precondition {
            kind: Kind::File,
            size: Some(e.size),
            modified: nanos(e.mtime),
            sha256: None,
            device: e.device,
            changed: nanos(e.ctime),
        },
        Some(_) => Precondition::read(path, false),
    }
}

/// Compare-time clocks/devices and prefetched metadata used to trust identical pairs.
struct TrustCtx<'a> {
    content_checked: bool,
    compared_at: Option<SystemTime>,
    side_clock: [Option<SystemTime>; 2],
    root_dev: [Option<u64>; 2],
    meta: &'a ByPath<Precondition>,
}

/// Whether the compare already proved matching bytes for this pair and both files are still
/// the size and time it saw. An edit after the compare that changes the size, the modification
/// time, or the change time is hashed.
fn contents_trusted(
    it: &DirItem,
    source: usize,
    dest: usize,
    trust: &TrustCtx<'_>,
    source_path: &Path,
    dest_path: &Path,
) -> bool {
    if !trust.content_checked || it.status != CmpStatus::Identical {
        return false;
    }
    if it.size[source] != it.size[dest] || it.mtime[source] != it.mtime[dest] {
        return false;
    }
    // Settle/size first (cheap, from prefetch_meta); volume check uses the device already
    // recorded there so nested mounts do not need another canonicalize/open per pair.
    snapshot_holds(
        trust.meta.get(source_path),
        it.size[source],
        it.mtime[source],
        trust.compared_at,
        trust.side_clock[0],
    ) && snapshot_holds(
        trust.meta.get(dest_path),
        it.size[dest],
        it.mtime[dest],
        trust.compared_at,
        trust.side_clock[1],
    ) && on_probed_volume(trust.meta.get(source_path), trust.root_dev[0])
        && on_probed_volume(trust.meta.get(dest_path), trust.root_dev[1])
        && change_still_matches(it, source, trust.meta.get(source_path), trust, 0)
        && change_still_matches(it, dest, trust.meta.get(dest_path), trust, 1)
}

/// Whether the compare's change time is still the one on `now`, and was settled when the compare
/// ran. File systems stamp a change with the last tick of their clock: every few milliseconds
/// on Linux before 6.13, every second on HFS+. An edit in the same tick as the change before it,
/// with the modification time put back, looks like no edit. No recorded change time means the
/// listing cannot see one (Windows find data), so size and modification time stand. `clock` is
/// 0 for the source and 1 for the destination in `trust`.
fn change_still_matches(
    it: &DirItem,
    side: usize,
    now: Option<&Precondition>,
    trust: &TrustCtx<'_>,
    clock: usize,
) -> bool {
    let then = it.ctime.get(side).copied().flatten();
    match (then, now.and_then(|p| p.changed)) {
        (Some(_), Some(now_ns)) => {
            nanos(then) == Some(now_ns)
                && time_is_settled(then, trust.compared_at, trust.side_clock[clock])
        }
        (None, _) => true,
        (Some(_), None) => false,
    }
}

/// Whether `now` is still the file the compare recorded: a regular file of that size and time,
/// and the mtime was already settled when the compare ran (FAT 2 s, many network shares 1 s).
fn snapshot_holds(
    now: Option<&Precondition>,
    size: Option<u64>,
    mtime: Option<SystemTime>,
    compared_at: Option<SystemTime>,
    side_clock: Option<SystemTime>,
) -> bool {
    let Some(now) = now else {
        return false;
    };
    now.kind == Kind::File
        && now.size == size
        && now.modified == nanos(mtime)
        && time_is_settled(mtime, compared_at, side_clock)
}

/// Whether `time`, a file's modification or change time, is old enough that a same-size rewrite
/// would show a new one on coarse file systems. Checked against the compare start (local clock) and a probe of that folder's
/// own clock (so a slow network-share clock still works). Missing either reference means the
/// pair is hashed instead of trusted.
fn time_is_settled(
    time: Option<SystemTime>,
    compared_at: Option<SystemTime>,
    side_clock: Option<SystemTime>,
) -> bool {
    settled_before(time, compared_at) && settled_before(time, side_clock)
}

fn settled_before(time: Option<SystemTime>, reference: Option<SystemTime>) -> bool {
    let (Some(time), Some(reference)) = (time, reference) else {
        return false;
    };
    match reference.duration_since(time) {
        Ok(age) => age.as_secs() >= 3,
        Err(_) => false,
    }
}

/// "Now" on `root`'s filesystem clock, from a temporary file created there. Preserved mtimes
/// on existing files are not used: they often come from another machine (`cp -p`, `rsync -a`,
/// unpacked archives) and would defeat the slow-share settle check. `None` if the root is not
/// writable; callers then refuse the hash shortcut.
fn share_clock(root: &Path) -> Option<SystemTime> {
    let file = tempfile::Builder::new()
        .prefix(".oxidemerge-clock-")
        .tempfile_in(root)
        .ok()?;
    file.as_file().metadata().ok()?.modified().ok()
}

fn volume_id(path: &Path) -> Option<u64> {
    // Follow a final symlink so the id matches files under the real folder (`ObjectId::at`
    // uses lstat). Canonicalize also collapses intermediate links.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    ObjectId::at(&path).ok().map(|id| id.device)
}

/// The volume serial `ObjectId` reports for `path`, for the listing test.
#[cfg(all(test, windows))]
pub(super) fn volume_of_path(path: &Path) -> Option<u64> {
    ObjectId::at(path).ok().map(|id| id.device)
}

fn volume_of(md: &std::fs::Metadata, path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Some(md.dev())
    }
    #[cfg(windows)]
    {
        let _ = md;
        // The serial belongs to the directory. Opening the file to read it is most of the
        // cost of planning a tree of small files, and a file is on its directory's volume.
        path.parent()
            .and_then(super::folder::volume_serial)
            .or_else(|| ObjectId::at(path).ok().map(|id| id.device))
    }
}

/// Whether the prefetched file is on the volume probed for that root. A missing probe id
/// skips the check; a different device means a nested mount with its own clock.
fn on_probed_volume(now: Option<&Precondition>, root_dev: Option<u64>) -> bool {
    match root_dev {
        None => true,
        Some(want) => now.and_then(|p| p.device) == Some(want),
    }
}

/// The compare's digest of this side, when the file on disk is still the regular file of that
/// size and modification time. The change time is checked by the caller: a rewrite that puts
/// the modification time back still has to be read. `clock` is 0 for the source and 1 for the
/// destination in `trust`.
fn held_hash(
    it: &DirItem,
    side: usize,
    path: &Path,
    trust: &TrustCtx<'_>,
    clock: usize,
) -> Option<Precondition> {
    let sha256 = it.byte_sha256.get(side)?.clone()?;
    let now = trust.meta.get(path)?;
    if now.kind != Kind::File
        || !snapshot_holds(
            Some(now),
            it.size[side],
            it.mtime[side],
            trust.compared_at,
            trust.side_clock[clock],
        )
        || !on_probed_volume(Some(now), trust.root_dev[clock])
    {
        return None;
    }
    Some(Precondition {
        kind: Kind::File,
        size: now.size,
        modified: now.modified,
        sha256: Some(sha256),
        device: now.device,
        changed: now.changed,
    })
}

/// Files the plan will fingerprint, from the compare: a copy, a delete, or a pair whose
/// bytes may differ. A digest kept from the compare is used when the file is unchanged, so
/// those bytes are not read again. A change time that moved is read again; if that read
/// cannot open the file, the compare digest is kept while the size and modification time
/// still match. The plan still hashes anything this misses.
fn prefetch_hashes(
    items: &[DirItem],
    roots: &[PathBuf],
    source: usize,
    dest: usize,
    policy: SyncPolicy,
    trust: &TrustCtx<'_>,
    stop: &AtomicBool,
) -> ByPath<Precondition> {
    let mut paths = Vec::new();
    let mut hashed = ByPath::default();
    // Compare digest for a file that can no longer be opened, but whose size and modification
    // time still match. A permission change moves the change time without changing the bytes.
    let mut unread = ByPath::default();
    let mut take = |it: &DirItem, side: usize, path: PathBuf, clock: usize| {
        let Some(saved) = held_hash(it, side, &path, trust, clock) else {
            paths.push(path);
            return;
        };
        if change_still_matches(it, side, Some(&saved), trust, clock) {
            hashed.insert(path, saved);
        } else {
            unread.insert(path.clone(), saved);
            paths.push(path);
        }
    };
    for it in items {
        if it.is_dir {
            continue;
        }
        let rel = it.rel_path();
        let sp = under(&roots[source], &rel);
        let dp = under(&roots[dest], &rel);
        let (on_s, on_d) = (it.exists[source], it.exists[dest]);
        if on_s && on_d {
            if !contents_trusted(it, source, dest, trust, &sp, &dp) {
                take(it, source, sp, 0);
                take(it, dest, dp, 1);
            }
        } else if on_s {
            take(it, source, sp, 0);
        } else if on_d && policy.mode != SyncMode::Update {
            take(it, dest, dp, 1);
        }
    }
    let found = par_map(&paths, &|path| Precondition::read_until(path, true, stop));
    for (path, pre) in paths.into_iter().zip(found) {
        // A hash rejected because the file changed during the read stays unreadable.
        // Only a file that still cannot be opened keeps the compare digest.
        if pre.kind == Kind::Unreadable {
            if let Some(saved) = unread.remove(&path) {
                if unread_is_the_compared_file(&path, &saved) {
                    hashed.insert(path, saved);
                    continue;
                }
            }
        }
        hashed.insert(path, pre);
    }
    hashed
}

/// The unreadable `path` is still the file `saved` describes, and it cannot be opened.
fn unread_is_the_compared_file(path: &Path, saved: &Precondition) -> bool {
    let Ok(md) = std::fs::symlink_metadata(path) else {
        return false;
    };
    md.is_file()
        && Some(md.len()) == saved.size
        && nanos(md.modified().ok()) == saved.modified
        && open_nofollow(path).is_err()
}

/// Plans the synchronization of the two compared folders. Reads the files the plan would
/// touch to fingerprint them, and writes nothing. The metadata and the fingerprints are
/// read on several threads; the plan itself stays in path order.
pub fn plan(
    items: &[DirItem],
    roots: &[PathBuf],
    policy: SyncPolicy,
    scope: Scope,
    stop: &AtomicBool,
) -> Result<SyncPlan, String> {
    if policy.mode == SyncMode::TwoWay {
        return Err(tr("folder_sync.choose_baseline").into());
    }
    check_roots(roots)?;
    let unfinished = items
        .iter()
        .any(|it| matches!(it.status, CmpStatus::Pending | CmpStatus::NotCompared));
    if !scope.complete || unfinished {
        return Err(tr("folder_sync.err_incomplete").to_string());
    }
    let (s, d) = (policy.source(), policy.destination());
    let copy_links = scope.copy_links && cfg!(unix);
    if stop.load(Ordering::Relaxed) {
        return Err(tr("folder_sync.err_stopped").to_string());
    }
    let (meta, mut names) = prefetch_meta(items, roots, s, d);
    // Clocks and devices were probed before plan(); planning must not write into the roots.
    let trust = TrustCtx {
        content_checked: scope.content_checked,
        compared_at: scope.compared_at,
        side_clock: [scope.root_clocks[s], scope.root_clocks[d]],
        root_dev: [scope.root_devs[s], scope.root_devs[d]],
        meta: &meta,
    };
    let hashed = prefetch_hashes(items, roots, s, d, policy, &trust, stop);
    if stop.load(Ordering::Relaxed) {
        return Err(tr("folder_sync.err_stopped").to_string());
    }
    // Two source names one destination may take for the same one.
    // Source names that fold to one name. Each directory is folded once: many files share it.
    let mut dir_id: HashMap<String, usize> = HashMap::new();
    let mut folded_dir: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<HashMap<String, Vec<usize>>> = Vec::new();
    for (i, it) in items.iter().enumerate().filter(|(_, it)| it.exists[s]) {
        let id = if let Some(&id) = dir_id.get(&it.rel_dir) {
            id
        } else {
            let key = fold(&it.rel_dir);
            let id = *folded_dir.entry(key).or_insert_with(|| {
                groups.push(HashMap::new());
                groups.len() - 1
            });
            dir_id.insert(it.rel_dir.clone(), id);
            id
        };
        groups[id].entry(fold(&it.name)).or_default().push(i);
    }
    let clashing: HashSet<usize> = groups
        .into_iter()
        .flat_map(|g| g.into_values())
        .filter(|v| v.len() > 1)
        .flatten()
        .collect();
    let mut order: Vec<(String, usize)> = items
        .iter()
        .enumerate()
        .map(|(i, it)| (it.rel_path(), i))
        .collect();
    order.sort();
    let mut cut: HashSet<usize> = HashSet::new();
    let mut operations = Vec::new();
    // Renames only in case or Unicode form planned so far, by folder and folded name.
    let mut respelt: HashSet<(String, String)> = HashSet::new();
    for (rel, i) in order {
        if stop.load(Ordering::Relaxed) {
            return Err(tr("folder_sync.err_stopped").to_string());
        }
        let it = &items[i];
        if it.parent.is_some_and(|p| cut.contains(&p)) {
            cut.insert(i);
            continue;
        }
        let (sp, dp) = (under(&roots[s], &rel), under(&roots[d], &rel));
        let (ks, kd) = (kind_at(&meta, &sp), kind_at(&meta, &dp));
        // A file whose name the two sides spell differently only in case or Unicode form,
        // which a file system ignoring those takes for one name, with the same contents on
        // both: a mirror renames it. Planned once, as the copy and the deletion of a rename.
        if !it.is_dir
            && policy.mode == SyncMode::Mirror
            && (ks, kd) == (Kind::File, Kind::File)
            && !clashing.contains(&i)
        {
            if let (Some(a), Some(b)) = (names.spelling(&sp), names.spelling(&dp)) {
                if a != b {
                    if !respelt.insert((it.rel_dir.clone(), fold(&a))) {
                        continue;
                    }
                    let join = |n: &str| {
                        if it.rel_dir.is_empty() {
                            n.to_string()
                        } else {
                            format!("{}/{n}", it.rel_dir)
                        }
                    };
                    let (new, old) = (join(&a), join(&b));
                    let source = Precondition::read_until(&under(&roots[s], &new), true, stop);
                    let destination = Precondition::read_until(&under(&roots[d], &old), true, stop);
                    let same = source.sha256.is_some() && source.sha256 == destination.sha256;
                    let pair =
                        |path: &str, other: &str, action, reason, bytes, src, dst| SyncOperation {
                            path: path.to_string(),
                            action,
                            reason,
                            bytes,
                            source: src,
                            destination: dst,
                            renamed: same.then(|| other.to_string()),
                            from: None,
                        };
                    if same {
                        let bytes = source.size.unwrap_or(0);
                        operations.push(pair(
                            &new,
                            &old,
                            Action::Copy,
                            Reason::OnlyInSource,
                            bytes,
                            source,
                            Precondition::of(Kind::Missing),
                        ));
                        operations.push(pair(
                            &old,
                            &new,
                            Action::Delete,
                            Reason::OnlyInDestination,
                            bytes,
                            Precondition::of(Kind::Missing),
                            destination,
                        ));
                    } else {
                        // Renamed and changed: left alone, as any other name clash.
                        operations.push(pair(
                            &rel,
                            "",
                            Action::Conflict,
                            Reason::NameClash,
                            0,
                            Precondition::of(Kind::File),
                            Precondition::of(Kind::File),
                        ));
                    }
                    continue;
                }
            }
        }
        let expected = if it.is_dir { Kind::Dir } else { Kind::File };
        let in_s = ks != Kind::Missing;
        let in_d = kd != Kind::Missing;
        // A link on one side with a link or nothing on the other, synchronized as a link. The
        // compare may have found it unreadable: it reads through the link, which this does not.
        let link = copy_links
            && matches!(
                (ks, kd),
                (Kind::Link, Kind::Link)
                    | (Kind::Link, Kind::Missing)
                    | (Kind::Missing, Kind::Link)
            );
        // A link first: the compare marks one to anything but a file as an error.
        let conflict = if !link && (ks == Kind::Link || kd == Kind::Link) {
            Some(Reason::Link)
        } else if !link
            && (it.status == CmpStatus::Error || ks == Kind::Unreadable || kd == Kind::Unreadable)
        {
            Some(Reason::Unreadable)
        } else if ks == Kind::Other || kd == Kind::Other {
            Some(Reason::Special)
        } else if link && it.is_dir {
            // The compare, which does not follow links, saw a folder here: what it listed
            // inside would now be reached through the link.
            Some(Reason::ChangedSinceCompare)
        } else if !link && ((in_s && ks != expected) || (in_d && kd != expected)) {
            Some(Reason::TypeDiffers)
        } else if (in_s && !it.exists[s])
            || (in_d && !it.exists[d])
            || (in_s && !names.exact(&sp))
            || (in_d && !names.exact(&dp))
            || clashing.contains(&i)
        {
            Some(Reason::NameClash)
        } else if in_s != it.exists[s] || in_d != it.exists[d] {
            Some(Reason::ChangedSinceCompare)
        } else {
            None
        };
        let op = |action, reason, bytes, source, destination| SyncOperation {
            path: rel.clone(),
            action,
            reason,
            bytes,
            source,
            destination,
            renamed: None,
            from: None,
        };
        if let Some(reason) = conflict {
            cut.insert(i);
            operations.push(op(
                Action::Conflict,
                reason,
                0,
                Precondition::of(ks),
                Precondition::of(kd),
            ));
            continue;
        }
        let fingerprint = |p: &Path| {
            hashed
                .get(p)
                .cloned()
                .unwrap_or_else(|| Precondition::read_until(p, true, stop))
        };
        if link {
            // Nothing is ever planned under a link.
            cut.insert(i);
        }
        let planned = if link {
            match (in_s, in_d) {
                (true, false) => Some((
                    Action::Copy,
                    Reason::OnlyInSource,
                    fingerprint(&sp),
                    Precondition::of(Kind::Missing),
                )),
                (true, true) => {
                    let (a, b) = (fingerprint(&sp), fingerprint(&dp));
                    (a.sha256 != b.sha256 || a.sha256.is_none()).then_some((
                        Action::Replace,
                        Reason::Changed,
                        a,
                        b,
                    ))
                }
                (false, true) if policy.mode == SyncMode::Update => Some((
                    Action::Skip,
                    Reason::OnlyInDestination,
                    Precondition::of(Kind::Missing),
                    Precondition::of(kd),
                )),
                (false, true) => Some((
                    Action::Delete,
                    Reason::OnlyInDestination,
                    Precondition::of(Kind::Missing),
                    fingerprint(&dp),
                )),
                (false, false) => None,
            }
        } else {
            match (in_s, in_d, it.is_dir) {
                (true, false, true) => Some((
                    Action::CreateDir,
                    Reason::OnlyInSource,
                    Precondition::of(Kind::Dir),
                    Precondition::of(Kind::Missing),
                )),
                (true, false, false) => Some((
                    Action::Copy,
                    Reason::OnlyInSource,
                    fingerprint(&sp),
                    Precondition::of(Kind::Missing),
                )),
                // Identical under a compare that did not prove matching bytes (date/size, or a
                // full compare that ignores whitespace, case, structure, and so on) is hashed.
                // When the compare did prove matching bytes and the size and time still match
                // what it saw, the pair is left alone.
                (true, true, false) if !contents_trusted(it, s, d, &trust, &sp, &dp) => {
                    let (a, b) = (fingerprint(&sp), fingerprint(&dp));
                    (a.sha256 != b.sha256 || a.kind != b.kind).then_some((
                        Action::Replace,
                        Reason::Changed,
                        a,
                        b,
                    ))
                }
                (false, true, _) if policy.mode == SyncMode::Update => {
                    cut.insert(i);
                    Some((
                        Action::Skip,
                        Reason::OnlyInDestination,
                        Precondition::of(Kind::Missing),
                        Precondition::of(kd),
                    ))
                }
                (false, true, true) => Some((
                    Action::RemoveDir,
                    Reason::OnlyInDestination,
                    Precondition::of(Kind::Missing),
                    Precondition::of(Kind::Dir),
                )),
                (false, true, false) => Some((
                    Action::Delete,
                    Reason::OnlyInDestination,
                    Precondition::of(Kind::Missing),
                    fingerprint(&dp),
                )),
                _ => None,
            }
        };
        let Some((action, reason, source, destination)) = planned else {
            continue;
        };
        if (action.changes() && source.kind == Kind::Unreadable)
            || destination.kind == Kind::Unreadable
        {
            cut.insert(i);
            operations.push(op(
                Action::Conflict,
                Reason::Unreadable,
                0,
                Precondition::of(source.kind),
                Precondition::of(destination.kind),
            ));
            continue;
        }
        let bytes = match action {
            _ if link => 0,
            Action::Copy | Action::Replace => source.size.unwrap_or(0),
            Action::Delete => destination.size.unwrap_or(0),
            _ => 0,
        };
        operations.push(op(action, reason, bytes, source, destination));
    }
    // The other spelling of a name planned as a rename above is the same file to the
    // destination: deleting it as well would count it twice, or delete the file left alone.
    operations.retain(|o| {
        let (dir, name) = o.path.rsplit_once('/').unwrap_or(("", &o.path));
        o.renamed.is_some()
            || o.action != Action::Delete
            || !respelt.contains(&(dir.to_string(), fold(name)))
    });
    Ok(finish_plan(
        items, roots, policy, scope, operations, copy_links,
    ))
}

/// Plans changes in both directions from an existing, separate common ancestor. Paths
/// excluded by the folder comparison stay out of this plan. Only files are deleted.
pub fn plan_two_way(
    items: &[DirItem],
    roots: &[PathBuf],
    baseline: &Path,
    scope: Scope,
    stop: &AtomicBool,
) -> Result<SyncPlan, String> {
    check_roots(roots)?;
    for root in roots {
        check_roots(&[root.clone(), baseline.to_owned()])?;
    }
    if !scope.complete
        || items
            .iter()
            .any(|it| matches!(it.status, CmpStatus::Pending | CmpStatus::NotCompared))
    {
        return Err(tr("folder_sync.err_incomplete").into());
    }
    let mut order: Vec<_> = items.iter().map(|item| (item.rel_path(), item)).collect();
    order.sort_by(|a, b| a.0.cmp(&b.0));
    let mut counts = HashMap::<String, usize>::new();
    for (rel, _) in &order {
        *counts.entry(fold(rel)).or_default() += 1;
    }
    let mut created = [HashSet::new(), HashSet::new()];
    let mut blocked = HashSet::new();
    let mut names = Names::default();
    let mut operations = Vec::new();
    for (rel, it) in order {
        if stop.load(Ordering::Relaxed) {
            return Err(tr("folder_sync.err_stopped").into());
        }
        if parent_paths(&rel).any(|parent| blocked.contains(parent)) {
            continue;
        }
        let read = |root: &Path, names: &mut Names| {
            let path = under(root, &rel);
            if escapes(root, &rel, &path) {
                return Precondition::of(Kind::Unreadable);
            }
            if names
                .spelling(&path)
                .is_some_and(|name| path.file_name().is_some_and(|n| n != name.as_str()))
            {
                return Precondition::of(Kind::Unreadable);
            }
            Precondition::read_until(&path, true, stop)
        };
        let [left, right] = [read(&roots[0], &mut names), read(&roots[1], &mut names)];
        let base = read(baseline, &mut names);
        if stop.load(Ordering::Relaxed) {
            return Err(tr("folder_sync.err_stopped").into());
        }
        let kinds = [left.kind, right.kind, base.kind];
        let problem = if counts[&fold(&rel)] > 1 {
            Some(Reason::NameClash)
        } else if kinds.contains(&Kind::Link) {
            // Before an error: the compare marks a link to anything but a file as one.
            Some(Reason::Link)
        } else if kinds.contains(&Kind::Unreadable) || it.status == CmpStatus::Error {
            Some(Reason::Unreadable)
        } else if kinds.contains(&Kind::Other) {
            Some(Reason::Special)
        } else if kinds.contains(&Kind::Dir) && kinds.contains(&Kind::File) {
            Some(Reason::TypeDiffers)
        } else if [left.kind != Kind::Missing, right.kind != Kind::Missing] != it.exists[..2] {
            Some(Reason::ChangedSinceCompare)
        } else {
            None
        };
        let operation = |source: Precondition, destination: Precondition, from, action, reason| {
            let bytes = match action {
                Action::Copy | Action::Replace => source.size.unwrap_or(0),
                Action::Delete => destination.size.unwrap_or(0),
                _ => 0,
            };
            SyncOperation {
                path: rel.clone(),
                action,
                reason,
                bytes,
                source,
                destination,
                renamed: None,
                from,
            }
        };
        if let Some(reason) = problem {
            operations.push(operation(left, right, None, Action::Conflict, reason));
            blocked.insert(rel);
            continue;
        }
        if left.matches(&right) {
            continue;
        }
        let (source, destination, side) = if base.matches(&right) {
            (left, right, Side::Left)
        } else if base.matches(&left) {
            (right, left, Side::Right)
        } else {
            operations.push(operation(
                left,
                right,
                None,
                Action::Conflict,
                Reason::BothChanged,
            ));
            continue;
        };
        let d = 1 - side.index();
        let parent_ready = parent_paths(&rel).all(|parent| {
            created[d].contains(parent)
                || Precondition::read(&under(&roots[d], parent), false).kind == Kind::Dir
        });
        let (action, reason) = match (source.kind, destination.kind) {
            (Kind::Missing, Kind::Dir) => continue,
            (Kind::Dir, Kind::Missing) if parent_ready => {
                created[d].insert(rel.clone());
                (Action::CreateDir, Reason::OnlyInSource)
            }
            (Kind::File, Kind::Missing) if parent_ready => (Action::Copy, Reason::OnlyInSource),
            (Kind::File, Kind::File) if parent_ready => (Action::Replace, Reason::Changed),
            (Kind::Missing, Kind::File) if parent_ready => {
                (Action::Delete, Reason::OnlyInDestination)
            }
            _ => (Action::Conflict, Reason::BothChanged),
        };
        operations.push(operation(source, destination, Some(side), action, reason));
    }
    Ok(finish_plan(
        items,
        roots,
        SyncPolicy::TWO_WAY,
        scope,
        operations,
        false,
    ))
}

fn finish_plan(
    items: &[DirItem],
    roots: &[PathBuf],
    policy: SyncPolicy,
    scope: Scope,
    mut operations: Vec<SyncOperation>,
    copy_links: bool,
) -> SyncPlan {
    operations.sort_by(|a, b| {
        let phase = |o: &SyncOperation| match o.action {
            Action::CreateDir => 0,
            Action::Copy | Action::Replace => 1,
            Action::Delete => 2,
            Action::RemoveDir => 3,
            Action::Skip | Action::Conflict => 4,
        };
        let deleting = matches!(a.action, Action::Delete | Action::RemoveDir);
        phase(a).cmp(&phase(b)).then_with(|| {
            // Deepest first, so a folder is emptied before it is removed.
            if deleting {
                b.path.cmp(&a.path)
            } else {
                a.path.cmp(&b.path)
            }
        })
    });
    if policy.mode != SyncMode::TwoWay {
        pair_renames(&mut operations);
    }
    let mut estimate = Estimate {
        destination_entries: if policy.mode == SyncMode::TwoWay {
            (0..2)
                .map(|side| items.iter().filter(|it| it.exists[side]).count())
                .min()
                .unwrap_or(0)
        } else {
            items
                .iter()
                .filter(|it| it.exists[policy.destination()])
                .count()
        },
        ..Estimate::default()
    };
    for o in &operations {
        match o.action {
            Action::CreateDir => estimate.create_dirs += 1,
            Action::Copy => estimate.copies += 1,
            Action::Replace => estimate.replaces += 1,
            Action::Delete | Action::RemoveDir => estimate.deletes += 1,
            Action::Skip => estimate.skips += 1,
            Action::Conflict => estimate.conflicts += 1,
        }
        match o.action {
            Action::Copy | Action::Replace => estimate.bytes += o.bytes,
            Action::Delete => estimate.deleted_bytes += o.bytes,
            _ => {}
        }
        if o.action == Action::Copy && o.renamed.is_some() {
            estimate.renames += 1;
        }
    }
    let mut warnings = Vec::new();
    if scope.excluded && policy.mode != SyncMode::Update {
        warnings.push(PlanWarning::Excluded);
    }
    if estimate.conflicts > 0 {
        warnings.push(PlanWarning::Conflicts {
            count: estimate.conflicts,
        });
    }
    let mut plan = SyncPlan {
        version: PLAN_VERSION,
        id: String::new(),
        policy,
        filter: scope.filter,
        skip_hidden: scope.skip_hidden,
        folders: folders_digest(roots),
        copy_links,
        operations,
        warnings,
        estimate,
    };
    if plan.large_deletion() {
        plan.warnings.push(PlanWarning::LargeDeletion {
            count: plan.deletions(),
        });
    }
    plan.id = plan.identity();
    plan
}

/// How a synchronization ended.
#[derive(Debug)]
pub enum SyncOutcome {
    /// Nothing was changed: the plan no longer fits the folders, or they may not be synced.
    NotApplied(Problem, Vec<String>),
    /// Every planned change was made and checked. `kept` lists folders left in place
    /// because they still hold items the compare did not list.
    Applied { changes: usize, kept: Vec<String> },
    /// Stopped part way, by the user (`reason` is `None`) or a failure, and undone as far as
    /// `rollback` says.
    Stopped {
        reason: Option<String>,
        rollback: RollbackOutcome,
        /// What the failure was; `None` when the user stopped it.
        failure: Option<Problem>,
    },
}

impl SyncOutcome {
    /// What kept the synchronization from simply succeeding, in the shared taxonomy.
    pub fn problem(&self) -> Option<Problem> {
        match self {
            SyncOutcome::Applied { .. } => None,
            SyncOutcome::NotApplied(problem, _) => Some(*problem),
            SyncOutcome::Stopped { rollback, .. } if !rollback.complete() => {
                Some(Problem::RecoveryNeeded)
            }
            SyncOutcome::Stopped { reason: None, .. } => Some(Problem::Canceled),
            SyncOutcome::Stopped { failure, .. } => Some(failure.unwrap_or(Problem::WriteFailure)),
        }
    }
}

#[derive(Debug, Default)]
pub struct RollbackOutcome {
    pub restored: usize,
    /// Paths not put back, and why.
    pub failed: Vec<(String, String)>,
    /// The recovery journal, kept with its copies while something was not put back.
    pub journal: Option<PathBuf>,
}

impl RollbackOutcome {
    pub fn complete(&self) -> bool {
        self.failed.is_empty() && self.journal.is_none()
    }
}

/// Where recovery journals are kept: in the settings folder, never in a synced folder.
pub fn journal_root() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("sync-recovery"))
}

#[derive(Serialize, Deserialize)]
struct Header {
    version: u32,
    plan: String,
    roots: [PathBuf; 2],
    destination: usize,
    #[serde(default)]
    destination_id: Option<RootId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    other_id: Option<RootId>,
    started: u64,
    /// Where the journal is, which is not written in it.
    #[serde(skip)]
    dir: PathBuf,
}

impl Header {
    fn temp_prefix(&self) -> String {
        if self.version <= 6 {
            return plan_temp_prefix(&self.plan);
        }
        let nonce = self
            .dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        format!(".oxidemerge-sync-{nonce}-")
    }

    fn legacy(&self) -> bool {
        self.version < SINGLE_DESTINATION_JOURNAL_VERSION
    }

    fn check_destination(&self) -> std::io::Result<()> {
        let root = &self.roots[self.destination];
        let refused = || std::io::Error::other(tr("folder_sync.err_recovery_root"));
        // Released journals named the folder by its path. They have no directory identity.
        if self.legacy() {
            return if root.is_dir() {
                Ok(())
            } else {
                Err(refused())
            };
        }
        let current = RootId::at(root).ok();
        let same = |recorded: &RootId, live: &RootId| {
            recorded.object.identifies(&live.object) && recorded.created == live.created && {
                #[cfg(unix)]
                {
                    recorded.filesystem == live.filesystem
                }
                #[cfg(not(unix))]
                {
                    let _ = (recorded, live);
                    true
                }
            }
        };
        let other_matches = self.other_id.as_ref().is_none_or(|id| {
            RootId::at(&self.roots[1 - self.destination])
                .ok()
                .is_some_and(|live| same(id, &live))
        });
        if self
            .destination_id
            .as_ref()
            .is_some_and(|id| current.as_ref().is_some_and(|live| same(id, live)))
            && other_matches
        {
            Ok(())
        } else {
            Err(refused())
        }
    }

    fn root_for(&self, entry: &Entry) -> &Path {
        &self.roots[entry.side.map_or(self.destination, Side::index)]
    }
}

/// What a destination path held before the synchronization changed it.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Before {
    // Older journals recorded intent without identifying the object they published.
    Missing,
    Created {
        id: ObjectId,
    },
    /// A folder, with its Unix permission bits and its time in nanoseconds since 1970, which
    /// journals of earlier versions do not have.
    Dir {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original_id: Option<ObjectId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modified: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<(u32, u32)>,
        #[serde(default, skip_serializing_if = "fsutil::LinuxXattrs::is_empty")]
        access_xattrs: fsutil::LinuxXattrs,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acl: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        windows_dacl: Option<String>,
    },
    File {
        /// The copy in the journal, relative to it.
        backup: String,
        sha256: String,
        /// Its access control list on macOS, as text: kept apart from the copy, which a list
        /// denying deletion would keep in the journal for good. Journals of earlier versions
        /// do not have it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acl: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        windows_dacl: Option<String>,
    },
    /// Nothing was there; the destination file `from` (relative to the folder) was moved
    /// there, through `via` beside it, a temporary name of its own.
    Moved {
        from: String,
        via: String,
    },
    /// A symbolic link to `target`.
    Link {
        target: String,
        sha256: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    side: Option<Side>,
    before: Before,
    /// The fingerprint of the file written there, so only that is undone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    published: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parents: Vec<ObjectId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    move_parents: Vec<ObjectId>,
}

/// A journal file this program holds the lock of, let go of when it is dropped. Closing the
/// file alone is not enough: a program being started at that moment holds a copy of every
/// open file until it runs, and with it the lock, so a window listing the journals then would
/// find this one in use. Letting the lock go explicitly frees it for those copies too.
struct Locked(std::fs::File);

impl std::ops::Deref for Locked {
    type Target = std::fs::File;
    fn deref(&self) -> &std::fs::File {
        &self.0
    }
}

impl std::ops::DerefMut for Locked {
    fn deref_mut(&mut self) -> &mut std::fs::File {
        &mut self.0
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// An append-only record, flushed to disk before each change it describes. Its file stays
/// locked while the synchronization runs or is undone, so another window does not take it
/// for one that did not finish.
struct Journal {
    dir: PathBuf,
    file: Locked,
    header: Header,
    entries: Vec<Entry>,
}

impl Journal {
    fn create(root: &Path, plan: &SyncPlan, roots: &[PathBuf]) -> std::io::Result<Journal> {
        let destination = plan.policy.destination();
        let destination_id = RootId::at(&roots[destination])?;
        let other_id = (plan.policy.mode == SyncMode::TwoWay)
            .then(|| RootId::at(&roots[1 - destination]))
            .transpose()?;
        std::fs::create_dir_all(root)?;
        let started = nanos(Some(SystemTime::now())).unwrap_or(0) / 1_000_000;
        let temp = tempfile::Builder::new()
            .prefix("run-")
            .rand_bytes(16)
            .tempdir_in(root)?;
        let dir = temp.path().to_path_buf();
        std::fs::create_dir(dir.join("files"))?;
        let header = Header {
            version: JOURNAL_VERSION,
            plan: plan.id.clone(),
            roots: [roots[0].clone(), roots[1].clone()],
            destination,
            destination_id: Some(destination_id),
            other_id,
            started,
            dir: dir.clone(),
        };
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .append(true)
            .open(dir.join(JOURNAL_FILE))?;
        file.lock()?;
        let file = Locked(file);
        // Written last: a journal without its header is not offered for recovery.
        let json = serde_json::to_vec(&header).map_err(std::io::Error::other)?;
        let mut h = std::fs::File::create(dir.join(HEADER_FILE))?;
        h.write_all(&json)?;
        h.sync_all()?;
        sync_dir(&dir)?;
        sync_dir(root)?;
        let dir = temp.keep();
        Ok(Journal {
            dir,
            file,
            header,
            entries: Vec::new(),
        })
    }

    fn record(&mut self, mut entry: Entry) -> std::io::Result<()> {
        self.header.check_destination()?;
        let root = self.header.root_for(&entry);
        entry.parents = parent_paths(&entry.path)
            .map(|p| ObjectId::at(&under(root, p)))
            .collect::<Result<_, _>>()?;
        if let Before::Moved { from, .. } = &entry.before {
            entry.move_parents = parent_paths(from)
                .map(|p| ObjectId::at(&under(root, p)))
                .collect::<Result<_, _>>()?;
        }
        let line = serde_json::to_string(&entry).map_err(std::io::Error::other)?;
        self.file.write_all(format!("{line}\n").as_bytes())?;
        self.file.sync_data()?;
        self.entries.push(entry);
        Ok(())
    }

    /// When a same-volume rename changes the object's identity (empty files on FAT and
    /// exFAT), append that identity. The journal is opened for appending, so a rewrite from
    /// the start would add a second copy and `set_len` would then keep or cut the original
    /// lines. Recovery applies the appended line; a line cut short is ignored.
    fn confirm_object(&mut self, path: &Path) -> std::io::Result<()> {
        let id = ObjectId::at(path)?;
        let Some(index) = self.entries.len().checked_sub(1) else {
            return Ok(());
        };
        let note = match &self.entries[index].before {
            Before::Created { id: recorded } if *recorded != id => IdentityConfirm {
                confirm: index,
                created: Some(id),
                published: None,
            },
            _ if self.entries[index].published.is_some()
                && self.entries[index].published != Some(id) =>
            {
                IdentityConfirm {
                    confirm: index,
                    created: None,
                    published: Some(id),
                }
            }
            _ => return Ok(()),
        };
        let line = serde_json::to_string(&note).map_err(std::io::Error::other)?;
        self.file.write_all(format!("{line}\n").as_bytes())?;
        self.file.sync_data()?;
        apply_identity_confirm(&mut self.entries, note)
    }

    /// Copies the destination file `path` into the journal, refusing it unless it is still
    /// the planned `expected` one. Returns what the file was as it was copied, to tell
    /// whether it is written to again before it is replaced or deleted.
    fn keep(
        &mut self,
        path: &Path,
        expected: &str,
        stop: &AtomicBool,
    ) -> std::io::Result<(Before, Stamp)> {
        let name = format!("files/{}", self.entries.len());
        let files = self.dir.join("files");
        let to = self.dir.join(&name);
        let id = ObjectId::at(path)?;
        let mut src = open_nofollow(path)?;
        let md = src.metadata()?;
        let mut tmp = tempfile::Builder::new()
            .prefix(".oxidemerge-")
            .tempfile_in(fsutil::long_path_for(&files, ".oxidemerge-".len() + 16))?;
        let sha256 = copy_hashing(&mut src, tmp.as_file_mut(), stop)?;
        let stamp = Stamp::of(&md, id);
        if sha256 != expected || Stamp::at(path) != Some(stamp) {
            return Err(changed_since_preview());
        }
        if let Ok(t) = md.modified() {
            let _ = tmp.as_file().set_modified(t);
        }
        fsutil::copy_mac_metadata(&src, tmp.as_file());
        // With the extended attributes, owner and group of the file kept, where this user may
        // give them, so that undoing gives them back.
        fsutil::copy_linux_xattrs_of(&src, tmp.as_file(), fsutil::Xattrs::All);
        let _ = fsutil::give_copy_access(tmp.as_file(), &md, Some(&md), false);
        tmp.as_file().sync_all()?;
        tmp.persist(fsutil::long_path(&to)).map_err(|e| e.error)?;
        sync_dir(&files)?;
        Ok((
            Before::File {
                backup: name,
                sha256,
                acl: fsutil::mac_acl(&src),
                #[cfg(windows)]
                windows_dacl: fsutil::windows_dacl(path)?,
                #[cfg(not(windows))]
                windows_dacl: None,
            },
            stamp,
        ))
    }

    fn temp_prefix(&self) -> String {
        self.header.temp_prefix()
    }
}

/// A path that is no longer as the preview found it.
#[derive(Debug)]
struct Changed;

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(tr("folder_sync.err_changed"))
    }
}

impl std::error::Error for Changed {}

fn changed_since_preview() -> std::io::Error {
    std::io::Error::other(Changed)
}

/// The problem a failed step is.
fn problem_of(e: &std::io::Error) -> Problem {
    if e.get_ref().is_some_and(|inner| inner.is::<Changed>()) {
        Problem::Stale
    } else {
        Problem::of_io(e, true)
    }
}

/// Where [`publish`] may put a file.
enum Place {
    /// Only where nothing is.
    New,
    /// Over the file there, only while it is still the one stamped, if one is.
    Over(Stamp),
}

/// Whose owner and group a file [`publish`] puts in place takes, where this user may give
/// them.
#[derive(Clone, Copy)]
enum Owner<'a> {
    /// The file it replaces; a new one has the group new files get in its folder.
    Replaced,
    /// The file it is copied from: a backup made with the owner of the file it kept.
    Source {
        mac_acl: Option<&'a str>,
        windows_dacl: Option<&'a str>,
    },
}

/// Copies `from` to a temporary file beside `to` named with `prefix`, checks it against
/// `expected` and renames it into place. `to` gets the time and permissions of `from`, as
/// `cp` copies them, and the owner and group `owner` names.
#[allow(clippy::too_many_arguments)]
fn publish(
    from: &Path,
    to: &Path,
    expected: &str,
    place: Place,
    owner: Owner<'_>,
    prefix: &str,
    prepare: &mut dyn FnMut(&Path) -> std::io::Result<()>,
    staged: &dyn Fn() -> std::io::Result<()>,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    let dir = to
        .parent()
        .ok_or_else(|| std::io::Error::other(tr("folder_sync.err_not_file")))?;
    // Staged beside the file under its long-path name, so the rename below is not refused.
    // The temporary name is the prefix and the random characters `tempfile` adds to it, which
    // count towards the limit as much as the folder does.
    let mut tmp = tempfile::Builder::new()
        .prefix(prefix)
        .tempfile_in(fsutil::long_path_for(dir, prefix.len() + 16))?;
    #[cfg(windows)]
    match owner {
        Owner::Source {
            windows_dacl: Some(acl),
            ..
        } => fsutil::set_windows_dacl(tmp.path(), acl)?,
        Owner::Replaced if matches!(place, Place::Over(_)) => {
            fsutil::protect_windows_stage(to, tmp.path())?
        }
        _ => {}
    }
    let mut src = open_nofollow(from)?;
    let md = src.metadata()?;
    if copy_hashing(&mut src, tmp.as_file_mut(), stop)? != expected {
        return Err(changed_since_preview());
    }
    if let Ok(t) = md.modified() {
        let _ = tmp.as_file().set_modified(t);
    }
    fsutil::copy_mac_metadata(&src, tmp.as_file());
    // Given before the rename: after it, the name could lead elsewhere.
    #[cfg(unix)]
    {
        let (replaced, acl) = match (owner, &place) {
            (Owner::Source { .. }, _) => {
                // A backup, with all the attributes of the file it kept, its mode among them.
                fsutil::copy_linux_xattrs_of(&src, tmp.as_file(), fsutil::Xattrs::All);
                (Some(md.clone()), false)
            }
            (Owner::Replaced, Place::Over(_)) => {
                let old = std::fs::symlink_metadata(to).ok().filter(|m| m.is_file());
                let acl = old.is_some()
                    && fsutil::copy_linux_xattrs(to, tmp.as_file(), fsutil::Xattrs::Access);
                (old, acl)
            }
            (Owner::Replaced, Place::New) => (None, false),
        };
        // Some drives, such as FAT ones, refuse to change them; the copy is made all the same.
        let _ = fsutil::give_copy_access(tmp.as_file(), &md, replaced.as_ref(), acl);
    }
    if let Owner::Source {
        mac_acl: Some(acl),
        windows_dacl: _windows_dacl,
    } = owner
    {
        fsutil::set_mac_acl(tmp.path(), acl)?;
    }
    tmp.as_file().sync_all()?;
    // Identity after the bytes are written: on FAT and exFAT an empty temporary file's
    // directory entry changes once it holds data, so a journal recorded earlier would not
    // match the file that is renamed into place.
    prepare(tmp.path())?;
    if let Err(e) = staged() {
        // A crash leaves the temporary file behind, as the program ending would.
        if is_crash(&e) {
            let _ = tmp.keep();
        }
        return Err(e);
    }
    match place {
        Place::New => {
            tmp.persist_noclobber(fsutil::long_path(to))
                .map_err(|e| e.error)?;
        }
        Place::Over(stamp) => {
            if Stamp::at(to) != Some(stamp) {
                return Err(changed_since_preview());
            }
            let original = std::fs::symlink_metadata(to).map(|m| m.permissions());
            let unlocked = cfg!(windows) && fsutil::make_writable(to);
            if let Err(e) = fsutil::persist_with_acl(tmp, to, matches!(owner, Owner::Replaced)) {
                if let (true, Ok(p)) = (unlocked, original) {
                    let _ = std::fs::set_permissions(to, p);
                }
                return Err(e);
            }
        }
    }
    // Windows can neither remove a read-only temporary file nor rename over a read-only file,
    // so there the permissions are set after the rename.
    #[cfg(not(unix))]
    let _ = std::fs::set_permissions(to, md.permissions());
    // Some network file systems cannot flush a folder; the journal still has the backup.
    let _ = sync_dir(dir);
    Ok(())
}

/// A failure or crash injected by tests between the steps of applying and undoing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
enum Point {
    /// Once the journal is made, before anything changes.
    Journaled,
    /// Before changing a path.
    Before,
    /// Once the journal records a change, before it is made.
    Recorded,
    /// Once a copy is written in full to its temporary name, before it is renamed into place.
    Staged,
    /// After a file was written, before it is checked.
    Written,
    /// Half way through moving a renamed file: at its temporary name.
    Moving,
    /// Before putting a path back. A crash here ends undoing at once, keeping the journal.
    Rollback,
    /// A removed directory has been recreated under its temporary name.
    RestorePrepared,
    /// Once every change is made and checked, before the journal is removed.
    Verified,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
enum Fault {
    None,
    Fail,
    /// Fail as a write to a full file system does.
    Full,
    /// End at once, as if the program ended, leaving the journal.
    Crash,
}

type Faults<'a> = &'a dyn Fn(Point, &str) -> Fault;

/// The program ending, injected by tests inside a step.
#[derive(Debug)]
struct Crash;

impl std::fmt::Display for Crash {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("crash")
    }
}

impl std::error::Error for Crash {}

fn injected() -> std::io::Error {
    std::io::Error::other("injected failure")
}

/// The error `fault` stands for at `point` of `path`, if any.
fn hit(fault: Faults, point: Point, path: &str) -> std::io::Result<()> {
    match fault(point, path) {
        Fault::None => Ok(()),
        Fault::Fail => Err(injected()),
        Fault::Full => Err(std::io::ErrorKind::StorageFull.into()),
        Fault::Crash => Err(std::io::Error::other(Crash)),
    }
}

fn is_crash(e: &std::io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<Crash>())
}

/// Applies `plan` to the folders it was made for, keeping a recovery journal under
/// `journal_root`. `done` counts the changes made; setting `stop` stops and undoes them.
pub fn apply(
    plan: &SyncPlan,
    roots: &[PathBuf],
    journal_root: &Path,
    stop: &AtomicBool,
    done: &AtomicUsize,
) -> SyncOutcome {
    apply_with(plan, roots, journal_root, stop, done, &|_, _| Fault::None)
}

/// Refuses a plan whose new files, or whose journal copies of the files it replaces and
/// deletes, do not fit in the free space of their file systems. When the journal is on the
/// destination's file system, each file it keeps a copy of is replaced or deleted straight
/// after, so only the largest of them is there twice at once.
fn check_space(plan: &SyncPlan, roots: &[PathBuf], journal_root: &Path) -> Result<(), String> {
    if plan.policy.mode == SyncMode::TwoWay {
        let mut volumes: Vec<(&Path, u64)> = Vec::new();
        for path in [roots[0].as_path(), roots[1].as_path(), journal_root] {
            if !volumes.iter().any(|(volume, _)| same_volume(path, volume)) {
                volumes.push((path, 0));
            }
        }
        for o in &plan.operations {
            if matches!(o.action, Action::Copy | Action::Replace) {
                let (_, d) = o.direction(plan.policy);
                if let Some((_, bytes)) =
                    volumes.iter_mut().find(|(v, _)| same_volume(v, &roots[d]))
                {
                    *bytes = bytes.saturating_add(o.bytes);
                }
            }
            if matches!(o.action, Action::Delete | Action::Replace) {
                if let Some((_, bytes)) = volumes
                    .iter_mut()
                    .find(|(v, _)| same_volume(v, journal_root))
                {
                    *bytes = bytes.saturating_add(o.destination.size.unwrap_or(0));
                }
            }
        }
        return verify_space(volumes);
    }
    let (s, d) = (plan.policy.source(), plan.policy.destination());
    let destination = roots[d].as_path();
    // A rename that moves the file it deletes into the copy's place writes and keeps nothing;
    // one that is copied and deleted instead counts as both.
    let renames: HashMap<&str, &SyncOperation> = plan
        .operations
        .iter()
        .filter(|o| o.action == Action::Copy)
        .filter_map(|o| Some((o.renamed.as_deref()?, o)))
        .collect();
    // The deletions by path, so each copy finds its own at once, however many renames.
    let deletions: HashMap<&str, &SyncOperation> = plan
        .operations
        .iter()
        .filter(|o| o.action == Action::Delete)
        .map(|o| (o.path.as_str(), o))
        .collect();
    let moved = |o: &SyncOperation| match (o.action, o.renamed.as_deref()) {
        (Action::Copy, Some(old)) => deletions
            .get(old)
            .is_some_and(|old| moves(o, old, roots, s, d)),
        (Action::Delete, Some(_)) => renames
            .get(o.path.as_str())
            .is_some_and(|copy| moves(copy, o, roots, s, d)),
        _ => false,
    };
    let changes = || {
        plan.operations
            .iter()
            .filter(move |o| o.action.changes() && !moved(o))
    };
    let written: u64 = changes()
        .filter(|o| matches!(o.action, Action::Copy | Action::Replace))
        .map(|o| o.bytes)
        .sum();
    let kept = || {
        changes()
            .filter(|o| matches!(o.action, Action::Replace | Action::Delete))
            .filter_map(|o| o.destination.size)
    };
    let needs = if same_volume(destination, journal_root) {
        vec![(destination, written + kept().max().unwrap_or(0))]
    } else {
        vec![(destination, written), (journal_root, kept().sum())]
    };
    verify_space(needs)
}

pub(crate) fn verify_space(needs: Vec<(&Path, u64)>) -> Result<(), String> {
    for (path, need) in needs {
        match free_space(path) {
            Some(free) if need > free => {
                return Err(trf(
                    "folder_sync.err_no_space",
                    &[
                        ("path", path.display().to_string()),
                        ("need", mib(need)),
                        ("free", mib(free)),
                    ],
                ))
            }
            _ => {}
        }
    }
    Ok(())
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

/// Whether the rename made of `copy` and `old`, its deletion, moves the file rather than
/// copying and deleting it: only within one file system, and since a move keeps the file's
/// time and permissions, only when the source has the same ones, unless only the spelling of
/// the name changed.
fn moves(copy: &SyncOperation, old: &SyncOperation, roots: &[PathBuf], s: usize, d: usize) -> bool {
    let (sp, dp) = (under(&roots[s], &copy.path), under(&roots[d], &copy.path));
    let odp = under(&roots[d], &old.path);
    let one_volume = match (odp.parent(), dp.parent()) {
        (Some(a), Some(b)) => same_volume(a, b),
        _ => false,
    };
    one_volume && (respelled(copy) || same_time_and_mode(&sp, &odp))
}

/// Whether files `a` and `b` have the same modification time and permissions. Times
/// within 2 seconds count as the same: FAT and some network shares round them.
fn same_time_and_mode(a: &Path, b: &Path) -> bool {
    let (Ok(a), Ok(b)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    let close = match (a.modified(), b.modified()) {
        (Ok(x), Ok(y)) => {
            let gap = x.duration_since(y).or_else(|_| y.duration_since(x));
            gap.is_ok_and(|g| g <= std::time::Duration::from_secs(2))
        }
        _ => false,
    };
    close && a.permissions() == b.permissions()
}

#[cfg(unix)]
fn same_volume(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_volume(_: &Path, _: &Path) -> bool {
    true
}

#[cfg(test)]
thread_local! {
    /// The free space tests pretend every file system has.
    pub(crate) static FREE_SPACE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Bytes the user may still write on the file system holding `path`, when it can be told.
fn free_space(path: &Path) -> Option<u64> {
    #[cfg(test)]
    if let Some(free) = FREE_SPACE.with(|f| f.get()) {
        return Some(free);
    }
    free_space_of(path)
}

#[cfg(unix)]
fn free_space_of(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statvfs` is plain integers, for which all zeroes is a valid value.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a NUL-terminated path and `st` a writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
}

/// Not known here; a full disk then fails a write, which is undone like any other failure.
#[cfg(not(unix))]
fn free_space_of(_: &Path) -> Option<u64> {
    None
}

/// Every check that may refuse the plan before anything is changed.
/// Check the kernel/filesystem operation needed by directory changes and optimized renames
/// while the synchronization can still be refused without applying any operation.
#[cfg(target_os = "linux")]
fn check_exclusive_rename(plan: &SyncPlan, roots: &[PathBuf]) -> std::io::Result<()> {
    let mut checked = HashSet::new();
    for o in &plan.operations {
        let destination = &roots[o.direction(plan.policy).1];
        let uses_rename = matches!(o.action, Action::CreateDir | Action::RemoveDir)
            || (o.action == Action::Copy && (o.renamed.is_some() || o.source.kind == Kind::Link));
        if !uses_rename {
            continue;
        }
        let path = under(destination, &o.path);
        let Some(parent) = path.ancestors().skip(1).find(|p| p.is_dir()) else {
            continue;
        };
        if !checked.insert(parent.to_path_buf()) {
            continue;
        }
        // A private probe can never overwrite a folder entry. Write failures other than
        // unsupported rename are reported by the normal apply path with its usual context.
        let probe = tempfile::Builder::new()
            .prefix(".oxidemerge-probe-")
            .tempdir_in(parent)
            .and_then(|dir| {
                let from = dir.path().join("from");
                std::fs::create_dir(&from)?;
                move_new(&from, &dir.path().join("to"))
            });
        if let Err(e) = probe {
            if e.kind() == std::io::ErrorKind::Unsupported {
                return Err(std::io::Error::new(
                    e.kind(),
                    trf(
                        "folder_sync.err_rename_unsupported",
                        &[("path", parent.display().to_string())],
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn preflight(
    plan: &SyncPlan,
    roots: &[PathBuf],
    journal_root: &Path,
    stop: &AtomicBool,
) -> Result<(), (Problem, Vec<String>)> {
    let one = |p: Problem| move |s: String| (p, vec![s]);
    if plan.version != PLAN_VERSION {
        return Err(one(Problem::Unsupported)(trf(
            "folder_sync.err_future_version",
            &[("n", plan.version.to_string())],
        )));
    }
    if plan.id != plan.identity() {
        return Err(one(Problem::Stale)(
            tr("folder_sync.err_plan_altered").to_string(),
        ));
    }
    check_roots(roots).map_err(one(Problem::Unsupported))?;
    if plan.folders != folders_digest(roots) {
        return Err(one(Problem::Stale)(
            tr("folder_sync.err_other_folders").to_string(),
        ));
    }
    // Checked before it is created, so a refused journal leaves nothing in a synced folder.
    let journal = real_path(journal_root);
    for r in roots {
        let r = std::fs::canonicalize(r).map_err(|e| one(Problem::ReadFailure)(e.to_string()))?;
        if journal.starts_with(&r) || r.starts_with(&journal) {
            return Err(one(Problem::Unsupported)(
                tr("folder_sync.err_journal_inside").to_string(),
            ));
        }
    }
    std::fs::create_dir_all(journal_root).map_err(|e| one(Problem::WriteFailure)(e.to_string()))?;
    check_space(plan, roots, journal_root).map_err(one(Problem::WriteFailure))?;
    if pending_for_roots(journal_root, roots) {
        return Err(one(Problem::RecoveryNeeded)(
            tr("folder_sync.err_unfinished").to_string(),
        ));
    }
    let two_way = plan.policy.mode == SyncMode::TwoWay;
    if plan.operations.iter().any(|o| {
        if two_way {
            (o.action.changes() && o.from.is_none())
                || o.renamed.is_some()
                || o.action == Action::RemoveDir
                || o.source.kind == Kind::Link && o.action.changes()
        } else {
            o.from.is_some()
        }
    }) {
        return Err(one(Problem::Unsupported)(
            tr("folder_sync.err_plan_file").into(),
        ));
    }
    let mut errors = Vec::new();
    // The first thing found wrong, which is the one the errors below name first.
    let mut problem = None;
    let mut found = |p: Problem| problem = problem.or(Some(p));
    for o in plan.operations.iter().filter(|o| o.action.changes()) {
        let (s, d) = o.direction(plan.policy);
        if stop.load(Ordering::Relaxed) {
            return Err(one(Problem::Canceled)(
                tr("folder_sync.err_stopped").to_string(),
            ));
        }
        let (sp, dp) = (under(&roots[s], &o.path), under(&roots[d], &o.path));
        if escapes(&roots[d], &o.path, &dp) || escapes(&roots[s], &o.path, &sp) {
            errors.push(trf("folder_sync.err_outside", &[("path", o.path.clone())]));
            found(Problem::Unsupported);
            continue;
        }
        let hash = |p: &Precondition| p.sha256.is_some();
        let exact = respelled(o);
        let read = |p: &Path, planned: &Precondition| {
            if exact {
                read_exact(p, hash(planned), stop)
            } else {
                Precondition::read_until(p, hash(planned), stop)
            }
        };
        let now = (read(&sp, &o.source), read(&dp, &o.destination));
        if stop.load(Ordering::Relaxed) {
            return Err(one(Problem::Canceled)(
                tr("folder_sync.err_stopped").to_string(),
            ));
        }
        // A path that cannot be read now has not been shown to have changed: say which it is,
        // since a file another program holds open is put right in another way.
        let shut = |planned: &Precondition, now: &Precondition| {
            now.kind == Kind::Unreadable && planned.kind != Kind::Unreadable
        };
        if shut(&o.source, &now.0) || shut(&o.destination, &now.1) {
            errors.push(trf(
                "folder_sync.err_unreadable",
                &[("path", o.path.clone())],
            ));
            found(Problem::ReadFailure);
            continue;
        }
        if !o.source.matches(&now.0) || !o.destination.matches(&now.1) {
            errors.push(trf("folder_sync.err_stale", &[("path", o.path.clone())]));
            found(Problem::Stale);
        }
    }
    if errors.is_empty() {
        #[cfg(target_os = "linux")]
        check_exclusive_rename(plan, roots)
            .map_err(|e| (Problem::Unsupported, vec![e.to_string()]))?;
        Ok(())
    } else {
        Err((problem.unwrap_or(Problem::Stale), errors))
    }
}

fn pending_for_roots(journal_root: &Path, roots: &[PathBuf]) -> bool {
    let roots: Vec<_> = roots
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect();
    journals(journal_root).iter().any(|header| {
        header
            .roots
            .iter()
            .filter_map(|r| std::fs::canonicalize(r).ok())
            .any(|existing| {
                roots
                    .iter()
                    .any(|r| existing.starts_with(r) || r.starts_with(&existing))
            })
    })
}

/// Serialize conflict detection and durable journal creation across application instances.
fn register_journal(
    journal_root: &Path,
    plan: &SyncPlan,
    roots: &[PathBuf],
) -> Result<Journal, SyncOutcome> {
    let failure = |e| {
        SyncOutcome::NotApplied(
            Problem::WriteFailure,
            vec![format!("{}: {e}", tr("folder_sync.journal"))],
        )
    };
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(journal_root.join(".registration.lock"))
        .map_err(failure)?;
    lock.lock().map_err(failure)?;
    let _lock = Locked(lock);
    if pending_for_roots(journal_root, roots) {
        return Err(SyncOutcome::NotApplied(
            Problem::RecoveryNeeded,
            vec![tr("folder_sync.err_unfinished").to_string()],
        ));
    }
    Journal::create(journal_root, plan, roots).map_err(failure)
}

fn apply_with(
    plan: &SyncPlan,
    roots: &[PathBuf],
    journal_root: &Path,
    stop: &AtomicBool,
    done: &AtomicUsize,
    fault: Faults,
) -> SyncOutcome {
    if let Err((problem, errors)) = preflight(plan, roots, journal_root, stop) {
        return SyncOutcome::NotApplied(problem, errors);
    }
    // Recovery may run from another working folder.
    let absolute = |p: &Path| std::path::absolute(p).map_err(|e| vec![e.to_string()]);
    let (roots, journal_root) = match (
        roots
            .iter()
            .map(|r| absolute(r))
            .collect::<Result<Vec<_>, _>>(),
        absolute(journal_root),
    ) {
        (Ok(r), Ok(j)) => (r, j),
        (Err(e), _) | (_, Err(e)) => return SyncOutcome::NotApplied(Problem::ReadFailure, e),
    };
    let roots = &roots[..];
    let mut journal = match register_journal(&journal_root, plan, roots) {
        Ok(journal) => journal,
        Err(outcome) => return outcome,
    };
    let mut kept = Vec::new();
    let mut failure: Option<Option<String>> = None;
    let mut problem = None;
    let fail = |path: &str, e: std::io::Error, problem: &mut Option<Problem>| {
        *problem = Some(problem_of(&e));
        Some(Some(format!("{path}: {e}")))
    };
    match hit(fault, Point::Journaled, "") {
        Ok(()) => {}
        Err(e) if is_crash(&e) => return crashed(journal),
        Err(e) => failure = fail(tr("folder_sync.journal"), e, &mut problem),
    }
    // The deletions renames are made from, by path, and those already moved away.
    let sources: HashMap<&str, &SyncOperation> = plan
        .operations
        .iter()
        .filter(|o| o.action == Action::Delete && o.renamed.is_some())
        .map(|o| (o.path.as_str(), o))
        .collect();
    let mut moved: HashSet<&str> = HashSet::new();
    for o in plan.operations.iter().filter(|o| o.action.changes()) {
        let (s, d) = o.direction(plan.policy);
        if failure.is_some() {
            break;
        }
        if stop.load(Ordering::Relaxed) {
            failure = Some(None);
            break;
        }
        if o.action == Action::Delete && moved.contains(o.path.as_str()) {
            done.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        match fault(Point::Before, &o.path) {
            Fault::None => {}
            Fault::Fail => {
                failure = fail(&o.path, injected(), &mut problem);
                break;
            }
            Fault::Full => {
                failure = fail(
                    &o.path,
                    std::io::ErrorKind::StorageFull.into(),
                    &mut problem,
                );
                break;
            }
            Fault::Crash => return crashed(journal),
        }
        if let Err(e) = journal.header.check_destination() {
            failure = fail(&o.path, e, &mut problem);
            break;
        }
        let (sp, dp) = (under(&roots[s], &o.path), under(&roots[d], &o.path));
        if escapes(&roots[d], &o.path, &dp) || escapes(&roots[s], &o.path, &sp) {
            problem = Some(Problem::Unsupported);
            failure = Some(Some(trf(
                "folder_sync.err_outside",
                &[("path", o.path.clone())],
            )));
            break;
        }
        let from = (o.action == Action::Copy)
            .then(|| o.renamed.as_deref().and_then(|r| sources.get(r)))
            .flatten()
            .filter(|old| moves(o, old, roots, s, d));
        let result = match from {
            Some(old) => {
                let (osp, odp) = (under(&roots[s], &old.path), under(&roots[d], &old.path));
                // The old name is checked now too: a folder above it may have become a link
                // since the plan was checked.
                if escapes(&roots[d], &old.path, &odp) || escapes(&roots[s], &old.path, &osp) {
                    problem = Some(Problem::Unsupported);
                    failure = Some(Some(trf(
                        "folder_sync.err_outside",
                        &[("path", old.path.clone())],
                    )));
                    break;
                }
                let r = step_move(&mut journal, o, old, (&sp, &dp, &osp, &odp), fault, stop);
                if r.is_ok() {
                    moved.insert(old.path.as_str());
                }
                r
            }
            None => step(&mut journal, o, (&sp, &dp), &mut kept, fault, stop),
        };
        if let Err(e) = result {
            if is_crash(&e) {
                return crashed(journal);
            }
            failure = if stop.load(Ordering::Relaxed) {
                Some(None)
            } else {
                fail(&o.path, e, &mut problem)
            };
            break;
        }
        done.fetch_add(1, Ordering::Relaxed);
        match fault(Point::Written, &o.path) {
            Fault::None => {}
            Fault::Fail => {
                failure = fail(&o.path, injected(), &mut problem);
                break;
            }
            Fault::Full => {
                failure = fail(
                    &o.path,
                    std::io::ErrorKind::StorageFull.into(),
                    &mut problem,
                );
                break;
            }
            Fault::Crash => return crashed(journal),
        }
    }
    if failure.is_none() {
        if let Err(e) = journal.header.check_destination() {
            failure = fail(tr("folder_sync.journal"), e, &mut problem);
        }
    }
    if failure.is_none() {
        // Check that both the bytes and the object we published are still in place.
        let published: HashMap<_, _> = journal
            .entries
            .iter()
            .filter_map(|e| {
                let id = match e.before {
                    Before::Created { id } => Some(id),
                    _ => e.published,
                };
                id.map(|id| {
                    (
                        (
                            e.side.map_or(journal.header.destination, Side::index),
                            e.path.as_str(),
                        ),
                        id,
                    )
                })
            })
            .collect();
        for o in &plan.operations {
            if plan.policy.mode == SyncMode::TwoWay && o.action == Action::Delete {
                let (_, d) = o.direction(plan.policy);
                let path = under(&roots[d], &o.path);
                if escapes(&roots[d], &o.path, &path)
                    || Precondition::read(&path, false).kind != Kind::Missing
                {
                    problem = Some(Problem::WriteFailure);
                    failure = Some(Some(trf(
                        "folder_sync.err_verify",
                        &[("path", o.path.clone())],
                    )));
                    break;
                }
                continue;
            }
            if !matches!(o.action, Action::Copy | Action::Replace | Action::CreateDir) {
                continue;
            }
            let (_, d) = o.direction(plan.policy);
            let path = under(&roots[d], &o.path);
            let now = Precondition::read(&path, true);
            if escapes(&roots[d], &o.path, &path)
                || now.kind != o.source.kind
                || now.sha256 != o.source.sha256
                || published
                    .get(&(d, o.path.as_str()))
                    .is_none_or(|id| ObjectId::at(&path).ok().as_ref() != Some(id))
            {
                problem = Some(Problem::WriteFailure);
                failure = Some(Some(trf(
                    "folder_sync.err_verify",
                    &[("path", o.path.clone())],
                )));
                break;
            }
        }
    }
    if failure.is_none() {
        match hit(fault, Point::Verified, "") {
            Ok(()) => {}
            Err(e) if is_crash(&e) => return crashed(journal),
            Err(e) => failure = fail(tr("folder_sync.journal"), e, &mut problem),
        }
    }
    // Mark the operation finished while still holding its lock. If this fails, do
    // not report success while another invocation could still offer to undo it.
    if failure.is_none() {
        if let Err(e) = close_journal(&journal.dir) {
            failure = fail(tr("folder_sync.journal"), e, &mut problem);
        }
    }
    let Journal {
        dir,
        file,
        header,
        entries,
    } = journal;
    match failure {
        None => {
            drop(file);
            let _ = std::fs::remove_dir_all(&dir);
            SyncOutcome::Applied {
                changes: done.load(Ordering::Relaxed),
                kept,
            }
        }
        Some(reason) => {
            let mut rollback = roll_back(&header, &entries, fault);
            settle(&dir, file, &mut rollback);
            SyncOutcome::Stopped {
                failure: problem.filter(|_| reason.is_some()),
                reason,
                rollback,
            }
        }
    }
}

fn crashed(journal: Journal) -> SyncOutcome {
    SyncOutcome::Stopped {
        reason: Some("crash".into()),
        failure: Some(Problem::RecoveryNeeded),
        rollback: RollbackOutcome {
            journal: Some(journal.dir),
            ..RollbackOutcome::default()
        },
    }
}

/// Makes one planned change, rechecking what is at both paths first.
fn step(
    journal: &mut Journal,
    o: &SyncOperation,
    (sp, dp): (&Path, &Path),
    kept: &mut Vec<String>,
    fault: Faults,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    let recorded = |journal: &Journal| {
        hit(fault, Point::Recorded, &o.path)?;
        journal.header.check_destination()?;
        if journal
            .entries
            .last()
            .is_none_or(|e| !parents_match(&journal.header, e))
        {
            return Err(changed_since_preview());
        }
        Ok(())
    };
    let staged = || hit(fault, Point::Staged, &o.path);
    let unchanged = |p: &Path, planned: &Precondition| {
        planned.matches(&Precondition::read_until(
            p,
            planned.sha256.is_some() && matches!(planned.kind, Kind::File | Kind::Link),
            stop,
        ))
    };
    let entry = |before, written| Entry {
        path: o.path.clone(),
        side: o.from.map(|side| match side {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }),
        before,
        written,
        published: None,
        parents: Vec::new(),
        move_parents: Vec::new(),
    };
    let prefix = journal.temp_prefix();
    let result = match o.action {
        Action::CreateDir => {
            if !unchanged(dp, &o.destination) {
                return Err(changed_since_preview());
            }
            let tmp = stage_dir(dp, &prefix)?;
            let id = ObjectId::at(tmp.path())?;
            journal.record(entry(Before::Created { id }, None))?;
            recorded(journal)?;
            move_new(tmp.path(), dp)
        }
        Action::Copy if o.source.kind == Kind::Link => {
            let expected = o.source.sha256.clone().unwrap_or_default();
            let target = planned_link(sp, &expected)?;
            if !unchanged(dp, &o.destination) {
                return Err(changed_since_preview());
            }
            let dir = dp.parent().ok_or_else(changed_since_preview)?;
            let tmp = tempfile::Builder::new()
                .prefix(&prefix)
                .tempfile_in(dir)?
                .into_temp_path();
            std::fs::remove_file(&tmp)?;
            make_link(&target, &tmp)?;
            let id = ObjectId::at(&tmp)?;
            journal.record(entry(Before::Created { id }, Some(expected)))?;
            recorded(journal)?;
            move_new(&tmp, dp)
        }
        Action::Replace if o.source.kind == Kind::Link => {
            let expected = o.source.sha256.clone().unwrap_or_default();
            let target = planned_link(sp, &expected)?;
            let old = o.destination.sha256.clone().unwrap_or_default();
            let before = keep_link(dp, &old)?;
            replace_link(&target, dp, &old, ObjectId::at(dp)?, &prefix, |path| {
                let mut e = entry(before, Some(expected));
                e.published = Some(ObjectId::at(path)?);
                journal.record(e)?;
                recorded(journal)
            })
        }
        Action::Delete if o.destination.kind == Kind::Link => {
            if Precondition::read(sp, false).kind != Kind::Missing {
                return Err(changed_since_preview());
            }
            let old = o.destination.sha256.clone().unwrap_or_default();
            let id = ObjectId::at(dp)?;
            let before = keep_link(dp, &old)?;
            journal.record(entry(before, None))?;
            recorded(journal)?;
            planned_link(dp, &old)?;
            if ObjectId::at(dp).ok() != Some(id) {
                return Err(changed_since_preview());
            }
            remove_file(dp)
        }
        Action::Copy => {
            let expected = o.source.sha256.clone().unwrap_or_default();
            if !unchanged(dp, &o.destination) {
                return Err(changed_since_preview());
            }
            publish(
                sp,
                dp,
                &expected,
                Place::New,
                Owner::Replaced,
                &prefix,
                &mut |path| {
                    let id = ObjectId::at(path)?;
                    journal.record(entry(Before::Created { id }, Some(expected.clone())))?;
                    recorded(journal)
                },
                &staged,
                stop,
            )
        }
        Action::Replace => {
            let expected = o.source.sha256.clone().unwrap_or_default();
            let (before, stamp) =
                journal.keep(dp, o.destination.sha256.as_deref().unwrap_or(""), stop)?;
            publish(
                sp,
                dp,
                &expected,
                Place::Over(stamp),
                Owner::Replaced,
                &prefix,
                &mut |path| {
                    let mut e = entry(before.clone(), Some(expected.clone()));
                    e.published = Some(ObjectId::at(path)?);
                    journal.record(e)?;
                    recorded(journal)
                },
                &staged,
                stop,
            )
        }
        Action::Delete => {
            // Only what the source verifiably no longer has is deleted.
            if Precondition::read(sp, false).kind != Kind::Missing {
                return Err(changed_since_preview());
            }
            let (before, stamp) =
                journal.keep(dp, o.destination.sha256.as_deref().unwrap_or(""), stop)?;
            journal.record(entry(before, None))?;
            recorded(journal)?;
            if Stamp::at(dp) != Some(stamp) {
                return Err(changed_since_preview());
            }
            remove_file(dp)
        }
        Action::RemoveDir => {
            if Precondition::read(sp, false).kind != Kind::Missing || !unchanged(dp, &o.destination)
            {
                return Err(changed_since_preview());
            }
            let id = ObjectId::at(dp)?;
            let md = std::fs::symlink_metadata(dp)?;
            #[cfg(unix)]
            let mode = Some(std::os::unix::fs::PermissionsExt::mode(&md.permissions()) & 0o7777);
            #[cfg(not(unix))]
            let mode = None;
            let modified = nanos(md.modified().ok());
            #[cfg(unix)]
            let owner = {
                use std::os::unix::fs::MetadataExt;
                Some((md.uid(), md.gid()))
            };
            #[cfg(not(unix))]
            let owner = None;
            let access_xattrs = fsutil::LinuxXattrs::read(dp, fsutil::Xattrs::Access);
            #[cfg(target_os = "macos")]
            let acl = fsutil::mac_acl(&std::fs::File::open(dp)?);
            #[cfg(not(target_os = "macos"))]
            let acl = None;
            #[cfg(windows)]
            let windows_dacl = fsutil::windows_dacl(dp)?;
            #[cfg(not(windows))]
            let windows_dacl = None;
            journal.record(entry(
                Before::Dir {
                    original_id: Some(id),
                    mode,
                    modified,
                    owner,
                    access_xattrs,
                    acl,
                    windows_dacl,
                },
                None,
            ))?;
            recorded(journal)?;
            if ObjectId::at(dp).ok() != Some(id) {
                return Err(changed_since_preview());
            }
            match std::fs::remove_dir(dp) {
                Ok(()) => Ok(()),
                // Still holding items the compare did not list, which a mirror leaves alone:
                // the folder stays. Told by its entries, as systems name that error apart.
                Err(_) if std::fs::read_dir(dp).is_ok_and(|mut d| d.next().is_some()) => {
                    kept.push(o.path.clone());
                    Ok(())
                }
                // Refused otherwise (permissions, in use): a failure like any other.
                Err(e) => Err(e),
            }
        }
        Action::Skip | Action::Conflict => Ok(()),
    };
    if result.is_ok() && matches!(o.action, Action::CreateDir | Action::Copy | Action::Replace) {
        journal.confirm_object(dp)?;
    }
    result
}

/// What the destination link `path` was, for the journal, refused unless it is still the
/// planned `expected` one.
fn keep_link(path: &Path, expected: &str) -> std::io::Result<Before> {
    let target = planned_link(path, expected)?;
    Ok(Before::Link {
        target: target.to_str().unwrap_or_default().to_string(),
        sha256: expected.to_string(),
    })
}

/// A name for a file being moved into `dir`, not yet taken, which no scan of a temporary file
/// takes for a leftover copy: recovery finds it through the journal.
fn move_name(dir: &Path, prefix: &str, n: usize) -> PathBuf {
    let base = format!(
        ".oxidemerge-move-{}{n}",
        prefix.trim_start_matches(".oxidemerge-sync-")
    );
    (0..)
        .map(|k| {
            dir.join(if k == 0 {
                base.clone()
            } else {
                format!("{base}-{k}")
            })
        })
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .expect("a free name")
}

fn stage_dir(target: &Path, prefix: &str) -> std::io::Result<tempfile::TempDir> {
    let parent = target.parent().ok_or_else(changed_since_preview)?;
    let mut builder = tempfile::Builder::new();
    let prefix = format!("{prefix}dir-");
    builder.prefix(&prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o777));
    }
    builder.tempdir_in(fsutil::long_path_for(parent, prefix.len() + 16))
}

/// Renames a staged object without replacing a name another writer has taken.
pub(super) fn move_new(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    let result = {
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
        let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: both names are valid nul-terminated paths.
        unsafe {
            #[cfg(target_os = "macos")]
            {
                libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) as libc::c_long
            }
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                libc::syscall(
                    libc::SYS_renameat2,
                    libc::AT_FDCWD,
                    from.as_ptr(),
                    libc::AT_FDCWD,
                    to.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            }
        }
    };
    #[cfg(windows)]
    let result = {
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let from = fsutil::windows_path(from);
        let to = fsutil::windows_path(to);
        // SAFETY: both names are valid nul-terminated paths; no replace flag is passed.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
            -1
        } else {
            0
        }
    };
    if result != 0 {
        let e = std::io::Error::last_os_error();
        #[cfg(target_os = "linux")]
        if matches!(
            e.raw_os_error(),
            Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
        ) {
            return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, e));
        }
        return Err(if e.kind() == std::io::ErrorKind::AlreadyExists {
            changed_since_preview()
        } else {
            e
        });
    }
    for dir in [from.parent(), to.parent()].into_iter().flatten() {
        let _ = sync_dir(dir);
    }
    Ok(())
}

/// Makes the copy `o` by moving the destination file that `old`, its rename, deletes, after
/// checking all four paths are as planned. `(sp, dp)` are the copy's paths and `(osp, odp)`
/// the deletion's.
fn step_move(
    journal: &mut Journal,
    o: &SyncOperation,
    old: &SyncOperation,
    (sp, dp, osp, odp): (&Path, &Path, &Path, &Path),
    fault: Faults,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    let exact = respelled(o);
    let read = |p: &Path, hash: bool| {
        if exact {
            read_exact(p, hash, stop)
        } else {
            Precondition::read_until(p, hash, stop)
        }
    };
    let expected = o.source.sha256.clone().unwrap_or_default();
    let stamp = Stamp::at(odp);
    let id = ObjectId::at(odp)?;
    let there = read(odp, true);
    if !o.source.matches(&read(sp, true))
        || read(dp, false).kind != Kind::Missing
        || read(osp, false).kind != Kind::Missing
        || !old.destination.matches(&there)
        || there.sha256.as_deref() != Some(expected.as_str())
        || stamp.is_none()
    {
        return Err(changed_since_preview());
    }
    let dir = dp
        .parent()
        .ok_or_else(|| std::io::Error::other(tr("folder_sync.err_not_file")))?;
    let via = move_name(dir, &journal.header.temp_prefix(), journal.entries.len());
    let via_name = via
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    journal.record(Entry {
        path: o.path.clone(),
        side: None,
        before: Before::Moved {
            from: old.path.clone(),
            via: via_name,
        },
        written: Some(expected),
        published: Some(id),
        parents: Vec::new(),
        move_parents: Vec::new(),
    })?;
    if Stamp::at(odp) != stamp
        || ObjectId::at(odp).ok() != Some(id)
        || journal
            .entries
            .last()
            .is_none_or(|e| !parents_match(&journal.header, e))
    {
        return Err(changed_since_preview());
    }
    move_new(odp, &via)?;
    match fault(Point::Moving, &o.path) {
        Fault::None => {}
        Fault::Crash => return Err(std::io::Error::other(Crash)),
        _ => return Err(injected()),
    }
    move_new(&via, dp)?;
    journal.confirm_object(dp)
}

fn parent_paths(rel: &str) -> impl Iterator<Item = &str> {
    rel.match_indices('/').map(|(end, _)| &rel[..end])
}

#[derive(Serialize, Deserialize)]
struct DirectoryReceipt {
    original: Option<ObjectId>,
    restored: ObjectId,
}

/// Recovery accepts a recreated ancestor only if its receipt identifies the original.
fn parents_match(header: &Header, entry: &Entry) -> bool {
    parents_match_for(header, entry, &entry.path, &entry.parents)
        && match &entry.before {
            Before::Moved { from, .. } => {
                parents_match_for(header, entry, from, &entry.move_parents)
            }
            _ => true,
        }
}

fn parents_match_for(header: &Header, entry: &Entry, rel: &str, ids: &[ObjectId]) -> bool {
    let root = header.root_for(entry);
    if escapes(root, rel, &under(root, rel)) {
        return false;
    }
    // Older journals did not record the directories above a path.
    if header.legacy() {
        return true;
    }
    parent_paths(rel).count() == ids.len()
        && parent_paths(rel)
            .zip(ids)
            .all(|(parent, id)| parent_matches(header, root, parent, id))
}

fn parent_matches(header: &Header, root: &Path, parent: &str, id: &ObjectId) -> bool {
    ObjectId::at(&under(root, parent)).is_ok_and(|current| {
        id.identifies(&current)
            || read_directory_receipt(&header.dir, parent).is_some_and(|receipt| {
                receipt.original == Some(*id) && receipt.restored.identifies(&current)
            })
    })
}

/// A prior recovery may have emptied and removed a directory the same plan created.
/// Recognize operations already undone there without writing through a missing ancestor.
fn undone_in_removed_folder(
    header: &Header,
    entry: &Entry,
    created: &HashMap<(&Path, &str), ObjectId>,
) -> bool {
    let root = header.root_for(entry);
    let removed = parent_paths(&entry.path)
        .zip(&entry.parents)
        .find_map(|(parent, id)| {
            (!parent_matches(header, root, parent, id)).then_some((parent, id))
        });
    let Some((parent, id)) = removed else {
        return false;
    };
    if created.get(&(root, parent)) != Some(id)
        || !std::fs::symlink_metadata(under(root, parent))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return false;
    }
    match &entry.before {
        Before::Created { .. } => true,
        Before::Moved { from, .. }
            if parents_match_for(header, entry, from, &entry.move_parents) =>
        {
            let original = under(root, from);
            entry.published.as_ref().is_some_and(|id| {
                ObjectId::at(&original)
                    .ok()
                    .is_some_and(|current| id.identifies(&current))
            }) && read_exact(&original, true, &NEVER).sha256 == entry.written
        }
        _ => false,
    }
}

/// Record the directory identity before moving it into place. If recovery stops in between,
/// the next attempt can recognize a directory it restored and refuse an unrelated one.
fn directory_receipt(journal: &Path, rel: &str) -> PathBuf {
    use sha2::Digest;
    journal.join(format!(
        "restored-dir-{}.json",
        super::fsutil::hex(&Sha256::digest(rel.as_bytes()))
    ))
}

fn read_directory_receipt(journal: &Path, rel: &str) -> Option<DirectoryReceipt> {
    let data = std::fs::read(directory_receipt(journal, rel)).ok()?;
    serde_json::from_slice(&data).ok().or_else(|| {
        // Version 8 recorded only the restored directory's identity.
        serde_json::from_slice(&data)
            .ok()
            .map(|restored| DirectoryReceipt {
                original: None,
                restored,
            })
    })
}

fn owns_directory(journal: &Path, entry: &Entry, path: &Path) -> bool {
    let Before::Dir { original_id, .. } = &entry.before else {
        return false;
    };
    let Ok(id) = ObjectId::at(path) else {
        return false;
    };
    original_id
        .as_ref()
        .is_some_and(|recorded| recorded.identifies(&id))
        || read_directory_receipt(journal, &entry.path).is_some_and(|receipt| {
            receipt.restored.identifies(&id)
                && (receipt.original.is_none() || receipt.original == *original_id)
        })
}

/// Putting a directory's modification time back can also move its creation time, on a file
/// system that keeps creation no later than modification. The receipt then has to name the
/// directory as it is now, or the next attempt would take that time change for a replacement.
fn note_directory_time(journal: &Path, entry: &Entry, path: &Path) -> std::io::Result<()> {
    let Before::Dir { original_id, .. } = &entry.before else {
        return Ok(());
    };
    let current = ObjectId::at(path)?;
    let receipt = read_directory_receipt(journal, &entry.path);
    let recorded = receipt.as_ref().map(|r| r.restored).or(*original_id);
    if recorded.is_some_and(|id| id.identifies(&current)) {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&DirectoryReceipt {
        original: receipt.and_then(|r| r.original).or(*original_id),
        restored: current,
    })
    .map_err(std::io::Error::other)?;
    fsutil::write_atomic_report(&directory_receipt(journal, &entry.path), &bytes)
        .map_err(std::io::Error::other)?;
    sync_dir(journal)
}

/// Puts back what `entries` changed, last first. A path changed again since is left as it is
/// and reported.
fn roll_back(header: &Header, entries: &[Entry], fault: Faults) -> RollbackOutcome {
    let root = &header.roots[header.destination];
    let prefix = header.temp_prefix();
    let mut out = RollbackOutcome::default();
    if let Err(e) = header.check_destination() {
        out.failed.push((root.display().to_string(), e.to_string()));
        return out;
    }
    if entries
        .iter()
        .any(|e| e.side.is_some() != header.other_id.is_some())
    {
        out.failed
            .push((root.display().to_string(), tr("folder_sync.journal").into()));
        return out;
    }
    let cleanup = |blocked: &[PathBuf]| {
        let folders = entries
            .iter()
            .filter_map(|e| {
                let target = under(header.root_for(e), &e.path);
                let parent = target.parent()?;
                (parents_match(header, e) && !blocked.iter().any(|p| parent.starts_with(p)))
                    .then(|| parent.to_path_buf())
            })
            .collect();
        remove_temporaries(&folders, &prefix);
    };
    let mut blocked = Vec::<PathBuf>::new();
    let created: HashMap<_, _> = entries
        .iter()
        .filter_map(|e| match &e.before {
            Before::Created { id } if e.written.is_none() => {
                Some(((header.root_for(e), e.path.as_str()), *id))
            }
            _ => None,
        })
        .collect();
    // Left by copying when the program ended part way: removed first, as one in a folder
    // this made would keep that folder from being removed.
    cleanup(&blocked);
    for e in entries.iter().rev() {
        let root = header.root_for(e);
        let target = under(header.root_for(e), &e.path);
        if blocked.iter().any(|p| target.starts_with(p)) {
            out.failed.push((
                e.path.clone(),
                tr("folder_sync.err_changed_after").to_string(),
            ));
            continue;
        }
        let at = fault(Point::Rollback, &e.path);
        if let Err(err) = header.check_destination() {
            out.failed
                .push((root.display().to_string(), err.to_string()));
            return out;
        }
        if at == Fault::Crash {
            // The program ended while undoing: the journal stays for the next attempt.
            out.failed.push((e.path.clone(), Crash.to_string()));
            return out;
        }
        let result = if at != Fault::None {
            Err(injected())
        } else if escapes(root, &e.path, &target) {
            Err(std::io::Error::other(trf(
                "folder_sync.err_outside",
                &[("path", e.path.clone())],
            )))
        } else if parents_match(header, e) {
            undo(
                &header.dir,
                root,
                e,
                &target,
                &prefix,
                header.legacy(),
                fault,
            )
        } else if undone_in_removed_folder(header, e, &created) {
            Ok(false)
        } else {
            Err(changed_since_preview())
        };
        match result {
            Ok(true) => out.restored += 1,
            Ok(false) => {}
            Err(err) => {
                if matches!(e.before, Before::Dir { .. }) {
                    blocked.push(target);
                }
                out.failed.push((e.path.clone(), err.to_string()));
                if is_crash(&err) {
                    return out;
                }
            }
        }
    }
    if let Err(e) = header.check_destination() {
        out.failed.push((root.display().to_string(), e.to_string()));
        return out;
    }
    cleanup(&blocked);
    // Last, as putting back the files in a folder changes its time.
    for e in entries {
        let Before::Dir {
            modified: Some(t), ..
        } = e.before
        else {
            continue;
        };
        let target = under(header.root_for(e), &e.path);
        if !blocked.iter().any(|p| target.starts_with(p))
            && parents_match(header, e)
            && owns_directory(&header.dir, e, &target)
        {
            if let Err(err) =
                set_dir_time(&target, t).and_then(|()| note_directory_time(&header.dir, e, &target))
            {
                out.failed.push((e.path.clone(), err.to_string()));
            }
        }
    }
    out
}

/// Removes the files and links named with `prefix`, this plan's temporary files, from
/// `folders`.
fn remove_temporaries(folders: &std::collections::BTreeSet<PathBuf>, prefix: &str) {
    for dir in folders {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for item in rd.flatten() {
            let ours = item
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(prefix));
            if ours {
                if let Ok(kind) = item.file_type() {
                    if kind.is_file() || kind.is_symlink() {
                        let _ = remove_file(&item.path());
                    } else if kind.is_dir()
                        && item
                            .file_name()
                            .to_string_lossy()
                            .strip_prefix(prefix)
                            .is_some_and(|name| name.starts_with("dir-"))
                    {
                        let _ = std::fs::remove_dir(item.path());
                    }
                }
            }
        }
    }
}

/// Removes the journal once everything is put back, else keeps it with its copies.
fn settle(dir: &Path, file: Locked, out: &mut RollbackOutcome) {
    if out.failed.is_empty() {
        match close_journal(dir) {
            Ok(()) => {
                drop(file);
                let _ = std::fs::remove_dir_all(dir);
                out.journal = None;
                return;
            }
            Err(e) => out.failed.push((dir.display().to_string(), e.to_string())),
        }
    }
    out.journal = Some(dir.to_path_buf());
}

/// Removes the recovery header while the lock is still held.
fn close_journal(dir: &Path) -> std::io::Result<()> {
    std::fs::remove_file(dir.join(HEADER_FILE))?;
    let _ = sync_dir(dir);
    Ok(())
}

fn remove_journal(dir: &Path, file: Locked) -> std::io::Result<()> {
    close_journal(dir)?;
    drop(file);
    std::fs::remove_dir_all(dir)
}

/// Puts back one path; whether it had to be changed.
fn undo(
    dir: &Path,
    root: &Path,
    e: &Entry,
    target: &Path,
    prefix: &str,
    legacy: bool,
    fault: Faults,
) -> std::io::Result<bool> {
    let stamp = Stamp::at(target);
    let now = Precondition::read(target, true);
    let not_ours = || std::io::Error::other(tr("folder_sync.err_changed_after"));
    let published = |path: &Path| {
        e.published.as_ref().is_some_and(|id| {
            ObjectId::at(path)
                .ok()
                .is_some_and(|current| id.identifies(&current))
        })
    };
    // A journal that did not record object identities is still the file it wrote when the
    // contents match. Newer journals also require the recorded identity.
    let still_ours = |path: &Path| legacy || published(path);
    match &e.before {
        Before::Missing => match now.kind {
            Kind::Missing => Ok(false),
            // Only a folder this created; one where a file was copied is someone else's.
            Kind::Dir if legacy && e.written.is_none() => {
                std::fs::remove_dir(target).map(|()| true)
            }
            Kind::File | Kind::Link
                if legacy && now.sha256.is_some() && now.sha256 == e.written =>
            {
                if now.kind == Kind::File && Stamp::at(target) != stamp {
                    return Err(not_ours());
                }
                remove_file(target).map(|()| true)
            }
            _ => Err(not_ours()),
        },
        Before::Created { id } => {
            if now.kind == Kind::Missing {
                return Ok(false);
            }
            if !ObjectId::at(target)
                .ok()
                .is_some_and(|current| id.identifies(&current))
            {
                return Err(not_ours());
            }
            match now.kind {
                Kind::Dir if e.written.is_none() => std::fs::remove_dir(target).map(|()| true),
                Kind::File | Kind::Link if now.sha256.is_some() && now.sha256 == e.written => {
                    if Stamp::at(target) != stamp {
                        return Err(not_ours());
                    }
                    remove_file(target).map(|()| true)
                }
                _ => Err(not_ours()),
            }
        }
        Before::Link { target: to, sha256 } => {
            if link_hash(Path::new(to)).as_ref() != Some(sha256) {
                return Err(not_ours());
            }
            match now.kind {
                Kind::Link if now.sha256.as_ref() == Some(sha256) => Ok(false),
                Kind::Missing if legacy || e.written.is_none() => {
                    make_link(Path::new(to), target).map(|()| true)
                }
                Kind::Link
                    if still_ours(target) && now.sha256.is_some() && now.sha256 == e.written =>
                {
                    let written = e.written.clone().unwrap_or_default();
                    // An older journal has no recorded identity. The link just read is the one
                    // replaced, and `replace_link` checks that it is still that link.
                    let id = match e.published {
                        Some(id) => id,
                        None if legacy => ObjectId::at(target)?,
                        None => return Err(not_ours()),
                    };
                    replace_link(Path::new(to), target, &written, id, prefix, |_| Ok(()))
                        .map(|()| true)
                }
                _ => Err(not_ours()),
            }
        }
        Before::Dir {
            original_id,
            mode,
            owner,
            access_xattrs,
            acl,
            windows_dacl,
            ..
        } => match now.kind {
            Kind::Dir if (legacy && original_id.is_none()) || owns_directory(dir, e, target) => {
                Ok(false)
            }
            Kind::Missing => {
                let tmp = stage_dir(target, prefix)?;
                let staged = tmp.path();
                let restore_access = || -> std::io::Result<()> {
                    #[cfg(unix)]
                    if let Some(mode) = *mode {
                        if let Some(owner) = *owner {
                            fsutil::Access::restore_unix(staged, owner, mode)?;
                        } else {
                            use std::os::unix::fs::PermissionsExt;
                            std::fs::set_permissions(
                                staged,
                                std::fs::Permissions::from_mode(mode),
                            )?;
                        }
                    }
                    #[cfg(not(unix))]
                    let _ = (mode, owner);
                    access_xattrs.restore_to_path(staged)?;
                    if let Some(acl) = acl {
                        fsutil::set_mac_acl(staged, acl)?;
                    }
                    #[cfg(windows)]
                    if let Some(acl) = windows_dacl {
                        fsutil::set_windows_dacl(staged, acl)?;
                    }
                    #[cfg(not(windows))]
                    let _ = windows_dacl;
                    Ok(())
                };
                restore_access()?;
                let id = ObjectId::at(staged)?;
                let bytes = serde_json::to_vec(&DirectoryReceipt {
                    original: *original_id,
                    restored: id,
                })
                .map_err(std::io::Error::other)?;
                fsutil::write_atomic_report(&directory_receipt(dir, &e.path), &bytes)
                    .map_err(std::io::Error::other)?;
                sync_dir(dir)?;
                if let Err(e) = hit(fault, Point::RestorePrepared, &e.path) {
                    if is_crash(&e) {
                        let _ = tmp.keep();
                    }
                    return Err(e);
                }
                move_new(staged, target)?;
                Ok(true)
            }
            _ => Err(not_ours()),
        },
        Before::Moved { from, via } => {
            // The folder the journal names, not one worked out from `e.path`: a name with an
            // empty piece (`a//b`) has more '/' than folders, and would lead above it.
            let from_rel = from;
            let from = under(root, from_rel);
            // Read from a file: only a name of the kind this writes, beside the target.
            if escapes(root, from_rel, &from)
                || !via.starts_with(".oxidemerge-move-")
                || via.contains(['/', '\\'])
                || via.contains("..")
            {
                return Err(std::io::Error::other(trf(
                    "folder_sync.err_outside",
                    &[("path", from_rel.clone())],
                )));
            }
            let via = target.with_file_name(via);
            let ours = |p: &Precondition| p.kind == Kind::File && p.sha256 == e.written;
            // Where the move got to: at the new name, at the temporary one, or not started.
            if named_exactly(target) && still_ours(target) && ours(&now) {
                if read_exact(&from, false, &NEVER).kind != Kind::Missing
                    || Stamp::at(target) != stamp
                {
                    return Err(not_ours());
                }
                move_new(target, &via)?;
                move_new(&via, &from).map(|()| true)
            } else if still_ours(&via) && ours(&Precondition::read(&via, true)) {
                if read_exact(&from, false, &NEVER).kind != Kind::Missing {
                    return Err(not_ours());
                }
                move_new(&via, &from).map(|()| true)
            } else if still_ours(&from) && ours(&read_exact(&from, true, &NEVER)) {
                Ok(false)
            } else {
                Err(not_ours())
            }
        }
        Before::File {
            backup,
            sha256,
            acl,
            windows_dacl,
        } => {
            // Read from a file: only a copy of the kind `Journal::keep` makes, in the journal.
            let numbered = backup
                .strip_prefix("files/")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            if !numbered {
                return Err(std::io::Error::other(trf(
                    "folder_sync.err_outside",
                    &[("path", backup.clone())],
                )));
            }
            if now.sha256.as_ref() == Some(sha256) {
                return Ok(false);
            }
            let place = match now.kind {
                Kind::Missing if legacy || e.written.is_none() => Place::New,
                _ if still_ours(target) && now.sha256.is_some() && now.sha256 == e.written => {
                    Place::Over(stamp.ok_or_else(not_ours)?)
                }
                _ => return Err(not_ours()),
            };
            publish(
                &dir.join(backup),
                target,
                sha256,
                place,
                Owner::Source {
                    mac_acl: acl.as_deref(),
                    windows_dacl: windows_dacl.as_deref(),
                },
                prefix,
                &mut |_| Ok(()),
                &|| Ok(()),
                &NEVER,
            )?;
            Ok(true)
        }
    }
}

/// A synchronization that did not finish: the program ended while applying it, or undoing it
/// failed.
#[derive(Clone, Debug)]
pub struct Unfinished {
    pub dir: PathBuf,
    pub roots: [PathBuf; 2],
    pub destination: usize,
    pub two_way: bool,
    /// The changes recorded, some of which may not have been made.
    pub changes: usize,
}

fn read_header(dir: &Path) -> std::io::Result<Header> {
    let mut header: Header = serde_json::from_slice(&std::fs::read(dir.join(HEADER_FILE))?)
        .map_err(std::io::Error::other)?;
    if header.roots.iter().any(|r| !r.is_absolute()) || header.destination > 1 {
        return Err(std::io::Error::other(tr("folder_sync.journal")));
    }
    if (7..=JOURNAL_VERSION).contains(&header.version)
        && !dir
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|n| n.strip_prefix("run-"))
            .is_some_and(|nonce| {
                nonce.len() == 16 && nonce.bytes().all(|c| c.is_ascii_alphanumeric())
            })
    {
        return Err(std::io::Error::other(tr("folder_sync.journal")));
    }
    header.dir = dir.to_path_buf();
    Ok(header)
}

/// Removes a journal the program ended in before it recorded anything, so before it
/// changed anything.
fn remove_if_empty(dir: &Path) {
    let old = std::fs::metadata(dir)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age.as_secs() > 60));
    if !old {
        return;
    }
    let claimed = match claim(dir) {
        Ok(Some(file)) if file.metadata().is_ok_and(|m| m.len() == 0) => Some(file),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        _ => return,
    };
    // Remove only entries a journal creates. A headerless directory can contain
    // diagnostic files or manually saved copies even when its journal is empty.
    let files = dir.join("files");
    if std::fs::remove_dir(&files).is_err() {
        return;
    }
    if claimed.is_some() && std::fs::remove_file(dir.join(JOURNAL_FILE)).is_err() {
        return;
    }
    drop(claimed);
    let _ = std::fs::remove_dir(dir);
}

/// The identity a same-volume rename gave an object already recorded. Appended as its own
/// line so the earlier record stays intact.
#[derive(Serialize, Deserialize)]
struct IdentityConfirm {
    confirm: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    created: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    published: Option<ObjectId>,
}

fn apply_identity_confirm(entries: &mut [Entry], note: IdentityConfirm) -> std::io::Result<()> {
    let invalid =
        || std::io::Error::new(std::io::ErrorKind::InvalidData, tr("folder_sync.journal"));
    let Some(entry) = entries.get_mut(note.confirm) else {
        return Err(invalid());
    };
    match (note.created, note.published) {
        (Some(id), None) => match &mut entry.before {
            Before::Created { id: recorded } => {
                *recorded = id;
                Ok(())
            }
            _ => Err(invalid()),
        },
        (None, Some(id)) => {
            entry.published = Some(id);
            Ok(())
        }
        _ => Err(invalid()),
    }
}

/// The changes recorded in a journal file. A last line cut short by the end of the program is
/// not a change that was made. A later line may name the identity a rename gave an earlier one.
fn read_entries(file: &std::fs::File) -> std::io::Result<Vec<Entry>> {
    use std::io::{Seek, SeekFrom};
    let mut reader = std::io::BufReader::new(file);
    reader.seek(SeekFrom::Start(0))?;
    let mut entries = Vec::new();
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? != 0 {
        if line.last() != Some(&b'\n') {
            break;
        }
        let value: serde_json::Value = serde_json::from_slice(&line)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        if value.get("path").is_none() && value.get("confirm").is_some() {
            let note = serde_json::from_value(value)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            apply_identity_confirm(&mut entries, note)?;
        } else {
            entries.push(
                serde_json::from_value(value)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?,
            );
        }
        line.clear();
    }
    Ok(entries)
}

/// Every journal under `journal_root`, also those in use.
fn journals(journal_root: &Path) -> Vec<Header> {
    let Ok(rd) = std::fs::read_dir(journal_root) else {
        return Vec::new();
    };
    let mut found: Vec<Header> = rd
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|e| match read_header(&e.path()) {
            Ok(h) => Some(h),
            Err(err) => {
                if err.kind() == std::io::ErrorKind::NotFound {
                    remove_if_empty(&e.path());
                }
                None
            }
        })
        .collect();
    found.sort_by_key(|h| h.started);
    found
}

/// Opens and locks the journal file of `dir`; `None` while a synchronization uses it.
fn claim(dir: &Path) -> std::io::Result<Option<Locked>> {
    claim_all(&[dir]).pop().unwrap_or(Ok(None))
}

/// [`claim`]s the journal files of `dirs` together, so the tries for those in use take no
/// longer than for one.
fn claim_all(dirs: &[&Path]) -> Vec<std::io::Result<Option<Locked>>> {
    let open = |dir: &Path| {
        std::fs::OpenOptions::new()
            .read(true)
            .append(true)
            .open(dir.join(JOURNAL_FILE))
    };
    let mut files: Vec<std::io::Result<(std::fs::File, bool)>> =
        dirs.iter().map(|d| open(d).map(|f| (f, false))).collect();
    // A process being started copies every open file until it runs its program, and with it
    // the lock of a synchronization that has just let it go: a few short tries outlast that.
    for tries in 1..=10 {
        let mut waiting = false;
        for f in &mut files {
            let Ok((file, locked)) = f else {
                continue;
            };
            if *locked {
                continue;
            }
            match file.try_lock() {
                Ok(()) => *locked = true,
                Err(std::fs::TryLockError::WouldBlock) => waiting = true,
                Err(std::fs::TryLockError::Error(e)) => *f = Err(e),
            }
        }
        if !waiting {
            break;
        }
        if tries < 10 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    files
        .into_iter()
        .map(|f| f.map(|(file, locked)| locked.then_some(Locked(file))))
        .collect()
}

/// The unfinished synchronizations recorded under `journal_root`, oldest first.
pub fn unfinished(journal_root: &Path) -> Vec<Unfinished> {
    let found = journals(journal_root);
    let dirs: Vec<&Path> = found.iter().map(|h| h.dir.as_path()).collect();
    let files = claim_all(&dirs);
    found
        .into_iter()
        .zip(files)
        .filter_map(|(h, file)| {
            let file = file.ok()??;
            // The header was read before the lock was taken. A synchronization that finishes in
            // between removes its header and only then lets the lock go, so the header is read
            // again now that it is held: without this, one that has just succeeded would be
            // offered for undoing, and undoing it would take back correct work.
            read_header(&h.dir).ok()?;
            Some(Unfinished {
                changes: read_entries(&file).map_or(0, |entries| entries.len()),
                dir: h.dir,
                roots: h.roots,
                destination: h.destination,
                two_way: h.other_id.is_some(),
            })
        })
        .collect()
}

/// What became of a synchronization of `roots` that ended without saying, as when the work
/// failed in a way nothing caught. A journal it left behind holds what it changed, to be undone
/// from there; without one, nothing was started or everything was finished.
pub fn abandoned(journal_root: Option<&Path>, roots: &[PathBuf], why: String) -> SyncOutcome {
    let same = |a: &Path, b: &Path| {
        std::fs::canonicalize(a)
            .ok()
            .is_some_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
    };
    let left = journal_root
        .map(unfinished)
        .unwrap_or_default()
        .into_iter()
        .find(|u| u.roots.iter().any(|j| roots.iter().any(|r| same(j, r))));
    match left {
        Some(u) => SyncOutcome::Stopped {
            reason: Some(why),
            failure: Some(Problem::RecoveryNeeded),
            rollback: RollbackOutcome {
                journal: Some(u.dir),
                ..RollbackOutcome::default()
            },
        },
        None => SyncOutcome::NotApplied(Problem::WriteFailure, vec![why]),
    }
}

/// Undoes an unfinished synchronization from its journal.
pub fn recover(u: &Unfinished) -> RollbackOutcome {
    recover_with(u, &|_, _| Fault::None)
}

fn recover_with(u: &Unfinished, fault: Faults) -> RollbackOutcome {
    let failed = |e: String| RollbackOutcome {
        failed: vec![(u.dir.display().to_string(), e)],
        journal: Some(u.dir.clone()),
        ..RollbackOutcome::default()
    };
    // The lock first, then the header, so a synchronization that finished since this one was
    // listed cannot be undone: it removes its header before letting the lock go, and a journal
    // without a header is not one that did not finish.
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let file = match claim(&u.dir) {
        Ok(Some(f)) => f,
        Ok(None) => return failed(tr("folder_sync.err_in_use").to_string()),
        Err(e) if gone(&e) => return RollbackOutcome::default(),
        Err(e) => return failed(e.to_string()),
    };
    let header = match read_header(&u.dir) {
        Ok(h) if h.version > JOURNAL_VERSION => {
            return failed(tr("folder_sync.err_newer_journal").to_string())
        }
        Ok(h) => h,
        Err(e) if gone(&e) => return RollbackOutcome::default(),
        Err(e) => return failed(e.to_string()),
    };
    let entries = match read_entries(&file) {
        Ok(entries) => entries,
        Err(e) => return failed(e.to_string()),
    };
    let mut out = roll_back(&header, &entries, fault);
    settle(&u.dir, file, &mut out);
    out
}

/// Forgets an unfinished synchronization, leaving the folders as they are now.
pub fn discard(u: &Unfinished) -> std::io::Result<()> {
    match claim(&u.dir) {
        Ok(Some(file)) => remove_journal(&u.dir, file),
        Ok(None) => Err(std::io::Error::other(tr("folder_sync.err_in_use"))),
        // Already gone, which is what this asks for.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Mirrors `roots[0]` to `roots[1]` until the first file is written, then ends as if the
/// program had, leaving its journal under `journal_root`: for tests elsewhere of what finds
/// and undoes such a journal.
#[cfg(test)]
pub(crate) fn mirror_then_crash(roots: &[PathBuf], journal_root: &Path) -> SyncOutcome {
    use crate::core::diff::DiffOptions;
    use crate::core::filter::FileFilter;
    use crate::core::folder::{FolderOptions, Progress, Scanner};
    let items = Scanner {
        roots,
        filter: &FileFilter::parse_mask("*.*"),
        fopts: &FolderOptions::default(),
        dopts: &DiffOptions::default(),
        progress: &Progress::default(),
    }
    .run();
    let policy = SyncPolicy {
        mode: SyncMode::Mirror,
        source: Side::Left,
    };
    let compared_at = SystemTime::now();
    let (root_clocks, root_devs) = probe_compare_roots(roots, [true, true], compared_at);
    let scope = Scope {
        complete: true,
        excluded: false,
        filter: String::new(),
        skip_hidden: false,
        copy_links: false,
        content_checked: true,
        compared_at: Some(compared_at),
        root_clocks,
        root_devs,
    };
    let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
    let plan = plan(&items, roots, policy, scope, &stop).unwrap();
    apply_with(&plan, roots, journal_root, &stop, &done, &|p, _| match p {
        Point::Written => Fault::Crash,
        _ => Fault::None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::DiffOptions;
    use crate::core::filter::FileFilter;
    use crate::core::folder::{FolderOptions, Progress, Scanner};
    use std::collections::BTreeMap;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn scan_with(roots: &[PathBuf], filter: &str) -> Vec<DirItem> {
        Scanner {
            roots,
            filter: &FileFilter::parse_mask(filter),
            fopts: &FolderOptions::default(),
            dopts: &DiffOptions::default(),
            progress: &Progress::default(),
        }
        .run()
    }

    fn scan(roots: &[PathBuf]) -> Vec<DirItem> {
        scan_with(roots, "*.*")
    }

    struct Folders {
        _dirs: Vec<tempfile::TempDir>,
        roots: Vec<PathBuf>,
        journal: PathBuf,
    }

    fn folders() -> Folders {
        let dirs: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let roots = dirs[..2].iter().map(|d| d.path().to_path_buf()).collect();
        let journal = dirs[2].path().join("journal");
        Folders {
            _dirs: dirs,
            roots,
            journal,
        }
    }

    /// Left: a.txt, d/b.txt, same.txt. Right: an older a.txt, same.txt, old.txt, gone/c.txt.
    fn sample() -> Folders {
        let f = folders();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        write(l, "a.txt", "new a\n");
        write(l, "d/b.txt", "b\n");
        write(l, "same.txt", "same\n");
        write(r, "a.txt", "old a\n");
        write(r, "same.txt", "same\n");
        write(r, "old.txt", "old\n");
        write(r, "gone/c.txt", "c\n");
        f
    }

    const MIRROR: SyncPolicy = SyncPolicy {
        mode: SyncMode::Mirror,
        source: Side::Left,
    };
    const UPDATE: SyncPolicy = SyncPolicy {
        mode: SyncMode::Update,
        source: Side::Left,
    };
    const ALL: Scope = Scope {
        complete: true,
        excluded: false,
        filter: String::new(),
        skip_hidden: false,
        copy_links: false,
        content_checked: true,
        compared_at: None,
        root_clocks: [None, None],
        root_devs: [None, None],
    };

    fn make(f: &Folders, policy: SyncPolicy) -> SyncPlan {
        plan(
            &scan(&f.roots),
            &f.roots,
            policy,
            ALL,
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    fn run(f: &Folders, plan: &SyncPlan, faults: Faults) -> SyncOutcome {
        let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        apply_with(plan, &f.roots, &f.journal, &stop, &done, faults)
    }

    #[test]
    fn two_way_sync_reconciles_both_sides_and_recovers_one_transaction() {
        let f = folders();
        let base = tempfile::tempdir().unwrap();
        let (left, right) = (&f.roots[0], &f.roots[1]);
        for (root, rel, data) in [
            (base.path(), "left-edit", "base"),
            (base.path(), "right-edit", "base"),
            (base.path(), "deleted", "base"),
            (base.path(), "delete-conflict", "base"),
            (left.as_path(), "left-edit", "left"),
            (right.as_path(), "left-edit", "base"),
            (left.as_path(), "right-edit", "base"),
            (right.as_path(), "right-edit", "right"),
            (right.as_path(), "deleted", "base"),
            (right.as_path(), "delete-conflict", "edited"),
            (right.as_path(), "new/sub/file", "new"),
        ] {
            write(root, rel, data);
        }
        let make_plan =
            || plan_two_way(&scan(&f.roots), &f.roots, base.path(), ALL, &NEVER).unwrap();
        let plan = make_plan();
        assert_eq!(plan.estimate.replaces, 2);
        assert_eq!(plan.estimate.conflicts, 1);
        assert_eq!(plan.estimate.deletes, 1);
        assert_eq!(plan.estimate.create_dirs, 2);
        assert_eq!(plan.count(Action::Copy), 1);
        assert_eq!(SyncPlan::from_json(&plan.to_json().unwrap()).unwrap(), plan);
        let original = [tree(left), tree(right)];
        let outcome = run(&f, &plan, &|point, path| {
            if point == Point::Written && path == "right-edit" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert_eq!(
            outcome.problem(),
            Some(Problem::RecoveryNeeded),
            "{outcome:?}"
        );
        let pending = unfinished(&f.journal);
        assert_eq!(pending.len(), 1);
        assert!(pending[0].two_way);
        let rolled_back = recover(&pending[0]);
        assert!(rolled_back.failed.is_empty(), "{rolled_back:?}");
        assert_eq!([tree(left), tree(right)], original);

        let plan = make_plan();
        let outcome = run(&f, &plan, &|_, _| Fault::None);
        assert!(
            matches!(outcome, SyncOutcome::Applied { .. }),
            "{outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(right.join("left-edit")).unwrap(),
            "left"
        );
        assert_eq!(
            std::fs::read_to_string(left.join("right-edit")).unwrap(),
            "right"
        );
        assert_eq!(
            std::fs::read_to_string(left.join("new/sub/file")).unwrap(),
            "new"
        );
        assert!(!right.join("deleted").exists());
        assert!(!left.join("delete-conflict").exists());
        assert_eq!(
            std::fs::read_to_string(right.join("delete-conflict")).unwrap(),
            "edited"
        );
        assert_eq!(
            std::fs::read_to_string(base.path().join("deleted")).unwrap(),
            "base"
        );
        assert!(unfinished(&f.journal).is_empty());
    }

    /// Every path under `root` with its contents (folders as `/`) and time.
    fn tree(root: &Path) -> BTreeMap<String, (String, Option<SystemTime>)> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, (String, Option<SystemTime>)>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let md = std::fs::symlink_metadata(&p).unwrap();
                if md.is_dir() {
                    out.insert(rel, ("/".into(), None));
                    walk(root, &p, out);
                } else {
                    let text = std::fs::read_to_string(&p).unwrap_or_default();
                    out.insert(rel, (text, md.modified().ok()));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(root, root, &mut out);
        out
    }

    fn ops(plan: &SyncPlan) -> Vec<(Action, &str)> {
        plan.operations
            .iter()
            .map(|o| (o.action, o.path.as_str()))
            .collect()
    }

    #[test]
    fn mirroring_makes_the_destination_match_and_deletes_last() {
        let f = sample();
        let left = tree(&f.roots[0]);
        let plan = make(&f, MIRROR);
        assert_eq!(
            ops(&plan),
            [
                (Action::CreateDir, "d"),
                (Action::Replace, "a.txt"),
                (Action::Copy, "d/b.txt"),
                (Action::Delete, "old.txt"),
                (Action::Delete, "gone/c.txt"),
                (Action::RemoveDir, "gone"),
            ]
        );
        assert_eq!(plan.estimate.deletes, 3);
        assert_eq!(plan.estimate.bytes, 8);
        let SyncOutcome::Applied { changes, kept } = run(&f, &plan, &|_, _| Fault::None) else {
            panic!("not applied");
        };
        assert_eq!((changes, kept.len()), (6, 0));
        assert_eq!(tree(&f.roots[0]), left);
        let strip = |t: BTreeMap<String, (String, Option<SystemTime>)>| {
            t.into_iter().map(|(k, (v, _))| (k, v)).collect::<Vec<_>>()
        };
        assert_eq!(strip(tree(&f.roots[1])), strip(left.clone()));
        assert_eq!(
            std::fs::metadata(f.roots[1].join("a.txt"))
                .unwrap()
                .modified()
                .ok(),
            left["a.txt"].1
        );
        assert!(unfinished(&f.journal).is_empty());
        assert!(journals(&f.journal).is_empty());
    }

    #[test]
    fn updating_copies_and_replaces_but_never_deletes() {
        let f = sample();
        let plan = make(&f, UPDATE);
        assert_eq!(
            ops(&plan),
            [
                (Action::CreateDir, "d"),
                (Action::Replace, "a.txt"),
                (Action::Copy, "d/b.txt"),
                (Action::Skip, "gone"),
                (Action::Skip, "old.txt"),
            ]
        );
        assert!(matches!(
            run(&f, &plan, &|_, _| Fault::None),
            SyncOutcome::Applied { changes: 3, .. }
        ));
        assert!(f.roots[1].join("old.txt").exists());
        assert!(f.roots[1].join("gone/c.txt").exists());
    }

    #[test]
    fn planning_and_exporting_change_neither_folder() {
        let f = sample();
        let before = (tree(&f.roots[0]), tree(&f.roots[1]));
        let plan = make(&f, MIRROR);
        let json = plan.to_json().unwrap();
        assert_eq!((tree(&f.roots[0]), tree(&f.roots[1])), before);
        assert!(!f.journal.exists());
        for root in &f.roots {
            assert!(!json.contains(root.to_str().unwrap()));
        }
        let back = SyncPlan::from_json(&json).unwrap();
        assert_eq!(back, plan);
        assert_eq!(
            make(&f, MIRROR).id,
            plan.id,
            "the same folders plan the same id"
        );
    }

    #[test]
    fn a_plan_file_altered_or_from_a_newer_version_is_refused() {
        let f = sample();
        let json = make(&f, MIRROR).to_json().unwrap();
        let altered = json.replace("\"old.txt\"", "\"same.txt\"");
        assert_eq!(
            SyncPlan::from_json(&altered).unwrap_err(),
            tr("folder_sync.err_plan_altered")
        );
        let newer = json.replacen("\"version\": 1", "\"version\": 2", 1);
        assert_ne!(newer, json);
        assert!(SyncPlan::from_json(&newer).unwrap_err().contains('2'));
    }

    #[test]
    fn a_file_renamed_in_the_source_shows_as_a_rename_and_is_moved() {
        let f = folders();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        write(l, "docs/new name.txt", "moved\n");
        write(r, "old name.txt", "moved\n");
        // Contents found twice say nothing of which file moved, nor do empty ones.
        write(l, "twin1.txt", "twin\n");
        write(l, "twin2.txt", "twin\n");
        write(r, "twin.txt", "twin\n");
        write(l, "empty-new.txt", "");
        write(r, "empty-old.txt", "");
        let p = make(&f, MIRROR);
        let renamed: Vec<_> = p
            .operations
            .iter()
            .filter_map(|o| Some((o.action, o.path.as_str(), o.renamed.as_deref()?)))
            .collect();
        assert_eq!(
            renamed,
            [
                (Action::Copy, "docs/new name.txt", "old name.txt"),
                (Action::Delete, "old name.txt", "docs/new name.txt"),
            ]
        );
        let e = &p.estimate;
        assert_eq!((e.renames, e.copies, e.deletes), (1, 4, 3));
        assert_eq!(SyncPlan::from_json(&p.to_json().unwrap()).unwrap(), p);
        assert!(matches!(
            run(&f, &p, &|_, _| Fault::None),
            SyncOutcome::Applied { .. }
        ));
        assert!(!r.join("old name.txt").exists());
        assert_eq!(
            std::fs::read_to_string(r.join("docs/new name.txt")).unwrap(),
            "moved\n"
        );
    }

    #[test]
    fn a_renamed_file_with_another_time_is_copied_so_it_gets_the_sources_time() {
        let f = folders();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        write(l, "new.txt", "moved\n");
        write(r, "old.txt", "moved\n");
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(r.join("old.txt"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let p = make(&f, MIRROR);
        assert_eq!(p.estimate.renames, 1);
        let find = |a| p.operations.iter().find(|o| o.action == a).unwrap();
        let (copy, delete) = (find(Action::Copy), find(Action::Delete));
        let (s, d) = (p.policy.source(), p.policy.destination());
        assert!(!moves(copy, delete, &f.roots, s, d));
        assert!(matches!(
            run(&f, &p, &|_, _| Fault::None),
            SyncOutcome::Applied { .. }
        ));
        assert!(!r.join("old.txt").exists());
        let time = |p: PathBuf| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(time(r.join("new.txt")), time(l.join("new.txt")));
    }

    /// The names under `root` that a synchronization leaves only while it runs.
    fn leftovers(root: &Path) -> Vec<String> {
        tree(root)
            .into_keys()
            .filter(|k| k.contains(".oxidemerge-"))
            .collect()
    }

    #[test]
    fn a_renamed_file_is_moved_in_the_destination_rather_than_copied() {
        let f = folders();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        write(l, "new/name.txt", "moved\n");
        write(r, "old.txt", "moved\n");
        let p = make(&f, MIRROR);
        assert_eq!(p.estimate.renames, 1);
        #[cfg(unix)]
        let inode =
            std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(r.join("old.txt")).unwrap());
        // Nothing is kept in the journal for a file that is only moved.
        let kept = std::cell::Cell::new(0);
        let outcome = run(&f, &p, &|point, _| {
            if point == Point::Written {
                kept.set(
                    std::fs::read_dir(&f.journal)
                        .unwrap()
                        .flatten()
                        .filter(|j| j.path().is_dir())
                        .map(|j| std::fs::read_dir(j.path().join("files")).unwrap().count())
                        .sum(),
                );
            }
            Fault::None
        });
        assert!(
            matches!(outcome, SyncOutcome::Applied { changes: 3, .. }),
            "{outcome:?}"
        );
        assert_eq!(kept.get(), 0);
        assert!(!r.join("old.txt").exists());
        assert_eq!(
            std::fs::read_to_string(r.join("new/name.txt")).unwrap(),
            "moved\n"
        );
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::MetadataExt::ino(
                &std::fs::metadata(r.join("new/name.txt")).unwrap()
            ),
            inode
        );
        assert!(leftovers(r).is_empty(), "{:?}", leftovers(r));
        assert!(unfinished(&f.journal).is_empty());
    }

    #[test]
    fn a_rename_that_fails_part_way_or_after_is_moved_back() {
        for (point, path) in [
            (Point::Moving, "b.txt"),
            (Point::Written, "b.txt"),
            (Point::Before, "x.txt"),
        ] {
            let f = folders();
            let (l, r) = (&f.roots[0], &f.roots[1]);
            write(l, "b.txt", "same\n");
            write(l, "x.txt", "new\n");
            write(r, "a.txt", "same\n");
            let before = tree(r);
            let p = make(&f, MIRROR);
            let outcome = run(&f, &p, &|at, at_path| {
                if at == point && at_path == path {
                    Fault::Fail
                } else {
                    Fault::None
                }
            });
            let SyncOutcome::Stopped { rollback, .. } = outcome else {
                panic!("not stopped at {point:?}");
            };
            assert!(rollback.complete(), "{point:?}: {rollback:?}");
            assert_eq!(tree(r), before, "{point:?}");
            assert!(unfinished(&f.journal).is_empty());
        }
    }

    #[test]
    fn a_staged_replacement_refuses_a_different_file_with_the_same_time_and_bytes() {
        let f = folders();
        write(&f.roots[0], "x.txt", "new");
        write(&f.roots[1], "x.txt", "old");
        let plan = make(&f, MIRROR);
        let target = f.roots[1].join("x.txt");
        let another = f.roots[1].join("replacement.tmp");
        std::fs::write(&another, "old").unwrap();
        let modified = std::fs::metadata(&target).unwrap().modified().unwrap();
        std::fs::File::options()
            .write(true)
            .open(&another)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let id = ObjectId::at(&another).unwrap();
        let outcome = run(&f, &plan, &|point, name| {
            if point == Point::Staged && name == "x.txt" {
                std::fs::rename(&another, &target).unwrap();
            }
            Fault::None
        });
        assert!(
            matches!(outcome, SyncOutcome::Stopped { .. }),
            "{outcome:?}"
        );
        assert_eq!(ObjectId::at(&target).unwrap(), id);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
    }

    #[cfg(unix)]
    #[test]
    fn sync_refuses_a_parent_redirected_to_another_folder_inside_the_root() {
        let f = folders();
        write(&f.roots[0], "nested/x.txt", "new");
        write(&f.roots[1], "nested/x.txt", "old");
        let plan = make(&f, MIRROR);
        let parent = f.roots[1].join("nested");
        let other = f.roots[1].join("other");
        std::fs::rename(&parent, &other).unwrap();
        std::os::unix::fs::symlink(&other, &parent).unwrap();
        let outcome = run(&f, &plan, &|_, _| Fault::None);
        assert!(
            matches!(outcome, SyncOutcome::NotApplied(Problem::Unsupported, _)),
            "{outcome:?}"
        );
        assert_eq!(std::fs::read_to_string(other.join("x.txt")).unwrap(), "old");
    }

    #[test]
    fn rollback_keeps_a_same_content_file_published_by_someone_else() {
        for renamed in [false, true] {
            let f = folders();
            write(&f.roots[0], "new.txt", "new contents");
            if renamed {
                write(&f.roots[1], "old.txt", "new contents");
            } else {
                write(&f.roots[1], "new.txt", "old contents");
            }
            write(&f.roots[0], "later.txt", "later");
            let plan = make(&f, MIRROR);
            let new = f.roots[1].join("new.txt");
            let other = f.roots[1].join("other-writer.tmp");
            std::fs::write(&other, "new contents").unwrap();
            let other_id = ObjectId::at(&other).unwrap();
            let result = run(&f, &plan, &|point, name| {
                if point == Point::Written && name == "new.txt" {
                    std::fs::rename(&other, &new).unwrap();
                    Fault::None
                } else {
                    Fault::None
                }
            });
            let SyncOutcome::Stopped { rollback, .. } = result else {
                panic!("did not stop: {result:?}");
            };
            assert!(rollback.failed.iter().any(|(p, _)| p == "new.txt"));
            assert!(ObjectId::at(&new).ok() == Some(other_id));
            assert_eq!(std::fs::read_to_string(&new).unwrap(), "new contents");
            assert!(!f.roots[1].join("old.txt").exists());
        }
    }

    #[test]
    fn registration_refuses_roots_nested_inside_an_active_sync() {
        let f = folders();
        let plan = make(&f, MIRROR);
        std::fs::create_dir(&f.journal).unwrap();
        let _running = register_journal(&f.journal, &plan, &f.roots).unwrap();

        let nested = f.roots[1].join("nested");
        std::fs::create_dir(&nested).unwrap();
        let other = tempfile::tempdir().unwrap();
        let roots = [other.path().to_path_buf(), nested];
        assert!(matches!(
            register_journal(&f.journal, &plan, &roots),
            Err(SyncOutcome::NotApplied(Problem::RecoveryNeeded, _))
        ));
        assert_eq!(journals(&f.journal).len(), 1);
    }

    #[test]
    fn sync_does_not_report_success_when_its_recovery_header_cannot_be_removed() {
        let f = folders();
        write(&f.roots[0], "new.txt", "new");
        let result = run(&f, &make(&f, MIRROR), &|point, _| {
            if point == Point::Verified {
                let journal = f
                    .journal
                    .read_dir()
                    .unwrap()
                    .flatten()
                    .find(|entry| entry.path().is_dir())
                    .unwrap()
                    .path();
                let header = journal.join(HEADER_FILE);
                std::fs::rename(&header, journal.join("saved-header.json")).unwrap();
                std::fs::create_dir(&header).unwrap();
            }
            Fault::None
        });
        let SyncOutcome::Stopped { rollback, .. } = result else {
            panic!("expected sync to stop: {result:?}");
        };
        assert!(!f.roots[1].join("new.txt").exists());
        assert!(rollback.journal.is_some());
    }

    #[test]
    fn recovery_refuses_a_different_folder_at_the_original_path() {
        let f = folders();
        let destination = &f.roots[1];
        write(destination, "old.txt", "original");
        let plan = make(&f, MIRROR);
        let result = run(&f, &plan, &|point, name| {
            if point == Point::Written && name == "old.txt" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(result, SyncOutcome::Stopped { .. }));
        let original = destination.with_extension("original");
        std::fs::rename(destination, &original).unwrap();
        std::fs::create_dir(destination).unwrap();
        let pending = unfinished(&f.journal);
        let refused = recover(&pending[0]);
        assert!(!refused.complete());
        assert!(!destination.join("old.txt").exists());
        assert!(pending[0].dir.exists());

        std::fs::remove_dir(destination).unwrap();
        std::fs::rename(original, destination).unwrap();
        let restored = recover(&pending[0]);
        assert!(restored.complete(), "{:?}", restored.failed);
        assert_eq!(
            std::fs::read_to_string(destination.join("old.txt")).unwrap(),
            "original"
        );
    }

    #[test]
    fn a_rename_the_program_ended_in_is_undone_on_recovery() {
        let f = folders();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        write(l, "b.txt", "same\n");
        write(r, "a.txt", "same\n");
        let before = tree(r);
        let p = make(&f, MIRROR);
        let outcome = run(&f, &p, &|at, _| {
            if at == Point::Moving {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        // The file is at its temporary name, which only the journal knows.
        assert!(!r.join("a.txt").exists() && !r.join("b.txt").exists());
        assert_eq!(leftovers(r).len(), 1);
        let left = unfinished(&f.journal);
        assert_eq!(left.len(), 1);
        assert!(recover(&left[0]).complete());
        assert_eq!(tree(r), before);
    }

    #[test]
    fn a_journal_naming_a_place_outside_the_folder_is_not_followed() {
        let f = folders();
        let r = &f.roots[1];
        write(r, "b.txt", "x");
        let header = Header {
            version: JOURNAL_VERSION,
            plan: "0".repeat(64),
            roots: [f.roots[0].clone(), r.clone()],
            destination: 1,
            destination_id: Some(RootId::at(r).unwrap()),
            other_id: None,
            started: 0,
            dir: f.journal.clone(),
        };
        let entry = |from: &str, via: &str| Entry {
            path: "b.txt".into(),
            side: None,
            before: Before::Moved {
                from: from.into(),
                via: via.into(),
            },
            written: None,
            published: None,
            parents: Vec::new(),
            move_parents: Vec::new(),
        };
        for e in [
            entry("../outside.txt", ".oxidemerge-move-1"),
            entry("a.txt", "../x"),
        ] {
            let out = roll_back(&header, &[e], &|_, _| Fault::None);
            assert_eq!(out.failed.len(), 1);
        }
        assert_eq!(std::fs::read_to_string(r.join("b.txt")).unwrap(), "x");
    }

    /// Whether names that differ in case reach the same entry under `dir`.
    fn ignores_case(dir: &Path) -> bool {
        write(dir, "probe.txt", "");
        let same = dir.join("PROBE.TXT").exists();
        std::fs::remove_file(dir.join("probe.txt")).unwrap();
        same
    }

    #[test]
    fn a_rename_only_in_case_is_made_even_where_case_is_ignored() {
        let f = folders();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        write(l, "README.md", "readme\n");
        write(r, "readme.md", "readme\n");
        let p = make(&f, MIRROR);
        let renamed: Vec<_> = p
            .operations
            .iter()
            .filter_map(|o| Some((o.action, o.path.as_str(), o.renamed.as_deref()?)))
            .collect();
        assert_eq!(
            renamed,
            [
                (Action::Copy, "README.md", "readme.md"),
                (Action::Delete, "readme.md", "README.md"),
            ],
            "{:?}",
            ops(&p)
        );
        assert_eq!(p.operations.len(), 2, "{:?}", ops(&p));
        assert_eq!(p.estimate.deletes, 1);
        // Undone when it fails after the move.
        let outcome = run(&f, &p, &|at, _| {
            if at == Point::Written {
                Fault::Fail
            } else {
                Fault::None
            }
        });
        assert!(matches!(&outcome, SyncOutcome::Stopped { rollback, .. } if rollback.complete()));
        let names = |root: &Path| -> Vec<String> {
            std::fs::read_dir(root)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        };
        assert_eq!(names(r), ["readme.md"]);
        assert!(matches!(
            run(&f, &make(&f, MIRROR), &|_, _| Fault::None),
            SyncOutcome::Applied { .. }
        ));
        assert_eq!(names(r), ["README.md"]);
        assert_eq!(
            std::fs::read_to_string(r.join("README.md")).unwrap(),
            "readme\n"
        );
    }

    /// Where case counts, a destination with both spellings has two files: the one the source
    /// does not have is deleted, not taken for a clash.
    #[test]
    fn a_destination_keeping_case_apart_deletes_the_other_spelling() {
        let f = folders();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        if ignores_case(r) {
            return;
        }
        write(l, "readme", "same\n");
        write(r, "readme", "same\n");
        write(r, "README", "old\n");
        let p = make(&f, MIRROR);
        assert_eq!(ops(&p), [(Action::Delete, "README")]);
    }

    #[test]
    fn a_rename_only_in_unicode_form_is_made_too() {
        let f = folders();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        let (composed, decomposed) = ("caf\u{e9}.txt", "cafe\u{301}.txt");
        write(l, composed, "menu\n");
        write(r, decomposed, "menu\n");
        let p = make(&f, MIRROR);
        assert_eq!(p.estimate.renames, 1, "{:?}", ops(&p));
        assert!(matches!(
            run(&f, &p, &|_, _| Fault::None),
            SyncOutcome::Applied { .. }
        ));
        let names: Vec<String> = std::fs::read_dir(r)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, [composed]);
    }

    #[test]
    fn a_rename_only_in_case_with_new_contents_is_left_alone() {
        let f = folders();
        write(&f.roots[0], "Notes.txt", "new\n");
        write(&f.roots[1], "notes.txt", "old\n");
        let p = make(&f, MIRROR);
        if ignores_case(&f.roots[1]) {
            assert!(
                p.operations
                    .iter()
                    .all(|o| o.action == Action::Conflict && o.reason == Reason::NameClash),
                "{:?}",
                ops(&p)
            );
        } else {
            // Two names to a file system that keeps case apart.
            assert_eq!(
                ops(&p),
                [(Action::Copy, "Notes.txt"), (Action::Delete, "notes.txt")]
            );
        }
    }

    #[test]
    fn the_sample_folders_plan_every_kind_of_change() {
        let f = folders();
        for (root, side) in f.roots.iter().zip(["source", "destination"]) {
            crate::core::folder::copy_recursive(&Path::new("samples/sync").join(side), root)
                .unwrap();
        }
        let p = make(&f, MIRROR);
        assert_eq!(
            ops(&p),
            [
                (Action::CreateDir, "reports"),
                (Action::Replace, "README.txt"),
                (Action::Copy, "new.txt"),
                (Action::Copy, "reports/2026-q3.txt"),
                (Action::Delete, "q3-report.txt"),
                (Action::Delete, "obsolete.txt"),
            ]
        );
        assert_eq!(p.operations[3].renamed.as_deref(), Some("q3-report.txt"));
    }

    #[test]
    fn a_plan_records_its_filter_and_is_applied_only_to_its_folders() {
        let f = sample();
        let p = make(&f, MIRROR);
        assert!(!p.folders.is_empty());
        let json = p.to_json().unwrap();
        for root in &f.roots {
            assert!(!json.contains(root.to_str().unwrap()));
        }
        let filtered = plan(
            &scan(&f.roots),
            &f.roots,
            MIRROR,
            Scope {
                filter: "*.txt".into(),
                ..ALL
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(filtered.filter, "*.txt");
        assert_ne!(filtered.id, p.id);
        assert!(!p.agrees_with(&filtered));
        let elsewhere = sample();
        let before = tree(&elsewhere.roots[1]);
        let SyncOutcome::NotApplied(_, errors) = run(&elsewhere, &p, &|_, _| Fault::None) else {
            panic!("applied to other folders");
        };
        assert_eq!(errors, [tr("folder_sync.err_other_folders")]);
        assert_eq!(tree(&elsewhere.roots[1]), before);
        // A plan without the folders it was made for is applied to none.
        let mut bare = p.clone();
        bare.folders.clear();
        bare.id = bare.identity();
        let json = bare.to_json().unwrap();
        assert!(!json.contains("\"folders\""));
        assert_eq!(SyncPlan::from_json(&json).unwrap(), bare);
        let SyncOutcome::NotApplied(_, errors) = run(&f, &bare, &|_, _| Fault::None) else {
            panic!("applied without its folders");
        };
        assert_eq!(errors, [tr("folder_sync.err_other_folders")]);
    }

    #[test]
    fn a_plan_for_folders_on_a_server_applies_to_a_new_copy_of_them() {
        let names = [
            "sftp://ann@example.com/srv/src",
            "sftp://ann@example.com/srv/dst",
        ];
        let named = |f: &Folders, which: &[usize]| {
            for &i in which {
                name_folder(&f.roots[i], names[i]);
            }
        };
        let f = sample();
        named(&f, &[0, 1]);
        let p = make(&f, MIRROR);
        let half = sample();
        named(&half, &[1]);
        let SyncOutcome::NotApplied(_, errors) = run(&half, &p, &|_, _| Fault::None) else {
            panic!("applied to a folder of another name");
        };
        assert_eq!(errors, [tr("folder_sync.err_other_folders")]);
        let copy = sample();
        named(&copy, &[0, 1]);
        assert!(matches!(
            run(&copy, &p, &|_, _| Fault::None),
            SyncOutcome::Applied { .. }
        ));
        let dst = &copy.roots[1];
        assert_eq!(
            std::fs::read_to_string(dst.join("a.txt")).unwrap(),
            "new a\n"
        );
        assert!(!dst.join("old.txt").exists());
    }

    #[test]
    fn a_destination_edited_after_the_preview_with_its_time_restored_is_refused() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let a = f.roots[1].join("a.txt");
        let time = std::fs::metadata(&a).unwrap().modified().unwrap();
        std::fs::write(&a, "OLD A\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&a)
            .unwrap()
            .set_modified(time)
            .unwrap();
        let before = (tree(&f.roots[0]), tree(&f.roots[1]));
        let SyncOutcome::NotApplied(_, errors) = run(&f, &plan, &|_, _| Fault::None) else {
            panic!("applied a stale plan");
        };
        assert_eq!(
            errors,
            [trf("folder_sync.err_stale", &[("path", "a.txt".into())])]
        );
        assert_eq!((tree(&f.roots[0]), tree(&f.roots[1])), before);
        assert!(unfinished(&f.journal).is_empty());
    }

    #[test]
    fn a_source_file_changed_after_the_preview_is_refused() {
        let f = sample();
        let plan = make(&f, MIRROR);
        write(&f.roots[0], "d/b.txt", "B\n");
        assert!(matches!(
            run(&f, &plan, &|_, _| Fault::None),
            SyncOutcome::NotApplied(_, _)
        ));
        assert!(!f.roots[1].join("d").exists());
    }

    #[test]
    fn a_failure_part_way_undoes_every_change_in_reverse() {
        for (point, at) in [
            (Point::Before, "old.txt"),
            (Point::Written, "a.txt"),
            (Point::Before, "gone"),
        ] {
            let f = sample();
            let before = (tree(&f.roots[0]), tree(&f.roots[1]));
            let plan = make(&f, MIRROR);
            let outcome = run(&f, &plan, &|p, path| {
                if p == point && path == at {
                    Fault::Fail
                } else {
                    Fault::None
                }
            });
            let SyncOutcome::Stopped {
                reason: Some(reason),
                rollback,
                ..
            } = outcome
            else {
                panic!("not stopped at {at}");
            };
            assert!(reason.starts_with(at), "{reason}");
            assert!(rollback.complete(), "{:?}", rollback.failed);
            assert_eq!((tree(&f.roots[0]), tree(&f.roots[1])), before, "at {at}");
            assert!(unfinished(&f.journal).is_empty());
        }
    }

    #[test]
    fn too_little_free_space_changes_nothing() {
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        FREE_SPACE.with(|s| s.set(Some(3)));
        let outcome = run(&f, &plan, &|_, _| Fault::None);
        FREE_SPACE.with(|s| s.set(None));
        assert_eq!(outcome.problem(), Some(Problem::WriteFailure));
        let SyncOutcome::NotApplied(_, errors) = outcome else {
            panic!("applied without room");
        };
        assert!(errors[0].contains("MiB"), "{errors:?}");
        assert_eq!(tree(&f.roots[1]), before);
        assert!(unfinished(&f.journal).is_empty());
        FREE_SPACE.with(|s| s.set(Some(1 << 30)));
        let outcome = run(&f, &plan, &|_, _| Fault::None);
        FREE_SPACE.with(|s| s.set(None));
        assert!(matches!(outcome, SyncOutcome::Applied { .. }));
    }

    /// A file the journal keeps a copy of is replaced or deleted straight after, so on one file
    /// system only the largest of them is there twice at once.
    #[test]
    fn the_space_needed_on_one_file_system_counts_only_the_largest_kept_file_twice() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let destination = &f.roots[plan.policy.destination()];
        std::fs::create_dir_all(&f.journal).unwrap();
        assert!(same_volume(destination, &f.journal));
        let changes = || {
            plan.operations
                .iter()
                .filter(|o| o.action.changes() && o.renamed.is_none())
        };
        let written: u64 = changes()
            .filter(|o| matches!(o.action, Action::Copy | Action::Replace))
            .map(|o| o.bytes)
            .sum();
        let kept: Vec<u64> = changes()
            .filter(|o| matches!(o.action, Action::Replace | Action::Delete))
            .filter_map(|o| o.destination.size)
            .collect();
        assert!(kept.len() > 1, "{kept:?}");
        let need = written + kept.iter().max().unwrap();
        FREE_SPACE.with(|s| s.set(Some(need)));
        let fits = check_space(&plan, &f.roots, &f.journal);
        FREE_SPACE.with(|s| s.set(Some(need - 1)));
        let short = check_space(&plan, &f.roots, &f.journal);
        FREE_SPACE.with(|s| s.set(None));
        assert!(fits.is_ok(), "{fits:?}");
        assert!(short.is_err());
    }

    /// When the work ends without saying how, as when it fails in a way nothing catches, the
    /// journal it left says whether anything is to be undone.
    #[test]
    fn a_synchronization_that_ended_without_an_outcome_is_reported_from_its_journal() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let why = || "failed".to_string();
        let outcome = abandoned(Some(&f.journal), &f.roots, why());
        assert!(
            matches!(outcome, SyncOutcome::NotApplied(..)),
            "{outcome:?}"
        );
        run(&f, &plan, &|p, path| {
            if p == Point::Written && path == "a.txt" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        let outcome = abandoned(Some(&f.journal), &f.roots, why());
        assert_eq!(outcome.problem(), Some(Problem::RecoveryNeeded));
        let SyncOutcome::Stopped { rollback, .. } = outcome else {
            panic!("not reported as needing recovery");
        };
        assert_eq!(
            rollback.journal,
            Some(unfinished(&f.journal)[0].dir.clone())
        );
    }

    #[test]
    fn a_file_system_filling_up_part_way_is_undone() {
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|p, path| {
            if p == Point::Before && path == "old.txt" {
                Fault::Full
            } else {
                Fault::None
            }
        });
        assert_eq!(outcome.problem(), Some(Problem::WriteFailure));
        let SyncOutcome::Stopped {
            reason: Some(reason),
            rollback,
            ..
        } = outcome
        else {
            panic!("not stopped");
        };
        assert!(reason.starts_with("old.txt"), "{reason}");
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(tree(&f.roots[1]), before);
    }

    #[test]
    fn stopping_undoes_what_was_done() {
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        let outcome = apply_with(&plan, &f.roots, &f.journal, &stop, &done, &|p, path| {
            if p == Point::Written && path == "d/b.txt" {
                stop.store(true, Ordering::Relaxed);
            }
            Fault::None
        });
        let SyncOutcome::Stopped {
            reason: None,
            rollback,
            ..
        } = outcome
        else {
            panic!("not stopped");
        };
        assert_eq!(rollback.restored, 3);
        assert_eq!(tree(&f.roots[1]), before);
    }

    #[test]
    fn a_failed_publish_cannot_undo_another_writers_file_or_directory() {
        for competing_dir in [true, false] {
            let f = folders();
            let name = if competing_dir { "empty" } else { "new.txt" };
            let destination = f.roots[1].join(name);
            if competing_dir {
                std::fs::create_dir(f.roots[0].join(name)).unwrap();
            } else {
                write(&f.roots[0], name, "identical");
            }
            let plan = make(&f, MIRROR);
            let outcome = run(&f, &plan, &|p, path| {
                if p == Point::Recorded && path == name {
                    if competing_dir {
                        std::fs::create_dir(&destination).unwrap();
                    } else {
                        std::fs::write(&destination, "identical").unwrap();
                    }
                }
                Fault::None
            });
            let SyncOutcome::Stopped { rollback, .. } = outcome else {
                panic!("expected publish to stop: {outcome:?}");
            };
            assert_eq!(rollback.restored, 0);
            assert_eq!(rollback.failed[0].0, name);
            if competing_dir {
                assert!(destination.is_dir());
            } else {
                assert_eq!(std::fs::read_to_string(destination).unwrap(), "identical");
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_successful_sync_preserves_the_destination_acl() {
        let f = folders();
        write(&f.roots[0], "x.txt", "new");
        write(&f.roots[1], "x.txt", "old");
        let dst = f.roots[1].join("x.txt");
        assert!(std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone deny write"])
            .arg(&dst)
            .status()
            .unwrap()
            .success());
        let acl = |p: &Path| fsutil::mac_acl(&std::fs::File::open(p).unwrap()).unwrap();
        let before = acl(&dst);
        let result = run(&f, &make(&f, MIRROR), &|_, _| Fault::None);
        assert!(matches!(result, SyncOutcome::Applied { .. }), "{result:?}");
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "new");
        assert_eq!(acl(&dst), before);
    }

    #[cfg(windows)]
    #[test]
    fn recovering_a_removed_directory_restores_its_windows_dacl() {
        let f = folders();
        let removed = f.roots[1].join("old");
        std::fs::create_dir(&removed).unwrap();
        for args in [
            &["/inheritance:d"][..],
            &["/grant", "*S-1-5-32-545:(R)"][..],
        ] {
            assert!(std::process::Command::new("icacls")
                .arg(&removed)
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        let before = fsutil::windows_dacl(&removed).unwrap().unwrap();
        let outcome = run(&f, &make(&f, MIRROR), &|point, name| {
            if point == Point::Written && name == "old" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        assert!(!removed.exists());
        let pending = unfinished(&f.journal);
        let rollback = recover(&pending[0]);
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(
            fsutil::windows_dacl(&removed).unwrap().as_deref(),
            Some(before.as_str())
        );
    }

    #[cfg(windows)]
    #[test]
    fn sync_protects_a_replacement_before_publishing_it() {
        let f = folders();
        write(&f.roots[0], "target.txt", "new");
        write(&f.roots[1], "target.txt", "old");
        let target = f.roots[1].join("target.txt");
        assert!(std::process::Command::new("icacls")
            .arg(&target)
            .args(["/inheritance:d"])
            .status()
            .unwrap()
            .success());
        let dacl = fsutil::windows_dacl(&target).unwrap().unwrap();
        let checked = std::cell::Cell::new(false);
        let result = run(&f, &make(&f, MIRROR), &|point, name| {
            if point == Point::Staged && name == "target.txt" {
                let tmp = std::fs::read_dir(&f.roots[1])
                    .unwrap()
                    .flatten()
                    .find(|e| {
                        e.file_name()
                            .to_string_lossy()
                            .starts_with(".oxidemerge-sync-")
                    })
                    .unwrap()
                    .path();
                assert_eq!(
                    fsutil::windows_dacl(&tmp).unwrap().as_deref(),
                    Some(dacl.as_str())
                );
                checked.set(true);
            }
            Fault::None
        });
        assert!(matches!(result, SyncOutcome::Applied { .. }), "{result:?}");
        assert!(checked.get());
    }

    #[cfg(windows)]
    #[test]
    fn recovering_a_deleted_file_restores_its_windows_dacl() {
        let f = folders();
        write(&f.roots[1], "old.txt", "old");
        let dst = f.roots[1].join("old.txt");
        for args in [
            &["/inheritance:d"][..],
            &["/grant", "*S-1-5-32-545:(R)"][..],
        ] {
            assert!(std::process::Command::new("icacls")
                .arg(&dst)
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        let before = fsutil::windows_dacl(&dst).unwrap().unwrap();
        let result = run(&f, &make(&f, MIRROR), &|point, path| {
            if point == Point::Written && path == "old.txt" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(result, SyncOutcome::Stopped { .. }), "{result:?}");
        assert!(!dst.exists());
        let pending = unfinished(&f.journal);
        let rollback = recover(&pending[0]);
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "old");
        assert_eq!(
            fsutil::windows_dacl(&dst).unwrap().as_deref(),
            Some(before.as_str())
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn undoing_puts_back_the_access_control_list_of_a_file_replaced() {
        let f = folders();
        write(&f.roots[0], "x.txt", "new\n");
        write(&f.roots[1], "x.txt", "old\n");
        // A step after it, which stopping keeps from being made.
        write(&f.roots[0], "z.txt", "z\n");
        let right = f.roots[1].join("x.txt");
        let ok = std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"])
            .arg(&right)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let plan = make(&f, MIRROR);
        let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        let outcome = apply_with(&plan, &f.roots, &f.journal, &stop, &done, &|p, path| {
            if p == Point::Written && path == "x.txt" {
                stop.store(true, Ordering::Relaxed);
            }
            Fault::None
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        assert_eq!(std::fs::read_to_string(&right).unwrap(), "old\n");
        let acl = fsutil::mac_acl(&std::fs::File::open(&right).unwrap()).unwrap_or_default();
        assert!(acl.contains("allow") && acl.contains("read"), "{acl:?}");
    }

    /// A file synchronized over another keeps that one's group, a new one has this user's
    /// and does not run as a group it lacks, and undoing gives a file back its group.
    #[cfg(unix)]
    #[test]
    fn synchronized_files_keep_the_group_of_where_they_go() {
        use std::os::unix::fs::{chown, MetadataExt, PermissionsExt};
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        let gid = |p: &Path| std::fs::metadata(p).unwrap().gid();
        let set = |p: &Path, group: u32, mode: u32| {
            chown(p, None, Some(group)).unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let f = folders();
        write(&f.roots[0], "x.txt", "new\n");
        write(&f.roots[1], "x.txt", "old\n");
        write(&f.roots[0], "added.txt", "a\n");
        let (left, right) = (f.roots[0].join("x.txt"), f.roots[1].join("x.txt"));
        let mine = gid(&right);
        let Some(other) = fsutil::tests::other_group(mine) else {
            eprintln!("skipped: this user is in no group but the file's");
            return;
        };
        set(&right, other, 0o640);
        set(&left, mine, 0o644);
        set(&f.roots[0].join("added.txt"), other, 0o2755);
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|_, _| Fault::None);
        assert!(matches!(outcome, SyncOutcome::Applied { .. }));
        assert_eq!(std::fs::read_to_string(&right).unwrap(), "new\n");
        assert_eq!((gid(&right), mode(&right)), (other, 0o644));
        let added = f.roots[1].join("added.txt");
        assert_eq!((gid(&added), mode(&added)), (mine, 0o755));

        // Stopped after the file was replaced: undoing gives it back as it was.
        write(&f.roots[0], "x.txt", "newer\n");
        write(&f.roots[0], "z.txt", "z\n");
        set(&right, other, 0o2640);
        let before = (gid(&right), mode(&right));
        let plan = make(&f, MIRROR);
        let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        let outcome = apply_with(&plan, &f.roots, &f.journal, &stop, &done, &|p, path| {
            if p == Point::Written && path == "x.txt" {
                stop.store(true, Ordering::Relaxed);
            }
            Fault::None
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        assert_eq!(std::fs::read_to_string(&right).unwrap(), "new\n");
        assert_eq!((gid(&right), mode(&right)), before);
    }

    #[test]
    fn undo_reads_back_only_from_copies_in_the_journal() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        std::fs::create_dir_all(journal.join("files")).unwrap();
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, "secret\n").unwrap();
        let sha256 = Precondition::read(&outside, true).sha256.unwrap();
        let target = dir.path().join("target.txt");
        for backup in [
            "../outside.txt",
            "files/../../outside.txt",
            "files/",
            "files/1a",
        ] {
            let e = Entry {
                path: "target.txt".into(),
                side: None,
                before: Before::File {
                    backup: backup.into(),
                    sha256: sha256.clone(),
                    acl: None,
                    windows_dacl: None,
                },
                written: None,
                published: None,
                parents: Vec::new(),
                move_parents: Vec::new(),
            };
            assert!(
                undo(&journal, dir.path(), &e, &target, ".t", false, &|_, _| {
                    Fault::None
                })
                .is_err(),
                "{backup}"
            );
            assert!(!target.exists(), "{backup}");
        }
    }

    #[test]
    fn a_synchronization_cut_short_is_found_and_undone_later() {
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|p, path| {
            if p == Point::Written && path == "old.txt" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        assert!(!f.roots[1].join("old.txt").exists());
        let pending = unfinished(&f.journal);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].roots[1], f.roots[1]);
        assert_eq!(pending[0].changes, 4);
        // No other synchronization of these folders until it is dealt with.
        let SyncOutcome::NotApplied(_, errors) = run(&f, &make(&f, UPDATE), &|_, _| Fault::None)
        else {
            panic!("applied over an unfinished synchronization");
        };
        assert_eq!(errors, [tr("folder_sync.err_unfinished")]);
        let rollback = recover(&pending[0]);
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(tree(&f.roots[1]), before);
        assert!(unfinished(&f.journal).is_empty());
    }

    #[test]
    fn recovery_keeps_the_backups_if_a_complete_record_is_invalid() {
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|p, path| {
            if p == Point::Written && path == "old.txt" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        let pending = unfinished(&f.journal).pop().unwrap();
        let path = pending.dir.join(JOURNAL_FILE);
        let intact = std::fs::read(&path).unwrap();
        let mut bad = b"invalid record\n".to_vec();
        bad.extend(&intact);
        std::fs::write(&path, bad).unwrap();
        let rollback = recover(&pending);
        assert!(!rollback.complete());
        assert_eq!(rollback.journal.as_ref(), Some(&pending.dir));
        assert!(!f.roots[1].join("old.txt").exists());
        assert!(pending
            .dir
            .join("files")
            .read_dir()
            .unwrap()
            .next()
            .is_some());

        let mut torn = intact;
        torn.extend(b"{\"path\":");
        std::fs::write(&path, torn).unwrap();
        let rollback = recover(&pending);
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(tree(&f.roots[1]), before);
    }

    /// A window looking for synchronizations to undo must never find one that is running:
    /// offering it would let someone put back what has just been correctly copied. Looked for
    /// from another thread throughout, since the journal is made, written and removed in steps.
    #[test]
    fn a_synchronization_under_way_is_never_offered_for_recovery() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let watching = AtomicBool::new(true);
        let found = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while watching.load(Ordering::Relaxed) {
                    for u in unfinished(&f.journal) {
                        found.lock().unwrap().push((u.dir.clone(), u.changes));
                    }
                }
            });
            let outcome = run(&f, &plan, &|_, _| Fault::None);
            watching.store(false, Ordering::Relaxed);
            assert!(
                matches!(outcome, SyncOutcome::Applied { .. }),
                "{outcome:?}"
            );
        });
        let offered = found.into_inner().unwrap();
        assert!(offered.is_empty(), "offered while it ran: {offered:?}");
        assert!(unfinished(&f.journal).is_empty());
    }

    #[test]
    fn a_synchronization_still_running_is_not_offered_for_recovery() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let seen = std::cell::Cell::new(None);
        let outcome = run(&f, &plan, &|p, path| {
            if p == Point::Written && path == "a.txt" {
                seen.set(Some((
                    unfinished(&f.journal).len(),
                    journals(&f.journal).len(),
                )));
            }
            Fault::None
        });
        assert!(matches!(outcome, SyncOutcome::Applied { .. }));
        assert_eq!(seen.get(), Some((0, 1)));
    }

    #[test]
    fn recovery_removes_temporary_files_left_by_a_crash_and_nothing_else() {
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|p, path| {
            if p == Point::Written && path == "a.txt" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        let pending = unfinished(&f.journal);
        let header = read_header(&pending[0].dir).ok().unwrap();
        let left = format!("{}abc123", header.temp_prefix());
        let other_run = format!("{}other1", plan_temp_prefix(&plan.id));
        write(&f.roots[1], &other_run, "another run's temporary file");
        write(&f.roots[1], &left, "half copied");
        write(&f.roots[1], ".oxidemerge-mine", "someone else's");
        let rollback = recover(&unfinished(&f.journal)[0]);
        assert!(rollback.complete(), "{:?}", rollback.failed);
        let mut expected = before;
        expected.insert(
            ".oxidemerge-mine".into(),
            tree(&f.roots[1])[".oxidemerge-mine"].clone(),
        );
        expected.insert(other_run.clone(), tree(&f.roots[1])[&other_run].clone());
        assert_eq!(tree(&f.roots[1]), expected);
    }

    #[test]
    fn a_folder_made_where_a_file_was_copied_is_not_removed_by_recovery() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|p, path| {
            if p == Point::Written && path == "d/b.txt" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        let copied = f.roots[1].join("d/b.txt");
        std::fs::remove_file(&copied).unwrap();
        std::fs::create_dir(&copied).unwrap();
        let rollback = recover(&unfinished(&f.journal)[0]);
        assert_eq!(rollback.failed.len(), 2, "{:?}", rollback.failed);
        assert!(copied.is_dir());
        assert!(rollback.journal.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_journal_names_the_folders_in_full_when_given_relative_ones() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let cwd = std::env::current_dir().unwrap();
        let up = "../".repeat(cwd.components().count() - 1);
        let relative: Vec<PathBuf> = f
            .roots
            .iter()
            .map(|r| Path::new(&up).join(r.strip_prefix("/").unwrap()))
            .collect();
        assert!(relative.iter().all(|r| r.is_relative() && r.is_dir()));
        let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        let outcome = apply_with(&plan, &relative, &f.journal, &stop, &done, &|p, _| {
            if p == Point::Written {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        let pending = unfinished(&f.journal);
        assert!(pending[0].roots.iter().all(|r| r.is_absolute()));
        assert!(recover(&pending[0]).complete());

        // A journal naming a folder relatively is not trusted.
        let dir = f.journal.join("relative");
        std::fs::create_dir_all(dir.join("files")).unwrap();
        std::fs::write(dir.join(JOURNAL_FILE), "").unwrap();
        let header = r#"{"version":1,"plan":"x","roots":["a","b"],"destination":1,"started":0}"#;
        std::fs::write(dir.join(HEADER_FILE), header).unwrap();
        assert!(unfinished(&f.journal).is_empty());
    }

    #[test]
    fn a_journal_header_keeps_the_object_as_two_numbers() {
        let id = RootId {
            object: ObjectId {
                device: 1,
                inode: 2,
                created: Some(5),
                generation: Some(9),
            },
            created: Some(7),
            #[cfg(unix)]
            filesystem: [1, 2, 3, 4, 5, 6, 7, 8],
        };
        let value = serde_json::to_value(&id).unwrap();
        assert_eq!(value["object"], serde_json::json!([1, 2]));
        assert_eq!(value["object_created"], 5);
        assert_eq!(value["generation"], 9);
        let back: RootId = serde_json::from_value(value).unwrap();
        assert_eq!(back.object, id.object);
        assert_eq!(back.created, id.created);
        #[cfg(unix)]
        assert_eq!(back.filesystem, id.filesystem);

        let old = {
            #[cfg(unix)]
            {
                let mut old = serde_json::json!({
                    "object": [1, 2],
                    "created": 7,
                });
                old["filesystem"] = serde_json::json!([1, 2, 3, 4, 5, 6, 7, 8]);
                old
            }
            #[cfg(not(unix))]
            {
                serde_json::json!({
                    "object": [1, 2],
                    "created": 7,
                })
            }
        };
        let bare: RootId = serde_json::from_value(old).unwrap();
        assert!(bare.object.identifies(&id.object));
        assert_ne!(bare.object, id.object);
    }

    #[test]
    fn journals_of_a_newer_version_are_listed_but_not_undone_and_empty_ones_go() {
        let f = folders();
        let newer = f.journal.join("newer");
        std::fs::create_dir_all(newer.join("files")).unwrap();
        std::fs::write(newer.join(JOURNAL_FILE), "").unwrap();
        let header = serde_json::json!({
            "version": JOURNAL_VERSION + 1,
            "plan": "x",
            "roots": f.roots,
            "destination": 1,
            "started": 0,
        });
        std::fs::write(newer.join(HEADER_FILE), header.to_string()).unwrap();
        // The program ended before writing the header of this one.
        let empty = f.journal.join("empty");
        std::fs::create_dir_all(empty.join("files")).unwrap();
        std::fs::write(empty.join(JOURNAL_FILE), "").unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        #[cfg(not(windows))]
        let folder = std::fs::File::open(&empty);
        // Windows opens a folder only with FILE_FLAG_BACKUP_SEMANTICS, and its times only
        // for writing.
        #[cfg(windows)]
        let folder = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(0x0200_0000)
                .open(&empty)
        };
        folder.unwrap().set_modified(old).unwrap();

        let with_note = f.journal.join("with-note");
        std::fs::create_dir_all(with_note.join("files")).unwrap();
        std::fs::write(with_note.join(JOURNAL_FILE), "").unwrap();
        std::fs::write(with_note.join("notes.txt"), "keep").unwrap();
        set_dir_time(&with_note, nanos(Some(old)).unwrap()).unwrap();

        let pending = unfinished(&f.journal);
        assert_eq!(pending.len(), 1);
        let rollback = recover(&pending[0]);
        assert_eq!(rollback.failed[0].1, tr("folder_sync.err_newer_journal"));
        assert!(newer.exists());
        assert!(!empty.exists());
        assert_eq!(
            std::fs::read_to_string(with_note.join("notes.txt")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn recovery_refuses_a_replaced_ancestor_that_the_plan_did_not_remove() {
        let f = folders();
        write(&f.roots[0], "container/shared/keep.txt", "keep");
        write(&f.roots[1], "container/shared/keep.txt", "keep");
        write(&f.roots[1], "container/shared/deleted.txt", "old");
        let outcome = run(&f, &make(&f, MIRROR), &|point, path| {
            if point == Point::Written && path == "container/shared/deleted.txt" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        let root = &f.roots[1];
        let container = root.join("container");
        let held = root.join("held");
        let shared = container.join("shared");
        let deleted = shared.join("deleted.txt");
        assert!(!deleted.exists());

        // Keep the immediate parent's identity but change its ancestor.
        std::fs::rename(&container, &held).unwrap();
        std::fs::create_dir(&container).unwrap();
        std::fs::rename(held.join("shared"), &shared).unwrap();
        let pending = unfinished(&f.journal);
        let refused = recover(&pending[0]);
        assert!(!refused.complete());
        assert!(!deleted.exists());

        std::fs::rename(&shared, held.join("shared")).unwrap();
        std::fs::remove_dir(&container).unwrap();
        std::fs::rename(&held, &container).unwrap();
        let recovered = recover(&pending[0]);
        assert!(recovered.complete(), "{:?}", recovered.failed);
        assert_eq!(std::fs::read_to_string(&deleted).unwrap(), "old");
    }

    #[test]
    fn a_recreated_directory_is_not_the_one_that_was_removed() {
        let bare = ObjectId {
            device: 1,
            inode: 2,
            created: None,
            generation: None,
        };
        let first = ObjectId {
            device: 1,
            inode: 2,
            created: Some(5),
            generation: Some(1),
        };
        let reused = ObjectId {
            device: 1,
            inode: 2,
            created: Some(9),
            generation: Some(2),
        };
        assert_ne!(bare, first);
        assert_ne!(first, reused);
        assert!(
            bare.identifies(&first),
            "a journal from before these fields can only check the device and inode"
        );
        assert!(!first.identifies(&reused));
        assert!(
            !first.identifies(&bare),
            "a recorded generation has to be there again"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gone");
        std::fs::create_dir(&path).unwrap();
        let removed = ObjectId::at(&path).unwrap();
        assert!(
            removed.created.is_some() || removed.generation.is_some(),
            "this filesystem reports neither a creation time nor an inode generation"
        );
        std::fs::remove_dir(&path).unwrap();
        for _ in 0..64 {
            std::fs::create_dir(&path).unwrap();
            let again = ObjectId::at(&path).unwrap();
            if again.device == removed.device && again.inode == removed.inode {
                assert!(
                    !removed.identifies(&again),
                    "a reused inode still counted as the removed directory"
                );
                return;
            }
            std::fs::remove_dir(&path).unwrap();
        }
    }

    #[test]
    fn recovery_only_restores_children_into_the_original_or_a_recovered_directory() {
        let f = sample();
        let parent = f.roots[1].join("gone");
        let child = parent.join("c.txt");
        let before = std::fs::read(&child).unwrap();
        let outcome = run(&f, &make(&f, MIRROR), &|point, path| {
            if point == Point::Written && path == "gone" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        assert!(!parent.exists());

        std::fs::create_dir(&parent).unwrap();
        std::fs::write(parent.join("unrelated.txt"), "keep").unwrap();
        let t = SystemTime::now() - std::time::Duration::from_secs(3600);
        set_dir_time(&parent, nanos(Some(t)).unwrap()).unwrap();
        let modified = std::fs::metadata(&parent).unwrap().modified().unwrap();
        let pending = unfinished(&f.journal);
        let refused = recover(&pending[0]);
        assert!(!refused.complete());
        assert!(!child.exists());
        assert_eq!(
            std::fs::metadata(&parent).unwrap().modified().unwrap(),
            modified
        );
        std::fs::rename(&parent, f.roots[1].join("unrelated")).unwrap();

        let interrupted = recover_with(&pending[0], &|point, path| {
            if point == Point::Rollback && path == "gone/c.txt" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(!interrupted.complete());
        assert!(parent.is_dir());
        assert!(!child.exists());

        let resumed = recover(&pending[0]);
        assert!(resumed.complete(), "{:?}", resumed.failed);
        assert_eq!(std::fs::read(child).unwrap(), before);
        assert!(f.roots[1].join("unrelated/unrelated.txt").is_file());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn recovering_a_removed_folder_restores_its_access_rules() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let f = sample();
        let folder = f.roots[1].join("gone");

        #[cfg(target_os = "linux")]
        let access = {
            use crate::core::fsutil::tests::{acl_for_4242, get_xattr, set_xattr};
            let name = "system.posix_acl_default";
            if !set_xattr(&folder, name, &acl_for_4242()) {
                return;
            }
            move |p: &Path| get_xattr(p, name)
        };
        #[cfg(target_os = "macos")]
        let access = {
            assert!(std::process::Command::new("/bin/chmod")
                .args(["+a", "staff allow list"])
                .arg(&folder)
                .status()
                .unwrap()
                .success());
            |p: &Path| fsutil::mac_acl(&std::fs::File::open(p).unwrap())
        };
        let acl = access(&folder).unwrap();
        let mode_and_owner = |p: &Path| {
            let md = std::fs::metadata(p).unwrap();
            (md.permissions().mode(), md.uid(), md.gid())
        };
        let before = mode_and_owner(&folder);
        let outcome = run(&f, &make(&f, MIRROR), &|point, path| {
            if point == Point::Written && path == "gone" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(matches!(outcome, SyncOutcome::Stopped { .. }));
        assert!(!folder.exists());
        let pending = unfinished(&f.journal);
        let interrupted = recover_with(&pending[0], &|point, path| {
            if point == Point::RestorePrepared && path == "gone" {
                Fault::Crash
            } else {
                Fault::None
            }
        });
        assert!(!interrupted.complete());
        assert!(!folder.exists());
        let rolled_back = recover(&pending[0]);
        assert!(rolled_back.complete(), "{:?}", rolled_back.failed);
        assert_eq!(mode_and_owner(&folder), before);
        assert_eq!(access(&folder), Some(acl));
    }

    #[test]
    fn an_identity_confirmation_is_appended_and_recovery_uses_it() {
        let f = folders();
        let plan = make(&f, MIRROR);
        let mut journal = Journal::create(&f.journal, &plan, &f.roots).unwrap();
        let file = f.roots[1].join("a.txt");
        std::fs::write(&file, b"copied\n").unwrap();
        let real = ObjectId::at(&file).unwrap();
        let hash = Precondition::read(&file, true).sha256.unwrap();
        let stale = ObjectId {
            device: u64::MAX,
            inode: u64::MAX,
            created: None,
            generation: None,
        };
        journal
            .record(Entry {
                path: "a.txt".into(),
                side: None,
                before: Before::Created { id: stale },
                written: Some(hash),
                published: None,
                parents: Vec::new(),
                move_parents: Vec::new(),
            })
            .unwrap();
        journal.confirm_object(&file).unwrap();
        // Read through the handle we already lock: on Windows another open of the journal
        // fails while that exclusive lock is held.
        let text = {
            use std::io::{Read, Seek, SeekFrom};
            let mut text = String::new();
            journal.file.seek(SeekFrom::Start(0)).unwrap();
            journal.file.read_to_string(&mut text).unwrap();
            text
        };
        let mut lines = text.lines();
        let recorded = lines.next().unwrap();
        let confirm = lines.next().unwrap();
        assert!(lines.next().is_none());
        let stale_json = serde_json::to_string(&stale).unwrap();
        let real_json = serde_json::to_string(&real).unwrap();
        assert!(recorded.contains(&stale_json), "{recorded}");
        assert!(confirm.contains("\"confirm\":0"), "{confirm}");
        assert!(confirm.contains(&real_json), "{confirm}");
        let dir = journal.dir.clone();
        drop(journal);

        let pending = unfinished(&f.journal);
        assert_eq!(pending.len(), 1, "{dir:?}");
        assert_eq!(pending[0].changes, 1);
        let rollback = recover(&pending[0]);
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert!(!file.exists());
    }

    #[test]
    fn an_earlier_journal_still_undoes_nested_copies_replacements_and_its_temporaries() {
        let f = folders();
        let dest = &f.roots[1];
        let plan = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let dir = f.journal.join(format!("{}-1", &plan[..12]));
        std::fs::create_dir_all(dir.join("files")).unwrap();
        write(dest, "nested/a.txt", "copied\n");
        write(dest, "b.txt", "replaced\n");
        write(dest, "kept/.keep", "");
        write(&dir, "files/0", "original\n");
        let copied = Precondition::read(&dest.join("nested/a.txt"), true)
            .sha256
            .unwrap();
        let replaced = Precondition::read(&dest.join("b.txt"), true)
            .sha256
            .unwrap();
        let original = Precondition::read(&dir.join("files/0"), true)
            .sha256
            .unwrap();
        let header = serde_json::json!({
            "version": 3,
            "plan": plan,
            "roots": [&f.roots[0], dest],
            "destination": 1,
            "started": 1,
        });
        std::fs::write(dir.join(HEADER_FILE), serde_json::to_vec(&header).unwrap()).unwrap();
        let lines = [
            r#"{"path":"nested","before":{"kind":"missing"}}"#.to_string(),
            format!(
                r#"{{"path":"nested/a.txt","before":{{"kind":"missing"}},"written":"{copied}"}}"#
            ),
            format!(
                r#"{{"path":"b.txt","before":{{"kind":"file","backup":"files/0","sha256":"{original}"}},"written":"{replaced}"}}"#
            ),
            r#"{"path":"kept","before":{"kind":"dir"}}"#.to_string(),
        ];
        std::fs::write(dir.join(JOURNAL_FILE), lines.join("\n") + "\n").unwrap();
        let temp = format!("{}leftover", plan_temp_prefix(plan));
        write(dest, &temp, "partial");
        write(dest, "keep.txt", "keep");

        let pending = unfinished(&f.journal);
        assert_eq!(pending.len(), 1);
        let rollback = recover(&pending[0]);
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert!(!dest.join("nested").exists());
        assert_eq!(
            std::fs::read_to_string(dest.join("b.txt")).unwrap(),
            "original\n"
        );
        assert!(dest.join("kept").is_dir());
        assert!(!dest.join(&temp).exists());
        assert_eq!(
            std::fs::read_to_string(dest.join("keep.txt")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn a_removed_folder_in_a_journal_of_an_earlier_version_is_still_read() {
        let e: Entry = serde_json::from_str(r#"{"path":"gone","before":{"kind":"dir"}}"#).unwrap();
        assert!(matches!(
            e.before,
            Before::Dir {
                mode: None,
                modified: None,
                ..
            }
        ));
        let line = serde_json::to_string(&Entry {
            path: "gone".into(),
            side: None,
            before: Before::Dir {
                original_id: None,
                mode: Some(0o700),
                modified: Some(7),
                owner: None,
                access_xattrs: fsutil::LinuxXattrs::default(),
                acl: None,
                windows_dacl: None,
            },
            written: None,
            published: None,
            parents: Vec::new(),
            move_parents: Vec::new(),
        })
        .unwrap();
        let back: Entry = serde_json::from_str(&line).unwrap();
        assert!(matches!(
            back.before,
            Before::Dir {
                mode: Some(0o700),
                modified: Some(7),
                ..
            }
        ));
    }

    #[test]
    fn a_plan_made_again_after_a_file_was_only_touched_agrees() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let later = SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(f.roots[0].join("a.txt"))
            .unwrap()
            .set_modified(later)
            .unwrap();
        let fresh = make(&f, MIRROR);
        assert_ne!(plan.id, fresh.id);
        assert!(plan.agrees_with(&fresh));
        write(&f.roots[0], "a.txt", "edited");
        assert!(!plan.agrees_with(&make(&f, MIRROR)));
    }

    #[test]
    fn names_alike_but_for_case_or_accents_fold_alike() {
        assert_eq!(fold("Résumé.TXT"), fold("re\u{301}sume\u{301}.txt"));
        assert_eq!(fold("Ångström"), fold("angstrom"));
        assert_ne!(fold("a.txt"), fold("b.txt"));
        assert_eq!(fold("名前.txt"), "名前.txt");
    }

    #[test]
    fn a_rollback_that_fails_keeps_the_journal_and_its_copies() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|p, path| match (p, path) {
            (Point::Before, "gone") => Fault::Fail,
            (Point::Rollback, "old.txt") => Fault::Fail,
            _ => Fault::None,
        });
        let SyncOutcome::Stopped { rollback, .. } = outcome else {
            panic!("not stopped");
        };
        assert!(!rollback.complete());
        assert_eq!(rollback.failed.len(), 1);
        assert_eq!(rollback.failed[0].0, "old.txt");
        let journal = rollback.journal.unwrap();
        let kept: Vec<String> = std::fs::read_dir(journal.join("files"))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        assert!(kept.contains(&"old\n".to_string()));
        assert_eq!(unfinished(&f.journal).len(), 1);
        // Undone the rest: a.txt is back.
        assert_eq!(
            std::fs::read_to_string(f.roots[1].join("a.txt")).unwrap(),
            "old a\n"
        );
        let again = recover(&unfinished(&f.journal)[0]);
        assert!(again.complete());
        assert_eq!(
            std::fs::read_to_string(f.roots[1].join("old.txt")).unwrap(),
            "old\n"
        );
    }

    #[test]
    fn a_path_changed_again_during_rollback_is_left_and_reported() {
        let f = sample();
        let plan = make(&f, MIRROR);
        let a = f.roots[1].join("a.txt");
        let outcome = run(&f, &plan, &|p, path| {
            if p == Point::Before && path == "old.txt" {
                std::fs::write(&a, "edited meanwhile\n").unwrap();
                Fault::Fail
            } else {
                Fault::None
            }
        });
        let SyncOutcome::Stopped { rollback, .. } = outcome else {
            panic!("not stopped");
        };
        assert_eq!(rollback.failed.len(), 1);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "edited meanwhile\n");
    }

    #[test]
    fn folders_inside_each_other_or_the_same_are_refused() {
        let f = folders();
        let inner = f.roots[0].join("sub");
        std::fs::create_dir(&inner).unwrap();
        let nested = [f.roots[0].clone(), inner.clone()];
        assert_eq!(
            check_roots(&nested).unwrap_err(),
            tr("folder_sync.err_nested")
        );
        let same = [f.roots[0].clone(), f.roots[0].join("sub/..")];
        assert_eq!(
            check_roots(&same).unwrap_err(),
            tr("folder_sync.err_same_folder")
        );
        #[cfg(unix)]
        {
            let alias = f.roots[1].join("alias");
            std::os::unix::fs::symlink(&f.roots[0], &alias).unwrap();
            let aliased = [f.roots[0].clone(), alias];
            assert_eq!(
                check_roots(&aliased).unwrap_err(),
                tr("folder_sync.err_same_folder")
            );
        }
        let journal_inside = folders();
        write(&journal_inside.roots[0], "a.txt", "a");
        let plan = make(&journal_inside, MIRROR);
        let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        let inside = journal_inside.roots[1].join("journal");
        let SyncOutcome::NotApplied(_, errors) =
            apply(&plan, &journal_inside.roots, &inside, &stop, &done)
        else {
            panic!("journal inside a synced folder");
        };
        assert_eq!(errors, [tr("folder_sync.err_journal_inside")]);
        assert!(!inside.exists(), "a refused journal was created");
    }

    #[test]
    fn an_unfinished_compare_is_not_planned() {
        let f = sample();
        let items = scan(&f.roots);
        let stop = AtomicBool::new(false);
        let partial = Scope::default();
        assert_eq!(
            plan(&items, &f.roots, MIRROR, partial, &stop).unwrap_err(),
            tr("folder_sync.err_incomplete")
        );
        let mut pending = items.clone();
        let i = pending.iter().position(|it| it.name == "a.txt").unwrap();
        pending[i].status = CmpStatus::Pending;
        assert!(plan(&pending, &f.roots, MIRROR, ALL, &stop).is_err());
    }

    #[test]
    fn a_file_on_one_side_and_a_folder_on_the_other_is_left_alone() {
        let f = folders();
        write(&f.roots[0], "x", "file");
        write(&f.roots[1], "x/inside.txt", "keep");
        let plan = make(&f, MIRROR);
        assert!(plan
            .operations
            .iter()
            .all(|o| o.action == Action::Conflict && o.reason == Reason::TypeDiffers));
        assert!(matches!(
            run(&f, &plan, &|_, _| Fault::None),
            SyncOutcome::Applied { changes: 0, .. }
        ));
        assert!(f.roots[1].join("x/inside.txt").is_file());
    }

    #[test]
    fn names_a_file_system_may_take_for_the_same_are_left_alone() {
        let f = folders();
        write(&f.roots[0], "Read.txt", "new");
        write(&f.roots[1], "read.txt", "old");
        if !f.roots[1].join("READ.TXT").exists() {
            // A case-sensitive file system: two names in the source that fold together.
            write(&f.roots[0], "read.txt", "other");
        }
        let plan = make(&f, MIRROR);
        let clashes: Vec<&str> = plan
            .operations
            .iter()
            .filter(|o| o.reason == Reason::NameClash)
            .map(|o| o.path.as_str())
            .collect();
        assert!(!clashes.is_empty(), "{:?}", ops(&plan));
        assert!(plan
            .operations
            .iter()
            .all(|o| !(o.action.destructive() && clashes.contains(&o.path.as_str()))));
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_never_followed_copied_or_deleted() {
        let f = folders();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.txt", "outside");
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), f.roots[1].join("l.txt"))
            .unwrap();
        std::os::unix::fs::symlink(outside.path(), f.roots[1].join("ldir")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), f.roots[0].join("s.txt"))
            .unwrap();
        let plan = make(&f, MIRROR);
        assert!(!plan.operations.is_empty());
        assert!(plan
            .operations
            .iter()
            .all(|o| o.action == Action::Conflict && o.reason == Reason::Link));
        run(&f, &plan, &|_, _| Fault::None);
        assert!(std::fs::symlink_metadata(f.roots[1].join("l.txt")).is_ok());
        assert!(!f.roots[1].join("s.txt").exists());
        assert_eq!(read_to(outside.path().join("secret.txt")), "outside");
    }

    #[cfg(unix)]
    fn linked(f: &Folders, policy: SyncPolicy) -> SyncPlan {
        let scope = Scope {
            copy_links: true,
            ..ALL
        };
        plan(
            &scan(&f.roots),
            &f.roots,
            policy,
            scope,
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    /// Left: new.lnk, dir.lnk (to a folder outside), moved.lnk, clash (a link), dangling.lnk.
    /// Right: moved.lnk to another target, extra.lnk, clash (a file).
    #[cfg(unix)]
    fn links(outside: &Path) -> Folders {
        let f = folders();
        let link = |to: &Path, at: &Path| std::os::unix::fs::symlink(to, at).unwrap();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        write(outside, "secret.txt", "outside");
        write(l, "a.txt", "a\n");
        link(Path::new("a.txt"), &l.join("new.lnk"));
        link(outside, &l.join("dir.lnk"));
        link(Path::new("a.txt"), &l.join("moved.lnk"));
        link(Path::new("a.txt"), &l.join("clash"));
        link(Path::new("nowhere/at/all"), &l.join("dangling.lnk"));
        write(r, "a.txt", "a\n");
        link(&outside.join("secret.txt"), &r.join("moved.lnk"));
        link(&outside.join("secret.txt"), &r.join("extra.lnk"));
        write(r, "clash", "a file");
        f
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_became_a_link_has_nothing_planned_through_it() {
        let f = folders();
        let r = &f.roots[1];
        write(r, "current/app.js", "app\n");
        let items = scan(&f.roots);
        // After the compare, the folder is replaced by a link to a folder with the same file.
        write(r, ".releases/v3/app.js", "app\n");
        std::fs::remove_dir_all(r.join("current")).unwrap();
        std::os::unix::fs::symlink(".releases/v3", r.join("current")).unwrap();
        let scope = Scope {
            copy_links: true,
            ..ALL
        };
        let plan = plan(&items, &f.roots, MIRROR, scope, &AtomicBool::new(false)).unwrap();
        assert!(
            plan.operations
                .iter()
                .all(|o| !o.path.starts_with("current/")),
            "{:?}",
            ops(&plan)
        );
        let current = plan
            .operations
            .iter()
            .find(|o| o.path == "current")
            .unwrap();
        assert_eq!(
            (current.action, current.reason),
            (Action::Conflict, Reason::ChangedSinceCompare)
        );
        run(&f, &plan, &|_, _| Fault::None);
        assert_eq!(read_to(r.join(".releases/v3/app.js")), "app\n");
    }

    #[cfg(unix)]
    fn target(p: PathBuf) -> String {
        std::fs::read_link(p).unwrap().display().to_string()
    }

    #[cfg(unix)]
    #[test]
    fn copied_links_are_made_replaced_and_deleted_as_links_and_never_followed() {
        let outside = tempfile::tempdir().unwrap();
        let f = links(outside.path());
        let plan = linked(&f, MIRROR);
        assert!(plan.copy_links);
        let mut got = ops(&plan);
        got.sort();
        assert_eq!(
            got,
            [
                (Action::Copy, "dangling.lnk"),
                (Action::Copy, "dir.lnk"),
                (Action::Copy, "new.lnk"),
                (Action::Replace, "moved.lnk"),
                (Action::Delete, "extra.lnk"),
                (Action::Conflict, "clash"),
            ]
        );
        assert_eq!(plan.estimate.bytes, 0, "a link copies no file");
        assert_eq!(plan.estimate.renames, 0, "links are not paired as renames");
        let SyncOutcome::Applied { changes, .. } = run(&f, &plan, &|_, _| Fault::None) else {
            panic!("not applied");
        };
        assert_eq!(changes, 5);
        let r = &f.roots[1];
        assert_eq!(target(r.join("new.lnk")), "a.txt");
        assert_eq!(target(r.join("moved.lnk")), "a.txt");
        assert_eq!(target(r.join("dangling.lnk")), "nowhere/at/all");
        assert_eq!(
            target(r.join("dir.lnk")),
            outside.path().display().to_string()
        );
        assert!(std::fs::symlink_metadata(r.join("extra.lnk")).is_err());
        assert_eq!(read_to(r.join("clash")), "a file");
        // What the links point at is never read, written or deleted.
        assert_eq!(read_to(outside.path().join("secret.txt")), "outside");
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1);
        assert!(unfinished(&f.journal).is_empty());
        // Planned again, nothing is left to do but the conflict.
        assert_eq!(ops(&linked(&f, MIRROR)), [(Action::Conflict, "clash")]);
    }

    #[cfg(unix)]
    #[test]
    fn an_update_keeps_links_only_the_destination_has() {
        let outside = tempfile::tempdir().unwrap();
        let f = links(outside.path());
        let plan = linked(&f, UPDATE);
        assert!(ops(&plan).contains(&(Action::Skip, "extra.lnk")));
        run(&f, &plan, &|_, _| Fault::None);
        assert!(std::fs::symlink_metadata(f.roots[1].join("extra.lnk")).is_ok());
        assert_eq!(target(f.roots[1].join("new.lnk")), "a.txt");
    }

    #[cfg(unix)]
    #[test]
    fn link_changes_are_undone_when_applying_fails_or_the_program_ends() {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt").display().to_string();
        for crash in [false, true] {
            let f = links(outside.path());
            let plan = linked(&f, MIRROR);
            let last = plan
                .operations
                .iter()
                .rfind(|o| o.action.changes())
                .unwrap()
                .path
                .clone();
            let outcome = run(&f, &plan, &|p, path| match (p, path == last) {
                (Point::Written, true) if crash => Fault::Crash,
                (Point::Written, true) => Fault::Fail,
                _ => Fault::None,
            });
            let SyncOutcome::Stopped { rollback, .. } = outcome else {
                panic!("not stopped");
            };
            if crash {
                let pending = unfinished(&f.journal);
                assert_eq!(pending.len(), 1);
                assert!(recover(&pending[0]).complete());
            } else {
                assert!(rollback.complete(), "{:?}", rollback.failed);
            }
            let r = &f.roots[1];
            assert_eq!(target(r.join("moved.lnk")), secret, "crash {crash}");
            assert_eq!(target(r.join("extra.lnk")), secret);
            for gone in ["new.lnk", "dir.lnk", "dangling.lnk"] {
                assert!(std::fs::symlink_metadata(r.join(gone)).is_err(), "{gone}");
            }
            let names: Vec<String> = std::fs::read_dir(r)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert!(
                names.iter().all(|n| !n.starts_with(".oxidemerge")),
                "{names:?}"
            );
            assert!(unfinished(&f.journal).is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_changed_after_the_preview_is_not_overwritten() {
        let outside = tempfile::tempdir().unwrap();
        let f = links(outside.path());
        let plan = linked(&f, MIRROR);
        let moved = f.roots[1].join("moved.lnk");
        std::fs::remove_file(&moved).unwrap();
        std::os::unix::fs::symlink("elsewhere", &moved).unwrap();
        assert!(!matches!(
            run(&f, &plan, &|_, _| Fault::None),
            SyncOutcome::Applied { .. }
        ));
        assert_eq!(target(moved), "elsewhere");
        assert!(std::fs::symlink_metadata(f.roots[1].join("new.lnk")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn copying_links_is_part_of_what_a_plan_file_is() {
        let outside = tempfile::tempdir().unwrap();
        let f = links(outside.path());
        let without = make(&f, MIRROR);
        assert!(!without.to_json().unwrap().contains("copy_links"));
        let with = linked(&f, MIRROR);
        let mut altered = with.clone();
        altered.copy_links = false;
        assert_ne!(
            altered.identity(),
            with.id,
            "switching it off is an alteration"
        );
        let back = SyncPlan::from_json(&with.to_json().unwrap()).unwrap();
        assert!(back.copy_links);
        assert_eq!(back.id, back.identity());
    }

    #[cfg(unix)]
    fn read_to(p: PathBuf) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn a_mirror_with_items_filtered_out_warns_and_keeps_their_folders() {
        let f = folders();
        write(&f.roots[1], "logs/app.log", "kept");
        write(&f.roots[1], "logs/note.txt", "deleted");
        let items = scan_with(&f.roots, "!*.log");
        let scope = Scope {
            complete: true,
            excluded: FileFilter::parse_mask("!*.log").excludes_anything(),
            filter: "!*.log".into(),
            skip_hidden: false,
            copy_links: false,
            content_checked: true,
            compared_at: None,
            root_clocks: [None, None],
            root_devs: [None, None],
        };
        let plan = plan(&items, &f.roots, MIRROR, scope, &AtomicBool::new(false)).unwrap();
        assert!(plan.warnings.contains(&PlanWarning::Excluded));
        let SyncOutcome::Applied { kept, .. } = run(&f, &plan, &|_, _| Fault::None) else {
            panic!("not applied");
        };
        assert_eq!(kept, ["logs"]);
        assert!(f.roots[1].join("logs/app.log").exists());
        assert!(!f.roots[1].join("logs/note.txt").exists());
        assert!(!FileFilter::parse_mask("*.*").excludes_anything());
    }

    #[test]
    fn many_deletions_are_flagged_for_a_second_confirmation() {
        let f = folders();
        for i in 0..LARGE_DELETION {
            write(&f.roots[1], &format!("f{i}.txt"), "x");
        }
        let plan = make(&f, MIRROR);
        assert!(plan.large_deletion());
        assert!(plan.warnings.contains(&PlanWarning::LargeDeletion {
            count: LARGE_DELETION
        }));
        assert!(!make(&f, UPDATE).large_deletion());
    }

    #[test]
    fn identical_contents_under_a_newer_time_are_not_replaced() {
        let f = folders();
        write(&f.roots[0], "a.txt", "same");
        write(&f.roots[1], "a.txt", "same");
        let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(f.roots[1].join("a.txt"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let items = Scanner {
            roots: &f.roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions {
                method: crate::core::folder::CompareMethod::Date,
                ..FolderOptions::default()
            },
            dopts: &DiffOptions::default(),
            progress: &Progress::default(),
        }
        .run();
        assert_eq!(items[0].status, CmpStatus::Different);
        let plan = plan(&items, &f.roots, MIRROR, ALL, &AtomicBool::new(false)).unwrap();
        assert!(plan.operations.is_empty(), "{:?}", ops(&plan));
    }

    /// A date-and-size compare can call two files identical when the bytes differ. The plan
    /// hashes them and replaces the destination.
    #[test]
    fn a_date_and_size_compare_replaces_different_bytes() {
        let f = folders();
        write(&f.roots[0], "a.txt", "aaaa");
        write(&f.roots[1], "a.txt", "bbbb");
        let stamp =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for root in &f.roots {
            std::fs::File::options()
                .write(true)
                .open(root.join("a.txt"))
                .unwrap()
                .set_modified(stamp)
                .unwrap();
        }
        let items = Scanner {
            roots: &f.roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions {
                method: crate::core::folder::CompareMethod::DateSize,
                ..FolderOptions::default()
            },
            dopts: &DiffOptions::default(),
            progress: &Progress::default(),
        }
        .run();
        let item = items.iter().find(|it| it.name == "a.txt").unwrap();
        assert_eq!(item.status, CmpStatus::Identical);
        let plan = plan(
            &items,
            &f.roots,
            MIRROR,
            Scope {
                content_checked: false,
                ..ALL
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(
            plan.operations
                .iter()
                .any(|o| o.path == "a.txt" && o.action == Action::Replace),
            "{:?}",
            ops(&plan)
        );
    }

    /// A file edited after a compare that did read the bytes is hashed again, because its
    /// time no longer matches the compare, and replaced.
    #[test]
    fn a_file_changed_after_a_content_compare_is_replaced() {
        let f = folders();
        write(&f.roots[0], "a.txt", "same\n");
        write(&f.roots[1], "a.txt", "same\n");
        let items = scan(&f.roots);
        let item = items.iter().find(|it| it.name == "a.txt").unwrap();
        assert_eq!(item.status, CmpStatus::Identical);
        write(&f.roots[1], "a.txt", "changed\n");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(f.roots[1].join("a.txt"))
            .unwrap()
            .set_modified(later)
            .unwrap();
        let plan = plan(&items, &f.roots, MIRROR, ALL, &AtomicBool::new(false)).unwrap();
        assert!(
            plan.operations
                .iter()
                .any(|o| o.path == "a.txt" && o.action == Action::Replace),
            "{:?}",
            ops(&plan)
        );
    }

    /// Makes `dir` read-only; false, with it made writable again, where that does not stop
    /// writing, as for the superuser.
    #[cfg(unix)]
    fn make_read_only(dir: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let probe = dir.join(".probe");
        if std::fs::write(&probe, "").is_ok() {
            let _ = std::fs::remove_file(probe);
            make_writable(dir);
            return false;
        }
        true
    }

    /// Undoes [`make_read_only`], unless `dir` is gone.
    #[cfg(unix)]
    fn make_writable(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755));
    }

    #[cfg(unix)]
    #[test]
    fn a_journal_that_cannot_be_written_stops_before_the_file_it_keeps_is_replaced() {
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let locked = std::cell::RefCell::new(None);
        let outcome = run(&f, &plan, &|p, path| {
            if p == Point::Before && path == "a.txt" {
                let dir = std::fs::read_dir(&f.journal)
                    .unwrap()
                    .flatten()
                    .find(|entry| entry.path().is_dir())
                    .unwrap();
                let files = dir.path().join("files");
                if make_read_only(&files) {
                    *locked.borrow_mut() = Some(files);
                }
            }
            Fault::None
        });
        if let Some(files) = locked.borrow().as_ref() {
            make_writable(files);
        } else {
            return;
        }
        let SyncOutcome::Stopped {
            reason: Some(reason),
            rollback,
            ..
        } = outcome
        else {
            panic!("not stopped: {outcome:?}");
        };
        assert!(reason.starts_with("a.txt: "), "{reason}");
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(tree(&f.roots[1]), before);
        assert!(unfinished(&f.journal).is_empty());
    }

    #[test]
    fn stopping_while_a_file_is_copied_leaves_no_part_of_it() {
        let f = sample();
        write(&f.roots[0], "d/b.txt", &"b".repeat(1 << 20));
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        let outcome = apply_with(&plan, &f.roots, &f.journal, &stop, &done, &|p, path| {
            if p == Point::Before && path == "d/b.txt" {
                stop.store(true, Ordering::Relaxed);
            }
            Fault::None
        });
        let SyncOutcome::Stopped {
            reason: None,
            rollback,
            ..
        } = outcome
        else {
            panic!("not stopped: {outcome:?}");
        };
        assert_eq!(done.load(Ordering::Relaxed), 2);
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(tree(&f.roots[1]), before);
    }

    #[test]
    fn a_copy_stops_between_its_chunks() {
        /// Asks to stop once it has given the first chunk.
        struct Stopping<'a> {
            data: &'a [u8],
            stop: &'a AtomicBool,
        }
        impl Read for Stopping<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.data.len().min(buf.len());
                buf[..n].copy_from_slice(&self.data[..n]);
                self.data = &self.data[n..];
                self.stop.store(true, Ordering::Relaxed);
                Ok(n)
            }
        }
        let stop = AtomicBool::new(false);
        let data = vec![7u8; 1 << 20];
        let mut out = Vec::new();
        let mut from = Stopping {
            data: &data,
            stop: &stop,
        };
        let e = copy_hashing(&mut from, &mut out, &stop).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::Interrupted);
        assert_eq!(out.len(), 64 * 1024);
    }

    #[test]
    fn stopping_again_during_the_rollback_does_not_cut_it_short() {
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        let outcome = apply_with(&plan, &f.roots, &f.journal, &stop, &done, &|p, path| {
            match (p, path) {
                (Point::Written, "old.txt") | (Point::Rollback, _) => {
                    stop.store(true, Ordering::Relaxed)
                }
                _ => {}
            }
            Fault::None
        });
        let SyncOutcome::Stopped {
            reason: None,
            rollback,
            ..
        } = outcome
        else {
            panic!("not stopped: {outcome:?}");
        };
        assert_eq!(rollback.restored, 4);
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(tree(&f.roots[1]), before);
    }

    /// Every path under `root` with its contents (folders as `/`), time and permissions. A
    /// folder's time only for an empty one: putting back the files in a folder changes its
    /// time, as it does that of every folder above a file changed, which are not put back.
    fn state(root: &Path) -> BTreeMap<String, (String, Option<SystemTime>, u32)> {
        tree(root)
            .into_iter()
            .map(|(rel, (text, mut time))| {
                let md = std::fs::symlink_metadata(root.join(&rel)).unwrap();
                if md.is_dir() && std::fs::read_dir(root.join(&rel)).unwrap().next().is_none() {
                    time = md.modified().ok();
                }
                #[cfg(unix)]
                let mode = std::os::unix::fs::PermissionsExt::mode(&md.permissions()) & 0o7777;
                #[cfg(not(unix))]
                let mode = md.permissions().readonly() as u32;
                (rel, (text, time, mode))
            })
            .collect()
    }

    /// Names this program's temporary files and journal copies have, anywhere under `root`.
    fn temporaries(root: &Path) -> Vec<String> {
        tree(root)
            .into_keys()
            .filter(|rel| rel.contains(".oxidemerge-"))
            .collect()
    }

    /// The sample folders, with a file only renamed in the source (moved, not copied), and
    /// destination files and folders with their own permissions and times, among them an
    /// empty private folder only the destination has, to be put back as they were.
    fn every_change() -> Folders {
        let f = sample();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        write(l, "moved/new.txt", "moving\n");
        write(r, "was.txt", "moving\n");
        std::fs::create_dir(r.join("private")).unwrap();
        let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        for p in [l.join("moved/new.txt"), r.join("was.txt"), r.join("a.txt")] {
            let file = std::fs::File::options().write(true).open(&p).unwrap();
            file.set_modified(time).unwrap();
        }
        #[cfg(unix)]
        for (p, mode) in [
            ("a.txt", 0o640),
            ("old.txt", 0o600),
            ("gone/c.txt", 0o604),
            ("gone", 0o700),
            ("private", 0o700),
        ] {
            use std::os::unix::fs::PermissionsExt;
            let perm = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(r.join(p), perm).unwrap();
        }
        set_dir_time(&r.join("private"), nanos(Some(time)).unwrap()).unwrap();
        f
    }

    /// A journal let go of is free at once, even while a program being started still holds a
    /// copy of its file, as one does between starting and running its program.
    #[cfg(unix)]
    #[test]
    fn a_journal_let_go_is_free_while_a_program_is_being_started() {
        use std::os::unix::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(JOURNAL_FILE), b"").unwrap();
        let held = claim(dir.path()).unwrap().expect("the journal is free");
        // The child tells through a pipe that it has been made, so the journal is let go of
        // only while it holds the copies. The pipe is closed in programs started meanwhile,
        // from the moment it is made.
        let (mut made, tell) = std::io::pipe().unwrap();
        let started = std::thread::spawn(move || {
            use std::os::fd::AsRawFd;
            let mut command = std::process::Command::new("true");
            let fd = tell.as_raw_fd();
            // SAFETY: the child only writes to a pipe and sleeps, both async-signal-safe,
            // holding the copies of this process's files it was made with until it runs
            // `true`.
            unsafe {
                command.pre_exec(move || {
                    libc::write(fd, b"x".as_ptr().cast(), 1);
                    libc::usleep(600_000);
                    Ok(())
                });
            }
            let child = command.spawn();
            // Should the child not be made, the reader sees the pipe end.
            drop(tell);
            child?.wait()
        });
        let mut byte = [0u8; 1];
        std::io::Read::read_exact(&mut made, &mut byte).expect("the child was not made");
        drop(made);
        drop(held);
        let again = claim(dir.path()).unwrap();
        assert!(
            again.is_some(),
            "the journal is still locked by the child's copy"
        );
        drop(again);
        assert!(started.join().unwrap().unwrap().success());
    }

    /// Fails or ends the program at every point of applying a plan that makes every kind of
    /// change, at each path in turn, and then (after a crash) at every point of undoing it.
    /// Each time, what applying or recovery leaves is the destination exactly as it was:
    /// contents, names, times and permissions, with no temporary file left and no journal.
    #[test]
    fn every_failure_and_crash_part_way_leaves_the_destination_as_it_was() {
        use std::cell::Cell;
        let points = [
            Point::Journaled,
            Point::Before,
            Point::Recorded,
            Point::Staged,
            Point::Written,
            Point::Moving,
            Point::Verified,
        ];
        let plan_paths: Vec<String> = {
            let f = every_change();
            let p = make(&f, MIRROR);
            assert_eq!(p.estimate.renames, 1, "{:?}", ops(&p));
            let mut paths: Vec<String> = p
                .operations
                .iter()
                .filter(|o| o.action.changes())
                .map(|o| o.path.clone())
                .collect();
            paths.push(String::new());
            paths
        };
        let mut hits = 0;
        for point in points {
            for target in &plan_paths {
                for fault in [Fault::Crash, Fault::Fail, Fault::Full] {
                    let f = every_change();
                    let before = state(&f.roots[1]);
                    let plan = make(&f, MIRROR);
                    let hit = Cell::new(false);
                    let outcome = run(&f, &plan, &|p, path| {
                        if p == point && path == target && !hit.replace(true) {
                            fault
                        } else {
                            Fault::None
                        }
                    });
                    let case = format!("{fault:?} at {point:?} of {target:?}");
                    if !hit.get() {
                        assert!(
                            matches!(outcome, SyncOutcome::Applied { .. }),
                            "{case}: {outcome:?}"
                        );
                        continue;
                    }
                    hits += 1;
                    if fault == Fault::Crash {
                        assert_eq!(outcome.problem(), Some(Problem::RecoveryNeeded), "{case}");
                        let pending = unfinished(&f.journal);
                        assert_eq!(pending.len(), 1, "{case}");
                        // Recovery itself ends part way, at each change in turn, and is
                        // started again until it finishes.
                        let entries = pending[0].changes;
                        for k in 0..entries {
                            let n = Cell::new(0);
                            let out = recover_with(&pending[0], &|p, _| {
                                if p == Point::Rollback && n.replace(n.get() + 1) == k {
                                    Fault::Crash
                                } else {
                                    Fault::None
                                }
                            });
                            assert!(!out.complete(), "{case}, recovery cut at {k}");
                            assert_eq!(unfinished(&f.journal).len(), 1, "{case}, {k}");
                        }
                        let out = recover(&pending[0]);
                        assert!(out.complete(), "{case}: {:?}", out.failed);
                        // Recovering again, as from a window that listed it before, changes
                        // nothing.
                        assert!(recover(&pending[0]).complete(), "{case}");
                    } else {
                        let SyncOutcome::Stopped { rollback, .. } = &outcome else {
                            panic!("{case}: {outcome:?}");
                        };
                        assert!(rollback.complete(), "{case}: {:?}", rollback.failed);
                    }
                    assert_eq!(state(&f.roots[1]), before, "{case}");
                    assert!(temporaries(&f.roots[1]).is_empty(), "{case}");
                    assert!(unfinished(&f.journal).is_empty(), "{case}");
                    // The source is never changed.
                    assert!(temporaries(&f.roots[0]).is_empty(), "{case}");
                }
            }
        }
        // Each point was reached somewhere.
        assert!(hits >= points.len() * 3, "{hits}");
    }

    /// A rollback that fails part way, as undoing a change to a file someone else then changed
    /// does, says which paths are left as they are and keeps the journal for another try,
    /// which finishes once the obstacle is gone.
    #[test]
    fn a_rollback_that_fails_part_way_can_be_finished_later() {
        let f = every_change();
        let before = state(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|p, path| match (p, path) {
            (Point::Verified, _) => Fault::Fail,
            (Point::Rollback, "a.txt") => Fault::Fail,
            _ => Fault::None,
        });
        let SyncOutcome::Stopped { rollback, .. } = outcome else {
            panic!("not stopped: {outcome:?}");
        };
        assert_eq!(
            rollback
                .failed
                .iter()
                .map(|f| f.0.as_str())
                .collect::<Vec<_>>(),
            ["a.txt"]
        );
        assert!(rollback.journal.is_some());
        let pending = unfinished(&f.journal);
        assert_eq!(pending.len(), 1);
        let out = recover(&pending[0]);
        assert!(out.complete(), "{:?}", out.failed);
        assert_eq!(state(&f.roots[1]), before);
        assert!(temporaries(&f.roots[1]).is_empty());
    }

    /// Set for a copy of the test program that applies a plan and is killed part way.
    const CHILD: &str = "OXIDEMERGE_TEST_SYNC_CHILD";

    /// Where a child process is killed, by name, for
    /// [`a_synchronization_whose_process_was_killed_is_undone_later`]: the point and path it
    /// waits at, and whether it first fails once all is written, so that it is killed while
    /// undoing.
    const KILL_POINTS: [(&str, Point, &str, bool); 6] = [
        ("journal", Point::Journaled, "", false),
        ("staged", Point::Staged, "d/b.txt", false),
        ("written", Point::Written, "d/b.txt", false),
        ("deleted", Point::Written, "old.txt", false),
        ("verified", Point::Verified, "", false),
        ("rollback", Point::Rollback, "d/b.txt", true),
    ];

    /// The program killed for real, at each of [`KILL_POINTS`]: whatever it left is found and
    /// undone the next time, and the destination is as it was, times and permissions too.
    #[test]
    fn a_synchronization_whose_process_was_killed_is_undone_later() {
        let name =
            "core::folder_sync::tests::a_synchronization_whose_process_was_killed_is_undone_later";
        if let Ok(dirs) = std::env::var(CHILD) {
            let dirs: Vec<String> = dirs.split('\n').map(String::from).collect();
            let roots: Vec<PathBuf> = dirs[..2].iter().map(PathBuf::from).collect();
            let (journal, ready) = (Path::new(&dirs[2]), Path::new(&dirs[3]));
            let &(_, point, at, fail_first) = KILL_POINTS.iter().find(|k| k.0 == dirs[4]).unwrap();
            let p = plan(&scan(&roots), &roots, MIRROR, ALL, &AtomicBool::new(false)).unwrap();
            let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
            apply_with(&p, &roots, journal, &stop, &done, &|pt, path| {
                if fail_first && pt == Point::Verified {
                    return Fault::Fail;
                }
                if pt == point && path == at {
                    std::fs::write(ready, "").unwrap();
                    loop {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                    }
                }
                Fault::None
            });
            unreachable!("killed part way");
        }
        for (kill, ..) in KILL_POINTS {
            let f = every_change();
            let before = state(&f.roots[1]);
            let ready = f.journal.with_extension("ready");
            let dirs = [&f.roots[0], &f.roots[1], &f.journal, &ready]
                .map(|p| p.to_string_lossy().into_owned())
                .join("\n");
            /// Killed when dropped, so a failed check leaves no copy running.
            struct Killed(std::process::Child);
            impl Drop for Killed {
                fn drop(&mut self) {
                    let _ = self.0.kill();
                    let _ = self.0.wait();
                }
            }
            let mut child = Killed(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", name, "--test-threads=1"])
                    .env(CHILD, format!("{dirs}\n{kill}"))
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap(),
            );
            let start = std::time::Instant::now();
            while !ready.exists() {
                assert!(
                    start.elapsed().as_secs() < 60 && child.0.try_wait().unwrap().is_none(),
                    "{kill}: the copy did not reach the point to be killed at"
                );
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            drop(child);
            // The lock of a killed process may be released a little later on some systems.
            let start = std::time::Instant::now();
            let pending = loop {
                let pending = unfinished(&f.journal);
                if !pending.is_empty() || start.elapsed().as_secs() >= 10 {
                    break pending;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            };
            assert_eq!(pending.len(), 1, "{kill}");
            let rollback = recover(&pending[0]);
            assert!(rollback.complete(), "{kill}: {:?}", rollback.failed);
            assert_eq!(state(&f.roots[1]), before, "{kill}");
            assert!(temporaries(&f.roots[1]).is_empty(), "{kill}");
            assert!(unfinished(&f.journal).is_empty(), "{kill}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_link_loops_are_left_alone() {
        let f = sample();
        let link = std::os::unix::fs::symlink;
        link(".", f.roots[0].join("self")).unwrap();
        link("l2", f.roots[0].join("l1")).unwrap();
        link("l1", f.roots[0].join("l2")).unwrap();
        link("..", f.roots[1].join("gone/up")).unwrap();
        let plan = make(&f, MIRROR);
        let mut links: Vec<&str> = plan
            .operations
            .iter()
            .filter(|o| o.reason == Reason::Link)
            .map(|o| o.path.as_str())
            .collect();
        links.sort_unstable();
        assert_eq!(links, ["gone/up", "l1", "l2", "self"]);
        let SyncOutcome::Applied { kept, .. } = run(&f, &plan, &|_, _| Fault::None) else {
            panic!("not applied");
        };
        assert_eq!(kept, ["gone"]);
        assert!(std::fs::symlink_metadata(f.roots[1].join("gone/up")).is_ok());
        assert!(!f.roots[1].join("l1").exists());
    }

    #[test]
    fn a_file_hard_linked_into_the_destination_keeps_its_other_name_as_it_was() {
        let f = sample();
        let outside = tempfile::tempdir().unwrap();
        for (name, text) in [("a.txt", "old a\n"), ("old.txt", "old\n")] {
            let other = outside.path().join(name);
            std::fs::write(&other, text).unwrap();
            std::fs::remove_file(f.roots[1].join(name)).unwrap();
            std::fs::hard_link(&other, f.roots[1].join(name)).unwrap();
        }
        let plan = make(&f, MIRROR);
        assert!(matches!(
            run(&f, &plan, &|_, _| Fault::None),
            SyncOutcome::Applied { .. }
        ));
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap();
        assert_eq!(read(f.roots[1].join("a.txt")), "new a\n");
        assert!(!f.roots[1].join("old.txt").exists());
        assert_eq!(read(outside.path().join("a.txt")), "old a\n");
        assert_eq!(read(outside.path().join("old.txt")), "old\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_destination_folder_stops_and_undoes_the_rest() {
        let f = sample();
        write(&f.roots[0], "ro/x.txt", "new x\n");
        write(&f.roots[1], "ro/x.txt", "old x\n");
        let ro = f.roots[1].join("ro");
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        if !make_read_only(&ro) {
            return;
        }
        let outcome = run(&f, &plan, &|_, _| Fault::None);
        make_writable(&ro);
        let SyncOutcome::Stopped {
            reason: Some(reason),
            rollback,
            ..
        } = outcome
        else {
            panic!("not stopped: {outcome:?}");
        };
        assert!(reason.starts_with("ro/x.txt: "), "{reason}");
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(tree(&f.roots[1]), before);
    }

    #[test]
    fn a_source_file_changed_while_it_is_copied_is_refused_and_undone() {
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|p, path| {
            if p == Point::Before && path == "d/b.txt" {
                write(&f.roots[0], "d/b.txt", "changed\n");
            }
            Fault::None
        });
        let SyncOutcome::Stopped {
            reason: Some(reason),
            rollback,
            ..
        } = outcome
        else {
            panic!("not stopped: {outcome:?}");
        };
        assert_eq!(
            reason,
            format!("d/b.txt: {}", tr("folder_sync.err_changed"))
        );
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(tree(&f.roots[1]), before);
    }

    /// Makes `link` a junction (a directory reparse point) to `target`; whether the system
    /// allowed one, which needs no privilege but may be refused on a file system without them.
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
            && std::fs::symlink_metadata(link).is_ok()
    }

    /// A junction is a reparse point, not a folder of its own: a synchronization must leave it
    /// where it is rather than walk into it, copy what it points at, or delete it.
    #[cfg(windows)]
    #[test]
    fn junctions_are_never_followed_copied_or_deleted() {
        let f = folders();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.txt", "outside");
        if !junction(&f.roots[1].join("jdir"), outside.path())
            || !junction(&f.roots[0].join("sdir"), outside.path())
        {
            return;
        }
        let plan = make(&f, MIRROR);
        assert!(!plan.operations.is_empty());
        assert!(
            plan.operations
                .iter()
                .all(|o| o.action == Action::Conflict && o.reason == Reason::Link),
            "{:?}",
            ops(&plan)
        );
        run(&f, &plan, &|_, _| Fault::None);
        assert!(
            std::fs::symlink_metadata(f.roots[1].join("jdir")).is_ok(),
            "the junction in the destination was deleted"
        );
        assert!(
            std::fs::symlink_metadata(f.roots[0].join("sdir")).is_ok(),
            "the junction in the source was changed"
        );
        assert!(
            std::fs::symlink_metadata(f.roots[1].join("sdir")).is_err(),
            "the junction was copied"
        );
        assert_eq!(
            std::fs::read_to_string(outside.path().join("secret.txt")).unwrap(),
            "outside",
            "what the junction points at was changed"
        );
    }

    /// A file whose permissions stop it being read after the preview, on either side, is
    /// reported as one that cannot be read, and nothing changes. Made unreadable part way, the
    /// step that reaches it fails and what was done before it is undone.
    #[cfg(unix)]
    #[test]
    fn a_file_that_can_no_longer_be_read_stops_the_synchronization() {
        use std::os::unix::fs::PermissionsExt;
        let lock =
            |p: &Path| std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unlock =
            |p: &Path| std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap();
        for (side, rel) in [(0, "d/b.txt"), (1, "a.txt")] {
            let f = every_change();
            let before = state(&f.roots[1]);
            let plan = make(&f, MIRROR);
            let path = f.roots[side].join(rel);
            lock(&path);
            if std::fs::read(&path).is_ok() {
                // Run as an administrator, who reads it anyway.
                unlock(&path);
                return;
            }
            let outcome = run(&f, &plan, &|_, _| Fault::None);
            unlock(&path);
            assert_eq!(outcome.problem(), Some(Problem::ReadFailure), "{rel}");
            let SyncOutcome::NotApplied(_, errors) = outcome else {
                panic!("{rel}: applied");
            };
            assert_eq!(
                errors,
                [trf("folder_sync.err_unreadable", &[("path", rel.into())])]
            );
            let mut now = state(&f.roots[1]);
            // Its permissions were put back by hand above.
            if side == 1 {
                now.get_mut(rel).unwrap().2 = before[rel].2;
            }
            assert_eq!(now, before, "{rel}");
            assert!(unfinished(&f.journal).is_empty());
        }

        // Made unreadable once the changes are under way, before that file is read.
        // The journal records a copy only after its bytes are staged, so locking at
        // Recorded would be too late.
        let f = every_change();
        let before = state(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let source = f.roots[0].join("d/b.txt");
        let outcome = run(&f, &plan, &|point, path| {
            if point == Point::Before && path == "d/b.txt" {
                lock(&source);
            }
            Fault::None
        });
        unlock(&source);
        let SyncOutcome::Stopped { rollback, .. } = &outcome else {
            panic!("not stopped: {outcome:?}");
        };
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(state(&f.roots[1]), before);
        assert!(temporaries(&f.roots[1]).is_empty());
    }

    /// Windows refuses to read, replace or delete a file another program holds open without
    /// sharing. Such a file is reported as one that cannot be read, not as one that changed,
    /// and nothing is touched: the checks before the first change find it.
    #[cfg(windows)]
    #[test]
    fn a_destination_file_held_open_is_refused_before_anything_changes() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(f.roots[1].join("old.txt"))
            .unwrap();
        let outcome = run(&f, &plan, &|_, _| Fault::None);
        drop(held);
        assert_eq!(outcome.problem(), Some(Problem::ReadFailure));
        let SyncOutcome::NotApplied(_, errors) = outcome else {
            panic!("a file that cannot be read did not stop the synchronization");
        };
        assert_eq!(
            errors,
            [trf(
                "folder_sync.err_unreadable",
                &[("path", "old.txt".into())]
            )]
        );
        assert_eq!(tree(&f.roots[1]), before);
        assert!(unfinished(&f.journal).is_empty());
    }

    /// The same file held open only once the changes are under way: the step that reaches it
    /// fails, and what was done before it is undone.
    #[cfg(windows)]
    #[test]
    fn a_destination_file_held_open_part_way_stops_and_undoes_the_rest() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = sample();
        let before = tree(&f.roots[1]);
        let plan = make(&f, MIRROR);
        let held = std::cell::RefCell::new(None);
        // old.txt is deleted last, so the copies before it have to be undone
        let outcome = run(&f, &plan, &|point, path| {
            if point == Point::Before && path == "old.txt" {
                *held.borrow_mut() = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(f.roots[1].join("old.txt"))
                    .ok();
            }
            Fault::None
        });
        let opened = held.borrow_mut().take().is_some();
        assert!(opened, "the file could not be held open");
        assert_eq!(outcome.problem(), Some(Problem::WriteFailure));
        let SyncOutcome::Stopped {
            reason: Some(reason),
            rollback,
            ..
        } = outcome
        else {
            panic!("not stopped");
        };
        assert!(reason.starts_with("old.txt: "), "{reason}");
        assert!(rollback.complete(), "{:?}", rollback.failed);
        assert_eq!(tree(&f.roots[1]), before);
    }

    /// A folder just under the old limit still cannot hold a file: the name of the temporary
    /// copy counts towards it too. This band is what a length check on the folder alone would
    /// let through.
    #[cfg(windows)]
    #[test]
    fn a_folder_just_under_the_old_windows_limit_can_still_be_copied_into() {
        let f = folders();
        // Long enough that the folder itself fits but a file made in it does not.
        let room = 233usize.saturating_sub(f.roots[0].as_os_str().len() + 1);
        let rel = format!("{}/f.txt", "d".repeat(room.max(1)));
        write(
            &f.roots[0],
            &rel,
            "deep
",
        );
        let full = f.roots[0].join(&rel);
        let folder = full.parent().unwrap().as_os_str().len();
        assert!(
            (224..260).contains(&folder),
            "{folder} characters is not in the band"
        );
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|_, _| Fault::None);
        assert!(
            matches!(outcome, SyncOutcome::Applied { .. }),
            "a folder near the limit was not copied into: {outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(f.roots[1].join(&rel)).unwrap(),
            "deep
"
        );
    }

    /// Paths longer than the old 260-character Windows limit are copied and deleted like any
    /// other, since every path goes to the system in its extended form.
    #[cfg(windows)]
    #[test]
    fn a_path_past_the_old_windows_limit_is_copied_then_deleted() {
        let f = folders();
        let deep: Vec<String> = (0..10)
            .map(|i| format!("a-directory-with-a-rather-long-name-{i:02}"))
            .collect();
        let rel = format!("{}/file.txt", deep.join("/"));
        write(
            &f.roots[0],
            &rel,
            "deep
",
        );
        let full = f.roots[0].join(&rel);
        assert!(
            full.as_os_str().len() > 260,
            "{} characters is not past the limit",
            full.as_os_str().len()
        );
        let plan = make(&f, MIRROR);
        let outcome = run(&f, &plan, &|_, _| Fault::None);
        assert!(
            matches!(outcome, SyncOutcome::Applied { .. }),
            "the long path was not copied: {outcome:?}"
        );
        let copied = f.roots[1].join(&rel);
        assert_eq!(
            std::fs::read_to_string(&copied).unwrap(),
            "deep
"
        );

        std::fs::remove_file(&full).unwrap();
        let plan = make(&f, MIRROR);
        assert!(
            matches!(
                run(&f, &plan, &|_, _| Fault::None),
                SyncOutcome::Applied { .. }
            ),
            "the long path was not deleted"
        );
        assert!(!copied.exists(), "the long path is still there");
    }

    #[test]
    fn a_full_compare_keeps_the_sha256_of_a_small_file() {
        let f = folders();
        let text = b"same-bytes\n";
        write(&f.roots[0], "a.txt", std::str::from_utf8(text).unwrap());
        write(&f.roots[1], "a.txt", std::str::from_utf8(text).unwrap());
        let big = vec![b'a'; 256 * 1024 + 1];
        std::fs::write(f.roots[0].join("big.bin"), &big).unwrap();
        std::fs::write(f.roots[1].join("big.bin"), &big).unwrap();
        let items = scan(&f.roots);
        use sha2::Digest;
        let want = crate::core::fsutil::hex(&sha2::Sha256::digest(text));
        let small = items.iter().find(|it| it.name == "a.txt").unwrap();
        assert_eq!(small.byte_sha256[0].as_deref(), Some(want.as_str()));
        assert_eq!(small.byte_sha256[0], small.byte_sha256[1]);
        let large = items.iter().find(|it| it.name == "big.bin").unwrap();
        assert_eq!(large.byte_sha256, [None, None, None]);
    }

    /// Mode 0 makes a fresh read fail. A settled file still plans from the compare's digest.
    #[cfg(unix)]
    #[test]
    fn a_plan_reuses_the_compare_hash_when_the_file_can_no_longer_be_read() {
        use std::os::unix::fs::PermissionsExt;
        let f = folders();
        write(&f.roots[0], "same.txt", "same\n");
        write(&f.roots[1], "same.txt", "same\n");
        write(&f.roots[0], "diff.txt", "left\n");
        write(&f.roots[1], "diff.txt", "right\n");
        let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for root in &f.roots {
            for name in ["same.txt", "diff.txt"] {
                std::fs::File::options()
                    .write(true)
                    .open(root.join(name))
                    .unwrap()
                    .set_modified(old)
                    .unwrap();
            }
        }
        let compared_at = SystemTime::now();
        let items = scan(&f.roots);
        let (root_clocks, root_devs) = probe_compare_roots(&f.roots, [true, true], compared_at);
        for root in &f.roots {
            for name in ["same.txt", "diff.txt"] {
                std::fs::set_permissions(root.join(name), std::fs::Permissions::from_mode(0o000))
                    .unwrap();
            }
        }
        let scope = Scope {
            complete: true,
            content_checked: false,
            compared_at: Some(compared_at),
            root_clocks,
            root_devs,
            ..Scope::default()
        };
        let plan = plan(&items, &f.roots, MIRROR, scope, &AtomicBool::new(false)).unwrap();
        assert!(
            plan.operations
                .iter()
                .all(|o| o.reason != Reason::Unreadable),
            "the plan read the files again: {:?}",
            ops(&plan)
        );
        assert_eq!(plan.estimate.replaces, 1);
        assert_eq!(plan.estimate.copies, 0);
        let replaced = plan
            .operations
            .iter()
            .find(|o| o.action == Action::Replace)
            .unwrap();
        assert_eq!(replaced.path, "diff.txt");
        assert_ne!(replaced.source.sha256, replaced.destination.sha256);
    }

    /// Putting the modification time back after a same-size rewrite must not reuse the compare
    /// digest. The change time moved, so the plan reads the new bytes.
    #[cfg(unix)]
    #[test]
    fn a_same_size_edit_that_puts_the_time_back_is_read_again() {
        let f = folders();
        write(&f.roots[0], "same.txt", "same\n");
        write(&f.roots[1], "same.txt", "same\n");
        let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for root in &f.roots {
            std::fs::File::options()
                .write(true)
                .open(root.join("same.txt"))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let compared_at = SystemTime::now();
        let items = scan(&f.roots);
        let (root_clocks, root_devs) = probe_compare_roots(&f.roots, [true, true], compared_at);
        let dest = f.roots[1].join("same.txt");
        std::fs::write(&dest, "SAME\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&dest)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let scope = Scope {
            complete: true,
            content_checked: false,
            compared_at: Some(compared_at),
            root_clocks,
            root_devs,
            ..Scope::default()
        };
        let plan = plan(&items, &f.roots, MIRROR, scope, &AtomicBool::new(false)).unwrap();
        assert_eq!(plan.estimate.replaces, 1, "{:?}", ops(&plan));
        let replaced = plan
            .operations
            .iter()
            .find(|o| o.action == Action::Replace)
            .unwrap();
        assert_eq!(replaced.path, "same.txt");
        assert_ne!(replaced.source.sha256, replaced.destination.sha256);
    }

    /// An edit in the same tick of the file system's clock as the change before it leaves the
    /// change time as it was. The compare's digest is not used when the file had just changed
    /// as the compare ran, and still is when that was long before.
    #[cfg(unix)]
    #[test]
    fn an_edit_in_the_tick_of_the_last_change_is_read_again() {
        let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let write_old = |path: &Path, text: &str| {
            std::fs::write(path, text).unwrap();
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(old).unwrap();
        };
        for content_checked in [false, true] {
            for (after, replaces) in [(0, 1), (10, 0)] {
                let f = folders();
                for root in &f.roots {
                    write_old(&root.join("same.txt"), "same\n");
                }
                let mut items = scan(&f.roots);
                write_old(&f.roots[1].join("same.txt"), "SAME\n");
                let item = items.iter_mut().find(|it| it.name == "same.txt").unwrap();
                let md = std::fs::metadata(f.roots[1].join("same.txt")).unwrap();
                item.ctime[1] = super::super::folder::change_time(&md);
                assert!(item.ctime[1].is_some());
                let compared_at = SystemTime::now() + std::time::Duration::from_secs(after);
                let (root_clocks, root_devs) =
                    probe_compare_roots(&f.roots, [true, true], compared_at);
                let scope = Scope {
                    complete: true,
                    content_checked,
                    compared_at: Some(compared_at),
                    root_clocks,
                    root_devs,
                    ..Scope::default()
                };
                let plan = plan(&items, &f.roots, MIRROR, scope, &AtomicBool::new(false)).unwrap();
                assert_eq!(
                    plan.estimate.replaces, replaces,
                    "compared {after} s after the change, contents checked: {content_checked}"
                );
            }
        }
    }

    /// A plan reads every path's metadata and every folder's names ahead, the folders in
    /// parallel (from one listing each on macOS and Windows). What it reads has to be what it
    /// would read path by path: the same precondition for every path, missing ones and links
    /// included, and the same names and spellings.
    #[test]
    fn a_plan_reads_ahead_what_it_would_read_path_by_path() {
        let f = folders();
        let (l, r) = (&f.roots[0], &f.roots[1]);
        for root in [l, r] {
            write(root, "same.txt", "same");
            write(root, ".hidden", "h");
        }
        write(l, "changed.txt", "left");
        write(r, "changed.txt", "the right side");
        write(l, "only-left.txt", "l");
        write(r, "only-right.txt", "r");
        write(l, "d/e/deep.txt", "deep");
        write(r, "d/e/deep.txt", "deeper");
        write(l, "Case.txt", "c");
        write(r, "case.txt", "c");
        #[cfg(unix)]
        for root in [l, r] {
            std::os::unix::fs::symlink("same.txt", root.join("link.txt")).unwrap();
        }
        let items = scan(&f.roots);
        let (meta, mut names) = prefetch_meta(&items, &f.roots, 0, 1);
        assert!(
            names.listed.contains_key(&l.join("d").join("e")),
            "the folders were listed ahead"
        );
        assert_eq!(meta.len(), 2 * items.len());
        let mut fresh = Names::default();
        for (path, before) in meta.iter() {
            let shown = path.display();
            let now = Precondition::read(path, false);
            assert_eq!(format!("{before:?}"), format!("{now:?}"), "{shown}");
            assert_eq!(names.exact(path), fresh.exact(path), "{shown}");
            assert_eq!(names.spelling(path), fresh.spelling(path), "{shown}");
        }
        let missing = meta.iter().filter(|(_, p)| p.kind == Kind::Missing).count();
        assert!(missing >= 2, "only-left.txt and only-right.txt");
    }
}
