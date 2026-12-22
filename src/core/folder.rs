//! Folder comparison (2-way and 3-way) and folder merge operations.

use super::diff::{DiffOptions, Normalizer};
use super::filter::FileFilter;
use super::folder_statistics::{ChangeStats, FileStatistics, Measured, ThreeWayStats, Unit};
use super::{comments, prettify, text};
use crate::i18n::tr;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum CompareMethod {
    FullContents,
    QuickContents,
    BinaryContents,
    Date,
    DateSize,
    Size,
}

impl CompareMethod {
    pub const ALL: [CompareMethod; 6] = [
        CompareMethod::FullContents,
        CompareMethod::QuickContents,
        CompareMethod::BinaryContents,
        CompareMethod::Date,
        CompareMethod::DateSize,
        CompareMethod::Size,
    ];

    pub fn key(self) -> &'static str {
        match self {
            CompareMethod::FullContents => "method.full",
            CompareMethod::QuickContents => "method.quick",
            CompareMethod::BinaryContents => "method.binary",
            CompareMethod::Date => "method.date",
            CompareMethod::DateSize => "method.datesize",
            CompareMethod::Size => "method.size",
        }
    }

    /// Whether an Identical result means the file bytes match, so a sync plan can skip hashing
    /// a pair whose size and time still match the compare. Only quick and binary compares prove
    /// that: a full compare can call files identical after decoding, document extraction, or
    /// ignore options while the bytes still differ.
    pub fn trusts_identical_bytes(self) -> bool {
        matches!(
            self,
            CompareMethod::QuickContents | CompareMethod::BinaryContents
        )
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct FolderOptions {
    pub method: CompareMethod,
    pub recursive: bool,
    pub include_unique_subfolders: bool,
    pub skip_hidden: bool,
    /// Tolerance for date comparisons (FAT file systems store 2 second precision).
    pub time_tolerance_secs: u64,
    pub threads: usize,
    /// Full contents: JSON, XML, TOML and YAML files that read as the same structure are
    /// identical, however their text differs. Left out while off, so the policy digest of reviews
    /// saved before it existed stays the same.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub structured: bool,
}

impl Default for FolderOptions {
    fn default() -> Self {
        FolderOptions {
            method: CompareMethod::FullContents,
            recursive: true,
            include_unique_subfolders: true,
            skip_hidden: false,
            time_tolerance_secs: 2,
            threads: 0,
            structured: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CmpStatus {
    Identical,
    Different,
    Unique,
    Error,
    /// Folder whose contents were not compared (non-recursive mode), or a file left over when
    /// the comparison was stopped.
    NotCompared,
    /// File on every side whose comparison has not finished yet.
    Pending,
}

#[derive(Clone, Debug)]
pub struct DirItem {
    pub rel_dir: String,
    pub name: String,
    pub is_dir: bool,
    pub exists: [bool; 3],
    pub size: [Option<u64>; 3],
    pub mtime: [Option<SystemTime>; 3],
    /// Change time from the listing. A sync plan re-reads a file when this moved, so a
    /// same-size rewrite that puts the modification time back is not reused. `None` where
    /// the listing has no change time.
    pub ctime: [Option<SystemTime>; 3],
    pub status: CmpStatus,
    /// Three-way: index of the pane that differs from the other two.
    pub diff_side: Option<usize>,
    pub binary: bool,
    pub error: Option<String>,
    pub depth: usize,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// SHA-256 of the raw bytes read on this side during a full compare, for a file small
    /// enough to hash then. A sync plan reuses it while the size, modification time, and
    /// change time still match, instead of reading the file again. Empty when this side was
    /// not read in full.
    pub byte_sha256: [Option<String>; 3],
    /// The file's change statistics and their provenance, once measured.
    pub change_stats: Option<Arc<Measured>>,
}

impl DirItem {
    /// The file's change statistics, once measured.
    pub fn statistics(&self) -> Option<&FileStatistics> {
        self.change_stats.as_deref().map(|m| &m.stats)
    }

    pub fn rel_path(&self) -> String {
        if self.rel_dir.is_empty() {
            self.name.clone()
        } else {
            format!("{}/{}", self.rel_dir, self.name)
        }
    }

    pub fn ext(&self) -> String {
        if self.is_dir {
            return String::new();
        }
        Path::new(&self.name)
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    pub fn path(&self, root: &Path) -> PathBuf {
        let mut p = root.to_path_buf();
        for part in self.rel_path().split('/') {
            p.push(part);
        }
        p
    }
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub abort: AtomicBool,
    pub current: Mutex<String>,
    /// Collects every item and result for `take_updates`, so a view can show them while the
    /// comparison runs.
    pub live: bool,
    /// Compute bounded magnitude summaries as part of this scan.
    pub statistics: bool,
    /// Reuse already-computed extracted text results without extra alignment.
    pub statistics_reuse_only: bool,
    updates: Mutex<Updates>,
}

impl Progress {
    pub fn live() -> Progress {
        Progress {
            live: true,
            ..Default::default()
        }
    }

    /// Items found and files compared since the last call.
    pub fn take_updates(&self) -> Updates {
        std::mem::take(&mut *self.updates.lock().unwrap())
    }
}

#[derive(Default)]
pub struct Updates {
    /// New items in index order. Their `children` are empty: each item is a child of its
    /// `parent`, which came earlier.
    pub items: Vec<DirItem>,
    pub results: Vec<Outcome>,
}

impl Updates {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.results.is_empty()
    }
}

/// Result of one file comparison.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub index: usize,
    pub status: CmpStatus,
    /// Three-way: the pane that differs from the other two.
    pub diff_side: Option<usize>,
    pub binary: bool,
    pub error: Option<String>,
    /// See [`DirItem::byte_sha256`].
    pub byte_sha256: [Option<String>; 3],
    pub change_stats: Option<Arc<Measured>>,
}

impl Outcome {
    pub fn apply(self, items: &mut [DirItem]) {
        let it = &mut items[self.index];
        it.status = self.status;
        it.diff_side = self.diff_side;
        it.binary = self.binary;
        it.error = self.error;
        it.byte_sha256 = self.byte_sha256;
        it.change_stats = self.change_stats;
    }
}

/// Files waiting for a compare worker, filled while the folders are still being scanned.
#[derive(Default)]
struct Queue {
    state: Mutex<(VecDeque<(usize, DirItem)>, bool)>,
    ready: Condvar,
}

impl Queue {
    fn close(&self) {
        self.state.lock().unwrap().1 = true;
        self.ready.notify_all();
    }

    /// Queues every file from one listing under one lock. Wakes every worker when more
    /// than one is waiting, so they share the batch instead of taking it one wakeup at a time.
    fn push_many(&self, jobs: Vec<(usize, DirItem)>) {
        let n = jobs.len();
        if n == 0 {
            return;
        }
        self.state.lock().unwrap().0.extend(jobs);
        if n == 1 {
            self.ready.notify_one();
        } else {
            self.ready.notify_all();
        }
    }

    /// Next file, or `None` once the queue is closed and empty.
    fn pop(&self) -> Option<(usize, DirItem)> {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some(job) = state.0.pop_front() {
                return Some(job);
            }
            if state.1 {
                return None;
            }
            state = self.ready.wait(state).unwrap();
        }
    }
}

struct Entry {
    name: String,
    is_dir: bool,
    special: bool,
    size: u64,
    mtime: Option<SystemTime>,
    /// Change time. `None` on Windows, whose directory enumeration does not report one.
    ctime: Option<SystemTime>,
    /// Volume of this entry, from the same listing that found it. An ordinary file or folder
    /// matches `stat`. Only the macOS listing test reads it.
    #[cfg_attr(not(all(test, target_os = "macos")), allow(dead_code))]
    device: Option<u64>,
}

pub(super) fn is_hidden(e: &std::fs::DirEntry) -> bool {
    let dotted = e.file_name().to_string_lossy().starts_with('.');
    // Windows also marks a file hidden with an attribute, whatever its name.
    #[cfg(windows)]
    if !dotted {
        use std::os::windows::fs::MetadataExt;
        if let Ok(m) = e.metadata() {
            return m.file_attributes() & 0x2 != 0;
        }
    }
    dotted
}

/// Start of the name of the folder a folder merge keeps its undo copies in, at the top of the
/// merged folder. Scans leave such folders out there, so a merge never deletes copies kept after
/// a failed undo.
pub const UNDO_PREFIX: &str = ".oxidemerge-undo-";

/// How many files to publish at once. A live view still sees the first files while the
/// rest of a large directory is listed, without a lock for every file.
const LIST_BATCH: usize = 64;

/// Items and files gathered from one directory, published together.
#[derive(Default)]
struct Listed {
    items: Vec<DirItem>,
    jobs: Vec<(usize, DirItem)>,
}

impl Listed {
    fn full(&self) -> bool {
        self.jobs.len() >= LIST_BATCH || self.items.len() >= LIST_BATCH
    }

    /// The view receives the items before any of their files is queued, so a result cannot
    /// arrive for a row the view has not seen.
    fn flush(&mut self, progress: &Progress, queue: &Queue) {
        if progress.live && !self.items.is_empty() {
            progress
                .updates
                .lock()
                .unwrap()
                .items
                .append(&mut self.items);
        } else {
            self.items.clear();
        }
        if self.jobs.is_empty() {
            return;
        }
        progress.total.fetch_add(self.jobs.len(), Ordering::Relaxed);
        queue.push_many(std::mem::take(&mut self.jobs));
    }
}

/// The entries of `dir`, the top of a compared folder when `top`.
fn list_dir(dir: &Path, skip_hidden: bool, top: bool) -> std::io::Result<Vec<Entry>> {
    #[cfg(windows)]
    {
        list_dir_windows(dir, skip_hidden, top)
    }
    #[cfg(target_os = "macos")]
    {
        match list_dir_macos(dir, skip_hidden, top) {
            Err(e) if bulk_list_unsupported(&e) => list_dir_portable(dir, skip_hidden, top),
            other => other,
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        list_dir_portable(dir, skip_hidden, top)
    }
}

/// Directory listing through `read_dir`. Each entry's metadata is a separate call.
#[cfg(not(windows))]
fn list_dir_portable(dir: &Path, skip_hidden: bool, top: bool) -> std::io::Result<Vec<Entry>> {
    let rd = std::fs::read_dir(dir)?;
    let mut v = Vec::new();
    for e in rd {
        let e = e?;
        let undo_copies = top
            && e.file_name().to_string_lossy().starts_with(UNDO_PREFIX)
            && e.file_type().is_ok_and(|t| t.is_dir());
        if (skip_hidden && is_hidden(&e)) || undo_copies {
            continue;
        }
        let name = e.file_name().into_string().map_err(|name| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("cannot represent filename as Unicode: {name:?}"),
            )
        })?;
        let md = e.metadata()?;
        if md.file_type().is_symlink() {
            // A link is listed as a file, not walked into, and compared by what it points to:
            // its size and date are the target's, as the compare reads it and a refresh
            // finds them. A link to anything but a file (or to nothing) cannot be compared.
            v.push(link_entry(dir, name));
            continue;
        }
        v.push(Entry {
            name,
            is_dir: md.is_dir(),
            special: !md.is_dir() && !md.is_file(),
            size: if md.is_dir() { 0 } else { md.len() },
            mtime: md.modified().ok(),
            ctime: change_time(&md),
            device: Some(std::os::unix::fs::MetadataExt::dev(&md)),
        });
    }
    Ok(v)
}

/// A symbolic link listed as the file it points at, matching [`list_dir_portable`]. A link to
/// anything but a file, or to nothing, cannot be compared.
#[cfg(not(windows))]
fn link_entry(dir: &Path, name: String) -> Entry {
    let target = std::fs::metadata(dir.join(&name))
        .ok()
        .filter(|t| t.is_file());
    Entry {
        name,
        is_dir: false,
        special: target.is_none(),
        size: target.as_ref().map_or(0, |t| t.len()),
        mtime: target.as_ref().and_then(|t| t.modified().ok()),
        ctime: target.as_ref().and_then(change_time),
        device: None,
    }
}

/// `getattrlistbulk` is missing or this file system refuses it. The caller lists with `stat`.
#[cfg(target_os = "macos")]
fn bulk_list_unsupported(err: &std::io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(code)
            if code == libc::ENOTSUP || code == libc::EOPNOTSUPP || code == libc::ENOTTY
    )
}

/// Directory listing from `getattrlistbulk`. One call returns the name, type, size, modification
/// time and change time of many entries. A symbolic link is still resolved on its own: the
/// compare uses the target's size and time, and the bulk call describes the link itself.
#[cfg(target_os = "macos")]
fn list_dir_macos(dir: &Path, skip_hidden: bool, top: bool) -> std::io::Result<Vec<Entry>> {
    let mut v = Vec::new();
    for entry in bulk_entries(dir)? {
        let hidden = entry.name.starts_with('.');
        let undo = top && entry.is_dir && entry.name.starts_with(UNDO_PREFIX);
        if (skip_hidden && hidden) || undo || entry.name == "." || entry.name == ".." {
            continue;
        }
        if entry.symlink {
            v.push(link_entry(dir, entry.name));
        } else {
            v.push(Entry {
                name: entry.name,
                is_dir: entry.is_dir,
                special: entry.special,
                size: entry.size,
                mtime: entry.mtime,
                ctime: entry.ctime,
                device: entry.device,
            });
        }
    }
    Ok(v)
}

#[cfg(target_os = "macos")]
fn bulk_entries(dir: &Path) -> std::io::Result<Vec<BulkParsed>> {
    use std::os::unix::io::AsRawFd;
    /// Not in the libc crate. Placed immediately after `ATTR_CMN_RETURNED_ATTRS` in the buffer.
    const ATTR_CMN_ERROR: u32 = 0x2000_0000;
    /// `enum vtype` in `<sys/vnode.h>`.
    const VREG: u32 = 1;
    const VDIR: u32 = 2;
    const VLNK: u32 = 5;

    let file = std::fs::File::open(dir)?;
    let mut list = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_ERROR
            | libc::ATTR_CMN_NAME
            | libc::ATTR_CMN_DEVID
            | libc::ATTR_CMN_OBJTYPE
            | libc::ATTR_CMN_MODTIME
            | libc::ATTR_CMN_CHGTIME,
        volattr: 0,
        dirattr: 0,
        fileattr: libc::ATTR_FILE_DATALENGTH,
        forkattr: 0,
    };
    // The record length is 8-byte aligned, so the buffer is too.
    let mut buf = vec![0u64; 8 * 1024];
    let mut v = Vec::new();
    loop {
        // SAFETY: `file` is a directory opened for reading, `list` is a filled attrlist, and
        // `buf` is writable for its whole length. The call only reads the directory and writes
        // that buffer.
        let n = unsafe {
            libc::getattrlistbulk(
                file.as_raw_fd(),
                &mut list as *mut libc::attrlist as *mut libc::c_void,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len() * std::mem::size_of::<u64>(),
                0,
            )
        };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            if err.raw_os_error() == Some(libc::ERANGE) && buf.len() < 1024 * 1024 / 8 {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            return Err(err);
        }
        if n == 0 {
            break;
        }
        // SAFETY: `buf` is live and this slice covers it. Parsing stays inside each record's
        // declared length and rejects a record that runs off the end.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr() as *const u8,
                buf.len() * std::mem::size_of::<u64>(),
            )
        };
        let mut at = 0usize;
        for _ in 0..n {
            let (next, entry) = parse_bulk_entry(bytes, at, ATTR_CMN_ERROR, VREG, VDIR, VLNK)?;
            at = next;
            if let Some(entry) = entry {
                v.push(entry);
            }
        }
    }
    Ok(v)
}

#[cfg(target_os = "macos")]
struct BulkParsed {
    name: String,
    is_dir: bool,
    symlink: bool,
    special: bool,
    size: u64,
    mtime: Option<SystemTime>,
    ctime: Option<SystemTime>,
    device: Option<u64>,
}

/// One directory entry as a sync plan needs it: the link itself, not the file it points at.
#[cfg(any(windows, target_os = "macos"))]
pub(super) struct PlanEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_file: bool,
    /// Tests check that a link stayed a link. A plan stats every non-file the same way.
    #[cfg_attr(not(test), expect(dead_code))]
    pub is_link: bool,
    pub size: u64,
    pub mtime: Option<SystemTime>,
    /// Change time from the listing. `None` when the enumeration does not report one.
    pub ctime: Option<SystemTime>,
    pub device: Option<u64>,
}

/// Lists `dir` for a sync plan. Unlike [`list_dir`], a symbolic link stays a link, hidden names
/// are included, and each file carries its device id.
#[cfg(target_os = "macos")]
pub(super) fn list_for_plan(dir: &Path) -> std::io::Result<Vec<PlanEntry>> {
    Ok(bulk_entries(dir)?
        .into_iter()
        .filter(|e| e.name != "." && e.name != "..")
        .map(|e| PlanEntry {
            name: e.name,
            is_dir: e.is_dir,
            is_file: !e.is_dir && !e.symlink && !e.special,
            is_link: e.symlink,
            size: e.size,
            mtime: e.mtime,
            ctime: e.ctime,
            device: e.device,
        })
        .collect())
}

/// One `getattrlistbulk` record at `at` in `buf`: the index of the next record, and the entry
/// when it has a name and no per-entry error.
#[cfg(target_os = "macos")]
fn parse_bulk_entry(
    buf: &[u8],
    at: usize,
    attr_error: u32,
    vreg: u32,
    vdir: u32,
    vlnk: u32,
) -> std::io::Result<(usize, Option<BulkParsed>)> {
    let invalid = |why: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, why);
    let length = buf
        .get(at..at + 4)
        .ok_or_else(|| invalid("directory record is short"))?;
    let length = u32::from_ne_bytes(length.try_into().unwrap()) as usize;
    if length < 4 || at.checked_add(length).is_none_or(|end| end > buf.len()) {
        return Err(invalid("directory record length is wrong"));
    }
    let rec = &buf[at..at + length];
    let mut i = 4usize;
    let read_u32 = |i: &mut usize| -> std::io::Result<u32> {
        let end = i
            .checked_add(4)
            .filter(|end| *end <= rec.len())
            .ok_or_else(|| invalid("attribute truncated"))?;
        let n = u32::from_ne_bytes(rec[*i..end].try_into().unwrap());
        *i = end;
        Ok(n)
    };
    let read_i64 = |i: &mut usize| -> std::io::Result<i64> {
        let end = i
            .checked_add(8)
            .filter(|end| *end <= rec.len())
            .ok_or_else(|| invalid("attribute truncated"))?;
        let n = i64::from_ne_bytes(rec[*i..end].try_into().unwrap());
        *i = end;
        Ok(n)
    };
    // attribute_set_t: five attrgroup_t values. commonattr is first, fileattr fourth.
    let common = read_u32(&mut i)?;
    let _vol = read_u32(&mut i)?;
    let _dir = read_u32(&mut i)?;
    let fileattr = read_u32(&mut i)?;
    let _fork = read_u32(&mut i)?;
    let mut error = 0u32;
    if common & attr_error != 0 {
        error = read_u32(&mut i)?;
    }
    let name = if common & libc::ATTR_CMN_NAME != 0 {
        let offset = read_u32(&mut i)? as i32;
        let name_len = read_u32(&mut i)? as usize;
        // The offset is from the start of the attrreference, which begins 8 bytes back.
        let base = i - 8;
        let start = (base as i64 + offset as i64) as usize;
        let end = start.saturating_add(name_len).min(rec.len());
        if start >= rec.len() || end < start {
            return Err(invalid("file name is outside the directory record"));
        }
        let raw = &rec[start..end];
        let raw = raw.strip_suffix(&[0]).unwrap_or(raw);
        Some(String::from_utf8(raw.to_vec()).map_err(|_| invalid("file name is not Unicode"))?)
    } else {
        None
    };
    if error != 0 {
        return Err(std::io::Error::from_raw_os_error(error as i32));
    }
    let device = if common & libc::ATTR_CMN_DEVID != 0 {
        Some(u64::from(read_u32(&mut i)?))
    } else {
        None
    };
    let Some(name) = name else {
        return Ok((at + length, None));
    };
    let obj = if common & libc::ATTR_CMN_OBJTYPE != 0 {
        read_u32(&mut i)?
    } else {
        0
    };
    let mtime = if common & libc::ATTR_CMN_MODTIME != 0 {
        let sec = read_i64(&mut i)?;
        let nsec = read_i64(&mut i)?;
        (sec >= 0 && (0..1_000_000_000).contains(&nsec))
            .then(|| SystemTime::UNIX_EPOCH + std::time::Duration::new(sec as u64, nsec as u32))
    } else {
        None
    };
    // Bit order places the change time immediately after the modification time.
    let ctime = if common & libc::ATTR_CMN_CHGTIME != 0 {
        let sec = read_i64(&mut i)?;
        let nsec = read_i64(&mut i)?;
        (sec >= 0 && (0..1_000_000_000).contains(&nsec))
            .then(|| SystemTime::UNIX_EPOCH + std::time::Duration::new(sec as u64, nsec as u32))
    } else {
        None
    };
    let size = if fileattr & libc::ATTR_FILE_DATALENGTH != 0 {
        read_i64(&mut i)?.max(0) as u64
    } else {
        0
    };
    let is_dir = obj == vdir;
    let symlink = obj == vlnk;
    Ok((
        at + length,
        Some(BulkParsed {
            name,
            is_dir,
            symlink,
            special: !is_dir && obj != vreg && !symlink,
            size: if is_dir { 0 } else { size },
            mtime,
            ctime,
            device,
        }),
    ))
}

/// Name-surrogate reparse tag, the bit Rust uses to treat a directory entry as a link.
#[cfg(windows)]
const NAME_SURROGATE: u32 = 0x2000_0000;

#[cfg(windows)]
fn filetime_to_system(ft: windows_sys::Win32::Foundation::FILETIME) -> Option<SystemTime> {
    use std::time::Duration;
    let ticks = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    if ticks == 0 {
        return None;
    }
    const TICKS_PER_SEC: u64 = 10_000_000;
    // Seconds from 1601-01-01 to 1970-01-01.
    const UNIX_EPOCH_SECS: u64 = 11_644_473_600;
    let secs = ticks / TICKS_PER_SEC;
    let nanos = ((ticks % TICKS_PER_SEC) * 100) as u32;
    secs.checked_sub(UNIX_EPOCH_SECS)
        .map(|secs| SystemTime::UNIX_EPOCH + Duration::new(secs, nanos))
}

#[cfg(windows)]
fn decode_name(buf: &[u16]) -> std::io::Result<Option<String>> {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let raw = &buf[..end];
    if raw.is_empty() || raw == [u16::from(b'.')] || raw == [u16::from(b'.'), u16::from(b'.')] {
        return Ok(None);
    }
    String::from_utf16(raw).map(Some).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("cannot represent filename as Unicode: {raw:?}"),
        )
    })
}

/// One name from `FindFirstFileEx`, before hidden files and links are sorted out.
#[cfg(windows)]
struct Found {
    name: String,
    attrs: u32,
    tag: u32,
    size: u64,
    mtime: Option<SystemTime>,
}

/// Every entry of `dir` except `.` and `..`. Size and write time come from the enumeration.
#[cfg(windows)]
fn find_entries(dir: &Path) -> std::io::Result<Vec<Found>> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
        FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW,
    };

    struct Find(windows_sys::Win32::Foundation::HANDLE);
    impl Drop for Find {
        fn drop(&mut self) {
            // SAFETY: the handle was opened by FindFirstFileExW and is not the invalid sentinel.
            unsafe { FindClose(self.0) };
        }
    }

    let pattern = super::fsutil::windows_path(&dir.join("*"));
    // SAFETY: WIN32_FIND_DATAW is plain integers and arrays; all zeroes is a valid empty record
    // before FindFirstFileExW fills it.
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    // SAFETY: `pattern` is NUL-terminated and outlives the call; `data` is a writable record
    // of the size the call fills. FindExInfoBasic skips the short name, which is not used.
    let handle = unsafe {
        FindFirstFileExW(
            pattern.as_ptr(),
            FindExInfoBasic,
            &mut data as *mut WIN32_FIND_DATAW as *mut _,
            FindExSearchNameMatch,
            std::ptr::null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        // SAFETY: the call just failed, so the last error belongs to it.
        let err = unsafe { GetLastError() };
        return Err(std::io::Error::from_raw_os_error(err as i32));
    }
    let find = Find(handle);
    let mut v = Vec::new();
    loop {
        if let Some(name) = decode_name(&data.cFileName)? {
            let size = ((data.nFileSizeHigh as u64) << 32) | data.nFileSizeLow as u64;
            v.push(Found {
                name,
                attrs: data.dwFileAttributes,
                tag: data.dwReserved0,
                size,
                mtime: filetime_to_system(data.ftLastWriteTime),
            });
        }
        // SAFETY: `find.0` is an open search and `data` is the record it writes.
        if unsafe { FindNextFileW(find.0, &mut data) } == 0 {
            // SAFETY: FindNextFileW just failed, so the last error belongs to it.
            let err = unsafe { GetLastError() };
            if err == ERROR_NO_MORE_FILES {
                break;
            }
            return Err(std::io::Error::from_raw_os_error(err as i32));
        }
    }
    Ok(v)
}

/// Volume serial of the directory `dir`: the number a file in that directory reports. The
/// directory is opened once and followed when it is a mount point, so the serial is the volume
/// the files are on. `None` when the volume does not say.
#[cfg(windows)]
pub(super) fn volume_serial(dir: &Path) -> Option<u64> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, FILE_FLAG_BACKUP_SEMANTICS,
    };
    // Backup semantics opens a directory. Leaving the reparse point closed follows a mount,
    // which is the volume of the files inside it.
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(0x7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)
        .ok()?;
    let mut info = std::mem::MaybeUninit::uninit();
    // SAFETY: `file` is open and the system fills the output on success.
    let info = unsafe {
        if GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) == 0 {
            return None;
        }
        info.assume_init()
    };
    Some(u64::from(info.dwVolumeSerialNumber))
}

/// Directory listing from `FindFirstFileEx`. The enumeration already carries the size, the
/// write time and the attributes, so an ordinary file or folder costs no further call.
/// A reparse point (a link or a junction) still goes through `metadata`, which is what
/// decides whether it is compared as the file it points at.
#[cfg(windows)]
fn list_dir_windows(dir: &Path, skip_hidden: bool, top: bool) -> std::io::Result<Vec<Entry>> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
        FILE_ATTRIBUTE_REPARSE_POINT,
    };

    fn from_reparse(dir: &Path, name: String) -> std::io::Result<Entry> {
        let path = dir.join(&name);
        let md = std::fs::symlink_metadata(&path)?;
        if md.file_type().is_symlink() {
            let target = std::fs::metadata(&path).ok().filter(|t| t.is_file());
            return Ok(Entry {
                name,
                is_dir: false,
                special: target.is_none(),
                size: target.as_ref().map_or(0, |t| t.len()),
                mtime: target.and_then(|t| t.modified().ok()),
                ctime: None,
                device: None,
            });
        }
        Ok(Entry {
            name,
            is_dir: md.is_dir(),
            special: !md.is_dir() && !md.is_file(),
            size: if md.is_dir() { 0 } else { md.len() },
            mtime: md.modified().ok(),
            ctime: None,
            device: None,
        })
    }

    let mut v = Vec::new();
    for e in find_entries(dir)? {
        let reparse = e.attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        let is_dir =
            e.attrs & FILE_ATTRIBUTE_DIRECTORY != 0 && !(reparse && e.tag & NAME_SURROGATE != 0);
        let hidden = e.name.starts_with('.') || e.attrs & FILE_ATTRIBUTE_HIDDEN != 0;
        let undo = top && e.name.starts_with(UNDO_PREFIX) && is_dir;
        if (skip_hidden && hidden) || undo {
            continue;
        }
        if reparse {
            v.push(from_reparse(dir, e.name)?);
        } else {
            v.push(Entry {
                name: e.name,
                is_dir,
                special: !is_dir && e.attrs & FILE_ATTRIBUTE_DEVICE != 0,
                size: if is_dir { 0 } else { e.size },
                mtime: e.mtime,
                ctime: None,
                device: None,
            });
        }
    }
    Ok(v)
}

/// Lists `dir` for a sync plan. A symbolic link or junction stays a link. Every file in the
/// directory shares one volume serial, so a plan of many small files does not open each one.
#[cfg(windows)]
pub(super) fn list_for_plan(dir: &Path) -> std::io::Result<Vec<PlanEntry>> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };
    let device = volume_serial(dir);
    let mut v = Vec::new();
    for e in find_entries(dir)? {
        let reparse = e.attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        let surrogate = reparse && e.tag & NAME_SURROGATE != 0;
        let is_dir = e.attrs & FILE_ATTRIBUTE_DIRECTORY != 0 && !surrogate;
        let is_link = surrogate;
        let is_file = !is_dir && !is_link && e.attrs & FILE_ATTRIBUTE_DEVICE == 0;
        v.push(PlanEntry {
            name: e.name,
            is_dir,
            is_file,
            is_link,
            size: if is_dir { 0 } else { e.size },
            mtime: e.mtime,
            ctime: None,
            // A link is read on its own. Its serial is not this directory's.
            device: if is_file { device } else { None },
        });
    }
    Ok(v)
}

/// Whether file systems here usually ignore case, so that `A.txt` and `a.txt` are one file.
pub(crate) const FOLDS_CASE: bool = cfg!(windows) || cfg!(target_os = "macos");

/// Change time of `md`, when the platform reports one. Windows metadata in stable Rust does not.
pub(super) fn change_time(md: &std::fs::Metadata) -> Option<SystemTime> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let sec = md.ctime();
        let nsec = md.ctime_nsec();
        if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
            return None;
        }
        Some(SystemTime::UNIX_EPOCH + std::time::Duration::new(sec as u64, nsec as u32))
    }
    #[cfg(not(unix))]
    {
        let _ = md;
        None
    }
}

/// How names are matched across sides: ignoring case, and ignoring the Unicode form they are
/// written in (`é` as one character or as `e` and an accent), each where the file systems of
/// every side do, as names matched so are looked up on each side under one spelling.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NameFold {
    pub case: bool,
    pub unicode: bool,
}

impl NameFold {
    /// What file systems here usually do: ignore case on Windows and macOS, and the Unicode
    /// form on macOS.
    pub const USUAL: NameFold = NameFold {
        case: FOLDS_CASE,
        unicode: cfg!(target_os = "macos"),
    };

    /// What the file systems of all `roots` do, of what they usually do here.
    pub fn of(roots: &[PathBuf]) -> Self {
        let usual = Self::USUAL;
        NameFold {
            case: usual.case && roots.iter().all(|r| super::fsutil::ignores_case(r)),
            unicode: usual.unicode
                && roots
                    .iter()
                    .all(|r| super::fsutil::ignores_normalization(r)),
        }
    }

    /// Whether it matches any names that are written differently.
    pub fn folds(self) -> bool {
        self.case || self.unicode
    }

    /// `name` as these file systems tell it from others.
    pub fn key(self, name: &str) -> String {
        let name = if self.unicode {
            super::fsutil::compose(name)
        } else {
            Cow::Borrowed(name)
        };
        if self.case {
            // ASCII lowercase matches Unicode lowercase for these bytes, and a folder
            // compare folds every name. The Unicode path stays for anything else.
            if name.is_ascii() {
                name.to_ascii_lowercase()
            } else {
                name.to_lowercase()
            }
        } else {
            name.into_owned()
        }
    }
}

/// How names are matched in each folder of a compare of `roots`, as the scan matched them:
/// as the roots' volumes do, and in a folder on another volume (one mounted inside a root) as
/// that one does. Worked out as the scan does, folder by folder: a folder inherits how its
/// parent matches names unless, on some side, it is on another volume than that parent.
pub(crate) struct Folds<'a> {
    roots: &'a [PathBuf],
    root: NameFold,
    found: std::cell::RefCell<std::collections::HashMap<String, NameFold>>,
}

impl<'a> Folds<'a> {
    pub fn new(roots: &'a [PathBuf]) -> Self {
        Folds {
            roots,
            root: NameFold::of(roots),
            found: Default::default(),
        }
    }

    /// How names are matched in the folder `rel_dir` (with `/` separators).
    pub fn of_folder(&self, rel_dir: &str) -> NameFold {
        if rel_dir.is_empty() || !NameFold::USUAL.folds() {
            return self.root;
        }
        if let Some(&fold) = self.found.borrow().get(rel_dir) {
            return fold;
        }
        let parent = rel_dir.rsplit_once('/').map_or("", |(p, _)| p);
        let inherited = self.of_folder(parent);
        // The folder on each side that has it, and whether it is on another volume there
        // than its parent: one mounted inside it, which may match names otherwise.
        let mut mounted = false;
        let mut paths = Vec::new();
        for root in self.roots {
            let path = side_path(root, rel_dir);
            if !path.is_dir() {
                continue;
            }
            if let Some(d) = device(&path) {
                mounted |= device(&side_path(root, parent)) != Some(d);
            }
            paths.push(path);
        }
        let fold = if mounted {
            NameFold::of(&paths)
        } else {
            inherited
        };
        self.found.borrow_mut().insert(rel_dir.to_string(), fold);
        fold
    }

    /// `name`, in the folder `rel_dir`, as names are matched there.
    pub fn key(&self, rel_dir: &str, name: &str) -> String {
        self.of_folder(rel_dir).key(name)
    }
}

/// How the scan matches names across sides: folders apart from files, and as `fold` matches them.
pub(crate) fn name_key(fold: NameFold, name: &str, is_dir: bool) -> (bool, String) {
    (!is_dir, fold.key(name))
}

/// Where a listed entry goes among the rows of its folder: files after folders, the name as
/// matched across sides, and, for a name that one side lists more than once as matched (`A.txt`
/// and `a.txt` on a case-sensitive volume the probe missed), the name as listed on every side,
/// so that each pairs with its own spelling and none hides another.
type RowKey = (bool, String, String);

/// The [`RowKey`] of each entry of `sides`, listings of `(name, is_dir)`.
fn row_keys(sides: &[Vec<(&str, bool)>], fold: NameFold) -> Vec<Vec<RowKey>> {
    let folded: Vec<Vec<(bool, String)>> = sides
        .iter()
        .map(|entries| {
            entries
                .iter()
                .map(|&(name, is_dir)| (!is_dir, fold.key(name)))
                .collect()
        })
        .collect();
    let mut clashes = std::collections::HashSet::new();
    for keys in &folded {
        let mut seen = std::collections::HashSet::new();
        for key in keys {
            if !seen.insert(key) {
                clashes.insert(key.clone());
            }
        }
    }
    folded
        .into_iter()
        .zip(sides)
        .map(|(keys, entries)| {
            keys.into_iter()
                .zip(entries)
                .map(|(key, &(name, _))| {
                    let exact = if clashes.contains(&key) {
                        name.to_string()
                    } else {
                        String::new()
                    };
                    (key.0, key.1, exact)
                })
                .collect()
        })
        .collect()
}

/// What a scan passes down the folders it walks.
struct Walk<'q> {
    /// The files to compare, for the workers.
    queue: &'q Queue,
    /// How names are matched across sides.
    fold: NameFold,
    /// The scan's filter, matching chosen paths as `fold` matches names.
    filter: &'q FileFilter,
    /// The volume of the folder walked, on each side that has it, where it can be told.
    devices: [Option<u64>; 3],
}

/// The folder `rel` (with `/` separators) under `root`.
fn side_path(root: &Path, rel: &str) -> PathBuf {
    let mut dir = root.to_path_buf();
    if !rel.is_empty() {
        dir.extend(rel.split('/'));
    }
    dir
}

/// The volume `path` is on, on Unix.
fn device(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| m.dev())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

pub struct Scanner<'a> {
    pub roots: &'a [PathBuf],
    pub filter: &'a FileFilter,
    pub fopts: &'a FolderOptions,
    pub dopts: &'a DiffOptions,
    pub progress: &'a Progress,
}

impl<'a> Scanner<'a> {
    /// Scans the folders and compares the files found on every side. Workers compare files
    /// while the scan is still running, so results arrive early on large trees.
    pub fn run(&self) -> Vec<DirItem> {
        // Wall time of the scan and the workers together. A slow file is its own line.
        let mut perf = crate::perf_monitor::op("folder.compare").always().total();
        perf.set("roots", self.roots.len());
        let threads = if self.fopts.threads > 0 {
            self.fopts.threads
        } else {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .min(8)
        };
        let queue = Queue::default();
        let results = Mutex::new(Vec::new());
        let norm = Normalizer::new(self.dopts);
        // Names are matched ignoring case only where every side's file system does: on a
        // case-sensitive volume `A.txt` and `a.txt` are two files.
        let fold = NameFold::of(self.roots);
        let filter = self.filter.with_name_fold(fold);
        let mut items = Vec::new();
        std::thread::scope(|s| {
            for _ in 0..threads.max(1) {
                s.spawn(|| self.compare_worker(&queue, &results, &norm));
            }
            let walk = Walk {
                queue: &queue,
                fold,
                filter: &filter,
                devices: std::array::from_fn(|s| self.roots.get(s).and_then(|r| device(r))),
            };
            self.scan("", None, 0, [true; 3], &mut items, &walk);
            queue.close();
        });
        for o in results.into_inner().unwrap() {
            o.apply(&mut items);
        }
        for it in &mut items {
            if it.status == CmpStatus::Pending {
                it.status = CmpStatus::NotCompared;
            }
        }
        aggregate(&mut items, self.roots.len());
        perf.set("items", items.len());
        items
    }

    fn compare_worker(&self, queue: &Queue, results: &Mutex<Vec<Outcome>>, norm: &Normalizer) {
        let basis = self
            .progress
            .statistics
            .then(|| super::folder_statistics::Basis::of(self.fopts, self.dopts));
        while let Some((index, it)) = queue.pop() {
            if self.progress.abort.load(Ordering::Relaxed) {
                break;
            }
            let paths: Vec<PathBuf> = self.roots.iter().map(|r| it.path(r)).collect();
            let mut change_stats = None;
            let o = match compare_files_with_statistics(
                &paths,
                &it,
                self.fopts,
                self.dopts,
                norm,
                Some(&self.progress.abort),
                self.progress.statistics.then_some(&mut change_stats),
                self.progress.statistics_reuse_only,
            ) {
                Ok((status, diff_side, binary, byte_sha256)) => Outcome {
                    index,
                    status,
                    diff_side,
                    binary,
                    error: None,
                    // Measured from the listed sides and the bytes just hashed, which the
                    // row takes with it.
                    change_stats: change_stats.zip(basis).map(|(stats, basis)| {
                        let source = super::folder_statistics::source_digest(&it, &byte_sha256);
                        Arc::new(basis.measured_from(
                            stats,
                            source,
                            super::folder_statistics::Origin::Scan,
                        ))
                    }),
                    byte_sha256,
                },
                Err(e) => Outcome {
                    index,
                    status: CmpStatus::Error,
                    diff_side: None,
                    binary: false,
                    error: Some(format!("{e:#}")),
                    byte_sha256: [None, None, None],
                    change_stats: None,
                },
            };
            if self.progress.live {
                self.progress
                    .updates
                    .lock()
                    .unwrap()
                    .results
                    .push(o.clone());
            }
            results.lock().unwrap().push(o);
            self.progress.done.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn scan(
        &self,
        rel: &str,
        parent: Option<usize>,
        depth: usize,
        present: [bool; 3],
        items: &mut Vec<DirItem>,
        walk: &Walk,
    ) {
        if self.progress.abort.load(Ordering::Relaxed) {
            return;
        }
        let n = self.roots.len();
        let mut listings = Vec::new();
        for (side, root) in self.roots.iter().enumerate() {
            if !present[side] {
                continue;
            }
            let dir = side_path(root, rel);
            let entries = match list_dir(&dir, self.fopts.skip_hidden, rel.is_empty()) {
                Ok(entries) => entries,
                Err(e) => {
                    // An incomplete listing cannot establish that any child is missing.
                    // Discard this subtree rather than offer destructive merge operations.
                    let error = format!("{}: {e}", dir.display());
                    let index = if let Some(p) = parent {
                        items[p].status = CmpStatus::Error;
                        items[p].error = Some(error.clone());
                        p
                    } else {
                        let index = items.len();
                        let item = DirItem {
                            rel_dir: String::new(),
                            name: ".".into(),
                            is_dir: true,
                            exists: present,
                            size: [None; 3],
                            mtime: [None; 3],
                            ctime: [None; 3],
                            status: CmpStatus::Error,
                            diff_side: None,
                            binary: false,
                            error: Some(error.clone()),
                            depth,
                            parent: None,
                            children: Vec::new(),
                            byte_sha256: [None, None, None],
                            change_stats: None,
                        };
                        if self.progress.live {
                            self.progress
                                .updates
                                .lock()
                                .unwrap()
                                .items
                                .push(item.clone());
                        }
                        items.push(item);
                        index
                    };
                    if self.progress.live {
                        self.progress.updates.lock().unwrap().results.push(Outcome {
                            index,
                            status: CmpStatus::Error,
                            diff_side: None,
                            binary: false,
                            error: Some(error),
                            byte_sha256: [None, None, None],
                            change_stats: None,
                        });
                    }
                    return;
                }
            };
            listings.push((side, entries));
        }
        let names: Vec<Vec<(&str, bool)>> = listings
            .iter()
            .map(|(_, entries)| {
                entries
                    .iter()
                    .map(|e| (e.name.as_str(), e.is_dir))
                    .collect()
            })
            .collect();
        let keys = row_keys(&names, walk.fold);
        let mut merged: BTreeMap<RowKey, DirItem> = BTreeMap::new();
        for ((side, entries), keys) in listings.iter().zip(keys) {
            let side = *side;
            for (e, key) in entries.iter().zip(keys) {
                let item = merged.entry(key).or_insert_with(|| DirItem {
                    rel_dir: rel.to_string(),
                    name: e.name.clone(),
                    is_dir: e.is_dir,
                    exists: [false; 3],
                    size: [None; 3],
                    mtime: [None; 3],
                    ctime: [None; 3],
                    status: CmpStatus::Unique,
                    diff_side: None,
                    binary: false,
                    error: None,
                    depth,
                    parent,
                    children: Vec::new(),
                    byte_sha256: [None, None, None],
                    change_stats: None,
                });
                item.exists[side] = true;
                if !e.is_dir {
                    item.size[side] = Some(e.size);
                }
                item.mtime[side] = e.mtime;
                item.ctime[side] = e.ctime;
                if e.special {
                    item.status = CmpStatus::Error;
                    item.error = Some(format!("{}: not a regular file", item.rel_path()));
                }
            }
        }
        *self.progress.current.lock().unwrap() = rel.to_string();
        let mut listed = Listed::default();
        for (_, item) in merged {
            let rel_path = item.rel_path();
            let keep = if item.is_dir {
                walk.filter.include_dir(&rel_path, &item.name)
            } else {
                walk.filter.include_file(&rel_path, &item.name)
            };
            if !keep {
                continue;
            }
            let idx = items.len();
            if let Some(p) = parent {
                items[p].children.push(idx);
            }
            let mut item = item;
            let all = item.exists[..n].iter().all(|&e| e);
            if item.is_dir && all {
                // Until scanned, a folder must not look like an empty, identical one.
                item.status = if self.fopts.recursive {
                    CmpStatus::Pending
                } else {
                    CmpStatus::NotCompared
                };
            }
            let queue = !item.is_dir && all && item.status != CmpStatus::Error;
            if queue {
                item.status = CmpStatus::Pending;
            }
            // A live view must get the item before any worker can report its result.
            // The batch is flushed before the file is queued; see `Listed::flush`.
            if self.progress.live {
                listed.items.push(item.clone());
            }
            if queue {
                listed.jobs.push((idx, item.clone()));
            }
            let (is_dir, exists) = (item.is_dir, item.exists);
            let descend =
                is_dir && self.fopts.recursive && (all || self.fopts.include_unique_subfolders);
            items.push(item);
            if descend || listed.full() {
                listed.flush(self.progress, walk.queue);
            }
            if descend {
                // A folder on another volume than its parent (one mounted there) may match
                // names otherwise: worked out again for what is inside it.
                // Where names are never matched otherwise, there is nothing to work out.
                let devices: [Option<u64>; 3] = std::array::from_fn(|s| {
                    (NameFold::USUAL.folds() && s < n && exists[s])
                        .then(|| device(&side_path(&self.roots[s], &rel_path)))
                        .flatten()
                });
                let mounted =
                    (0..n).any(|s| devices[s].is_some_and(|d| walk.devices[s] != Some(d)));
                if mounted {
                    let paths: Vec<PathBuf> = (0..n)
                        .filter(|&s| exists[s])
                        .map(|s| side_path(&self.roots[s], &rel_path))
                        .collect();
                    let fold = NameFold::of(&paths);
                    let filter = walk.filter.with_name_fold(fold);
                    let inside = Walk {
                        queue: walk.queue,
                        fold,
                        filter: &filter,
                        devices,
                    };
                    self.scan(&rel_path, Some(idx), depth + 1, exists, items, &inside);
                } else {
                    self.scan(&rel_path, Some(idx), depth + 1, exists, items, walk);
                }
                if all && !self.progress.abort.load(Ordering::Relaxed) {
                    self.scanned(idx, items);
                }
            }
        }
        listed.flush(self.progress, walk.queue);
    }

    /// Marks a folder as fully scanned; `aggregate` derives its status from the children.
    fn scanned(&self, index: usize, items: &mut [DirItem]) {
        if items[index].error.is_some() {
            return;
        }
        items[index].status = CmpStatus::Identical;
        if self.progress.live {
            let o = Outcome {
                index,
                status: CmpStatus::Identical,
                diff_side: None,
                binary: false,
                error: None,
                byte_sha256: [None, None, None],
                change_stats: None,
            };
            self.progress.updates.lock().unwrap().results.push(o);
        }
    }
}

/// Recomputes folder statuses from their children (post-order).
pub fn aggregate(items: &mut [DirItem], panes: usize) {
    for i in (0..items.len()).rev() {
        if !items[i].is_dir || items[i].error.is_some() {
            continue;
        }
        let all = items[i].exists[..panes].iter().all(|&e| e);
        if !all {
            items[i].status = CmpStatus::Unique;
            continue;
        }
        if matches!(items[i].status, CmpStatus::NotCompared | CmpStatus::Pending)
            && items[i].children.is_empty()
        {
            continue;
        }
        let (mut pending, mut error, mut skipped) = (false, false, false);
        let mut st = CmpStatus::Identical;
        for &c in &items[i].children {
            match items[c].status {
                CmpStatus::Different | CmpStatus::Unique => {
                    st = CmpStatus::Different;
                    break;
                }
                CmpStatus::Pending => pending = true,
                CmpStatus::Error => error = true,
                CmpStatus::NotCompared => skipped = true,
                CmpStatus::Identical => {}
            }
        }
        if st != CmpStatus::Different {
            st = if pending {
                CmpStatus::Pending
            } else if error {
                CmpStatus::Error
            } else if skipped {
                CmpStatus::NotCompared
            } else {
                CmpStatus::Identical
            };
        }
        items[i].status = st;
    }
}

/// Reads a whole file; `size` from the scan saves asking the file system for it again.
fn read_file(path: &Path, size: Option<u64>) -> Result<Vec<u8>> {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut f = super::export_cache::open(path)?;
        let mut bytes = Vec::with_capacity(size.map_or(0, |s| s as usize + 1));
        f.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    read().with_context(|| format!("cannot read {}", path.display()))
}

/// Byte comparison of two files with the sizes found by the scan.
fn same_bytes(a: &Path, b: &Path, size_a: Option<u64>, size_b: Option<u64>) -> Result<bool> {
    if size_a != size_b {
        return Ok(false);
    }
    let open = |p: &Path| {
        super::export_cache::open(p).with_context(|| format!("cannot read {}", p.display()))
    };
    let (mut fa, mut fb) = (open(a)?, open(b)?);
    // One spare byte, so a small file is done after a single read.
    let chunk = size_a.map_or(CHUNK, |s| (s as usize).saturating_add(1).min(CHUNK));
    let (mut ba, mut bb) = (vec![0u8; chunk], vec![0u8; chunk]);
    loop {
        let na = read_full(&mut fa, &mut ba)?;
        let nb = read_full(&mut fb, &mut bb)?;
        if na != nb || ba[..na] != bb[..nb] {
            return Ok(false);
        }
        if na < chunk {
            return Ok(true);
        }
    }
}

/// Binary detection from the start of a file, without reading all of it.
fn head_is_binary(path: &Path) -> Result<bool> {
    let mut f = super::export_cache::open(path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let mut head = vec![0u8; 8192];
    let n = read_full(&mut f, &mut head)?;
    Ok(text::looks_binary(&head[..n]))
}

pub(super) fn read_full(r: &mut (impl Read + ?Sized), buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let k = r.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

fn time_eq(a: Option<SystemTime>, b: Option<SystemTime>, tol: u64) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            let d = a
                .duration_since(b)
                .or_else(|_| b.duration_since(a))
                .unwrap_or_default();
            d.as_secs() <= tol
        }
        _ => false,
    }
}

/// Read size for comparing files in chunks.
const CHUNK: usize = 1 << 20;

/// Full-contents compares read files up to this size in one go. Larger files are compared in
/// chunks first, so identical and binary files never have to fit in memory; only large text
/// files whose bytes differ are loaded to apply the ignore options.
const LOAD_LIMIT: u64 = 16 << 20;

/// A full compare hashes files up to this size while it already holds their bytes, so a sync
/// plan can reuse the digest. Larger files are left unhashed: hashing them would slow compares
/// that never become a sync, and a plan reads those few files itself.
const COMPARE_HASH_LIMIT: u64 = 256 * 1024;

/// SHA-256 of `bytes` when that is the whole file `size` describes and it is small enough to
/// keep. The hex matches the digest a sync plan computes if it has to read the file itself.
fn content_hash(bytes: &[u8], size: Option<u64>) -> Option<String> {
    let n = bytes.len() as u64;
    if n > COMPARE_HASH_LIMIT || size.is_some_and(|s| s != n) {
        return None;
    }
    use sha2::{Digest, Sha256};
    Some(super::fsutil::hex(&Sha256::digest(bytes)))
}

struct Loaded {
    bytes: Vec<u8>,
    binary: bool,
}

impl Loaded {
    fn read(path: &Path, size: Option<u64>) -> Result<Loaded> {
        let bytes = read_file(path, size)?;
        let binary = text::looks_binary(&bytes);
        Ok(Loaded { bytes, binary })
    }
}

/// Compare frozen in-memory bytes under exactly the folder full-content text policy.
/// Analysis callers never run converters; converter identities remain provenance metadata.
pub fn captured_bytes_equal(a: &[u8], b: &[u8], options: &DiffOptions, path: &Path) -> bool {
    let a = Loaded {
        bytes: a.to_vec(),
        binary: text::looks_binary(a),
    };
    let b = Loaded {
        bytes: b.to_vec(),
        binary: text::looks_binary(b),
    };
    text_equal(&a, &b, &Normalizer::new(options), options, path)
}

/// Text aware equality honoring the ignore options. `path` (of either side) tells the
/// language for ignoring comments and the format for reformatting JSON and XML.
fn text_equal(a: &Loaded, b: &Loaded, norm: &Normalizer, dopts: &DiffOptions, path: &Path) -> bool {
    if a.bytes == b.bytes {
        return true;
    }
    if a.binary || b.binary {
        return false;
    }
    let (mut ta, enc_a, bom_a) = text::decode_cow(&a.bytes, None);
    let (mut tb, enc_b, bom_b) = text::decode_cow(&b.bytes, None);
    if !dopts.ignore_codepage && (enc_a != enc_b || bom_a != bom_b) {
        return false;
    }
    let formatted = dopts
        .prettify
        .then(|| prettify::detect(Some(path), &ta))
        .flatten()
        .and_then(|f| Some((prettify::format(&ta, f)?, prettify::format(&tb, f)?)));
    if let Some((fa, fb)) = formatted {
        (ta, tb) = (Cow::Owned(fa), Cow::Owned(fb));
    } else if !dopts.ignore_eol {
        let (ea, eb) = (text::EolCounts::of(&ta), text::EolCounts::of(&tb));
        let eol = |c: &text::EolCounts| c.dominant().unwrap_or_else(text::Eol::platform);
        if eol(&ea) != eol(&eb) || ea.mixed() || eb.mixed() {
            return false;
        }
    }
    if ta.ends_with(['\r', '\n']) != tb.ends_with(['\r', '\n']) {
        return false;
    }
    if norm.needs_diff() {
        let lines = |t: &str| -> Vec<String> { text::lines(t).map(|(l, _)| l.into()).collect() };
        let (la, lb) = (lines(&ta), lines(&tb));
        let opts = DiffOptions {
            detect_moved: false,
            ..dopts.clone()
        };
        return super::diff::compute_with(&[&la, &lb], &opts, comments::for_path(path))
            .is_identical();
    }
    match comments::for_path(path).filter(|_| dopts.ignore_comments) {
        Some(syn) => {
            let code = |t: &str| -> Vec<String> {
                let lines: Vec<&str> = text::lines(t).map(|(l, _)| l).collect();
                comments::strip(&lines, syn)
                    .into_iter()
                    .filter(|s| !s.comment_only && !norm.is_ignorable(&s.code))
                    .map(|s| norm.key(&s.code).into_owned())
                    .collect()
            };
            code(&ta) == code(&tb)
        }
        None => line_keys(&ta, norm).eq(line_keys(&tb, norm)),
    }
}

/// Whether two text files read as the same JSON, XML, TOML or YAML structure, the format
/// coming from the extension of `path`.
fn same_structure(a: &Loaded, b: &Loaded, path: &Path) -> bool {
    let Some(format) = super::semantic::Format::of_extension(&text::extension(path)) else {
        return false;
    };
    if a.binary || b.binary {
        return false;
    }
    let (ta, _, _) = text::decode_cow(&a.bytes, None);
    let (tb, _, _) = text::decode_cow(&b.bytes, None);
    super::semantic::compare(&ta, &tb, format).identical()
}

fn line_keys<'a>(text: &'a str, norm: &'a Normalizer) -> impl Iterator<Item = Cow<'a, str>> {
    text::lines(text)
        .map(|(l, _)| l)
        .filter(|l| !norm.is_ignorable(l))
        .map(|l| norm.key(l))
}

/// Compares the sides pairwise; left and right are equal when both equal the middle.
fn pairwise(
    n: usize,
    binary: bool,
    mut eq: impl FnMut(usize, usize) -> Result<bool>,
) -> Result<(CmpStatus, Option<usize>, bool)> {
    let e01 = eq(0, 1)?;
    if n == 2 {
        return Ok(three_way_status(2, e01, false, false, binary));
    }
    let e12 = eq(1, 2)?;
    let e02 = if e01 && e12 { true } else { eq(0, 2)? };
    Ok(three_way_status(3, e01, e12, e02, binary))
}

/// Status, the side that differs in a 3-way compare, whether the file is binary, and a digest
/// of each side when its bytes were held.
type FileCompare = Result<(CmpStatus, Option<usize>, bool, [Option<String>; 3])>;

fn full_contents(
    paths: &[PathBuf],
    item: &DirItem,
    norm: &Normalizer,
    (dopts, structured): (&DiffOptions, bool),
    load_limit: u64,
    statistics: Option<&mut Option<FileStatistics>>,
    reuse_only: bool,
) -> FileCompare {
    let equal = |a: &Loaded, b: &Loaded, path: &Path| {
        text_equal(a, b, norm, dopts, path) || structured && same_structure(a, b, path)
    };
    let n = paths.len();
    if item.size[..n]
        .iter()
        .all(|s| s.is_some_and(|s| s <= load_limit))
    {
        let loaded: Vec<Loaded> = paths
            .iter()
            .zip(item.size)
            .map(|(p, size)| Loaded::read(p, size))
            .collect::<Result<_>>()?;
        let any_bin = loaded.iter().any(|l| l.binary);
        let mut sha = [None, None, None];
        for (i, (file, size)) in loaded.iter().zip(item.size).enumerate() {
            sha[i] = content_hash(&file.bytes, size);
        }
        let (status, diff_side, binary) = pairwise(n, any_bin, |a, b| {
            Ok(equal(&loaded[a], &loaded[b], &paths[a]))
        })?;
        if let Some(out) = statistics {
            *out = if status == CmpStatus::Identical {
                // Raw equal inputs have an exact denominator without diff alignment.
                // Keep this bounded even under the reuse-only policy.
                if n == 2
                    && loaded[0].bytes == loaded[1].bytes
                    && loaded[0].bytes.len() <= MANUAL_STAT_BYTES
                    && !text::is_image_path(&paths[0])
                    && !dopts.prettify
                    && !(structured
                        && super::semantic::Format::of_extension(&text::extension(&paths[0]))
                            .is_some())
                {
                    let (unit, total) = if any_bin {
                        (Unit::Bytes, loaded[0].bytes.len() as u64)
                    } else {
                        (Unit::Lines, text::count_lines(&loaded[0].bytes) as u64)
                    };
                    Some(FileStatistics::TwoWay(ChangeStats {
                        unit,
                        changed: 0,
                        total,
                        blocks: Some(0),
                        breakdown: None,
                    }))
                } else {
                    None
                }
            } else if reuse_only {
                None
            } else if n == 2 {
                loaded_statistics(&loaded[0], &loaded[1], dopts, &paths[0], structured)
                    .map(FileStatistics::TwoWay)
            } else {
                three_way_statistics(&loaded, dopts, &paths[0], structured, diff_side).ok()
            };
            // The captured bytes must still describe the listing. Never publish stale magnitude.
            // A zero is the verdict itself, read from the same bytes: it is never staler than
            // the Identical it goes with, and saves two lookups for each equal file.
            if out.is_some() && status != CmpStatus::Identical && !statistics_fresh(paths, item) {
                *out = None;
            }
        }
        return Ok((status, diff_side, binary, sha));
    }
    let binary: Vec<bool> = paths
        .iter()
        .map(|p| head_is_binary(p))
        .collect::<Result<_>>()?;
    let mut loaded: Vec<Option<Loaded>> = paths.iter().map(|_| None).collect();
    let compared = pairwise(n, binary.contains(&true), |a, b| {
        if same_bytes(&paths[a], &paths[b], item.size[a], item.size[b])? {
            return Ok(true);
        }
        if binary[a] || binary[b] {
            return Ok(false);
        }
        for s in [a, b] {
            if loaded[s].is_none() {
                loaded[s] = Some(Loaded::read(&paths[s], item.size[s])?);
            }
        }
        let (la, lb) = (loaded[a].as_ref().unwrap(), loaded[b].as_ref().unwrap());
        Ok(equal(la, lb, &paths[a]))
    })?;
    // Over the load limit the bytes were streamed and not kept, so there is no digest to reuse.
    Ok((compared.0, compared.1, compared.2, [None, None, None]))
}

// Keep the optional extra alignment bounded even when the regular folder compare can handle
// much larger files. No extra read, parser, or external converter is needed. The byte limits
// bind first for ordinary text; the line limits stop a file of very short lines. The diff
// engine bounds the time of each alignment as well, and one that reached its deadline is
// coarser than the file tab's, so it is not published (see [`StatisticsFailure::Slow`]).
const STAT_BYTES: usize = 256 * 1024;
const STAT_LINES: usize = 12_000;

fn loaded_statistics(
    a: &Loaded,
    b: &Loaded,
    options: &DiffOptions,
    path: &Path,
    structured: bool,
) -> Option<ChangeStats> {
    loaded_statistics_with_limits(a, b, options, path, structured, STAT_BYTES, STAT_LINES).ok()
}

/// The more useful of two reasons a measure failed, for a cell that has neither side: a limit
/// says what to do about it, where "unsupported" does not.
fn worse_failure(a: StatisticsFailure, b: StatisticsFailure) -> StatisticsFailure {
    use StatisticsFailure::*;
    match (a, b) {
        (Limit, _) | (_, Limit) => Limit,
        (Slow, _) | (_, Slow) => Slow,
        _ => a,
    }
}

fn loaded_statistics_with_limits(
    a: &Loaded,
    b: &Loaded,
    options: &DiffOptions,
    path: &Path,
    structured: bool,
    max_bytes: usize,
    max_lines: usize,
) -> std::result::Result<ChangeStats, StatisticsFailure> {
    use StatisticsFailure::*;
    if a.bytes.len().max(b.bytes.len()) > max_bytes {
        return Err(Limit);
    }
    if a.binary || b.binary {
        // Images have a different comparison unit in their dedicated view.
        if text::is_image_path(path) || a.binary != b.binary {
            return Err(Unsupported);
        }
        return Ok(ChangeStats::from_bytes(&a.bytes, &b.bytes));
    }
    // These modes have their own logical representation; do not report a raw line metric.
    if options.prettify
        || structured && super::semantic::Format::of_extension(&text::extension(path)).is_some()
    {
        return Err(Unsupported);
    }
    let a = text::doc_from_bytes(None, &a.bytes, None);
    let b = text::doc_from_bytes(None, &b.bytes, None);
    if a.lines.len().max(b.lines.len()) > max_lines {
        return Err(Limit);
    }
    // Moves are looked for as the comparison does: they are counted apart, never as more
    // changed rows.
    let opts = options.clone();
    let started = std::time::Instant::now();
    let mut result =
        super::diff::compute_with(&[&a.lines, &b.lines], &opts, comments::for_path(path));
    // Every deadline of the alignment is at least this far from its start: a quicker one
    // reached none, and is the exact alignment the file tab shows.
    if started.elapsed() >= super::diff::GAP_DEADLINE {
        return Err(Slow);
    }
    super::diff::include_doc_formats(&mut result, &[&a, &b], &opts);
    let metric = ChangeStats::from_diff(&result, Unit::Lines).ok_or(Unsupported)?;
    // Folder equality and line alignment are not interchangeable (e.g. format-only changes).
    if metric.changed > 0 {
        Ok(metric)
    } else {
        Err(Unsupported)
    }
}

fn three_way_statistics(
    loaded: &[Loaded],
    options: &DiffOptions,
    path: &Path,
    structured: bool,
    diff_side: Option<usize>,
) -> std::result::Result<FileStatistics, StatisticsFailure> {
    if loaded.len() != 3 {
        return Err(StatisticsFailure::Unsupported);
    }
    if loaded.iter().any(|file| file.bytes.len() > STAT_BYTES) {
        return Err(StatisticsFailure::Limit);
    }
    let side = |other: usize, equal: bool| {
        if equal {
            Ok(ChangeStats::verified_equal())
        } else {
            loaded_statistics_with_limits(
                &loaded[1],
                &loaded[other],
                options,
                path,
                structured,
                STAT_BYTES,
                STAT_LINES,
            )
        }
    };
    // Pairwise verdicts already establish whether each original side matches Base.
    let (left, right) = (side(0, diff_side == Some(2)), side(2, diff_side == Some(0)));
    // The actual three-pane text engine determines conflicts. Independent pair counts
    // never imply conflicts. Other representations retain unknown conflict state.
    let conflicts = if loaded.iter().any(|l| l.binary)
        || options.prettify
        || structured && super::semantic::Format::of_extension(&text::extension(path)).is_some()
    {
        None
    } else {
        let docs: Vec<_> = loaded
            .iter()
            .map(|l| text::doc_from_bytes(None, &l.bytes, None))
            .collect();
        if docs.iter().any(|d| d.lines.len() > STAT_LINES) {
            None
        } else {
            let refs: Vec<_> = docs.iter().map(|d| d.lines.as_slice()).collect();
            let opts = DiffOptions {
                detect_moved: false,
                ..options.clone()
            };
            let started = std::time::Instant::now();
            let mut result = super::diff::compute_with(&refs, &opts, comments::for_path(path));
            // A coarser alignment past the engine's deadline may count other conflicts.
            (started.elapsed() < super::diff::GAP_DEADLINE).then(|| {
                super::diff::include_doc_formats(
                    &mut result,
                    &docs.iter().collect::<Vec<_>>(),
                    &opts,
                );
                result.conflicts() as u64
            })
        }
    };
    match (left, right) {
        (Err(a), Err(b)) if conflicts.is_none() => Err(worse_failure(a, b)),
        (left, right) => Ok(FileStatistics::ThreeWay(Box::new(ThreeWayStats {
            left: left.ok(),
            right: right.ok(),
            conflicts,
        }))),
    }
}

/// Each listed side still has the listed size and times; a side listed as missing is
/// still missing.
pub(crate) fn statistics_fresh(paths: &[PathBuf], item: &DirItem) -> bool {
    paths.iter().enumerate().all(|(i, path)| {
        let md = std::fs::symlink_metadata(path);
        if !item.exists[i] {
            // A folder of the same name is another row; only a file appearing is a change.
            return md.map_or(true, |md| !md.is_file());
        }
        md.is_ok_and(|md| {
            md.is_file()
                && Some(md.len()) == item.size[i]
                && md.modified().ok() == item.mtime[i]
                && item.ctime[i].is_none_or(|ctime| change_time(&md) == Some(ctime))
        })
    })
}

/// A three-way file present on Base and only one other side: unlisted in the scan, its
/// Base-to-side pair can still be measured, and the missing side is a whole deletion.
pub(crate) fn three_way_partial(item: &DirItem, panes: usize) -> bool {
    panes == 3
        && item.status == CmpStatus::Unique
        && item.exists[1]
        && item.exists[0] != item.exists[2]
}

/// The result of a separate, read-only statistics job. No comparison verdict is changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatisticsFailure {
    /// No line, byte or pixel measure for this format or these options.
    Unsupported,
    /// Over the bytes, lines or pixels statistics read; see [`statistics_limits`].
    Limit,
    /// The alignment reached the diff engine's deadline, so it is coarser than the file
    /// tab's and is not published.
    Slow,
    Stale,
    Canceled,
    Read,
}

impl StatisticsFailure {
    /// The message's key; [`Self::Limit`] and [`Self::Slow`] also have values to fill in,
    /// which [`statistics_failure_text`] gives.
    pub fn key(self) -> &'static str {
        match self {
            Self::Unsupported => "folder.stats_unsupported",
            Self::Limit => "folder.stats_limit",
            Self::Slow => "folder.stats_slow",
            Self::Stale => "folder.stats_stale",
            Self::Canceled => "msg.aborted",
            Self::Read => "folder.stats_read_failed",
        }
    }
}

const MANUAL_STAT_BYTES: usize = 1024 * 1024;
const MANUAL_STAT_LINES: usize = 50_000;
const MANUAL_BINARY_BYTES: usize = 16 * 1024 * 1024;
/// The widest and tallest image measured pixel by pixel.
const STAT_IMAGE_SIDE: u32 = 2048;

/// How much of each side statistics read: bytes, then lines where the file is aligned as
/// text, or pixels per edge where it is an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatisticsLimits {
    pub bytes: usize,
    pub lines: Option<usize>,
    pub image_side: Option<u32>,
}

/// What statistics of `item` may read, calculated on request (`manual`) or automatically;
/// `None` when this method gives none.
pub fn statistics_limits(
    item: &DirItem,
    panes: usize,
    method: CompareMethod,
    manual: bool,
) -> Option<StatisticsLimits> {
    let image = text::is_image_path(Path::new(&item.name));
    let limits = |bytes, lines| StatisticsLimits {
        bytes,
        lines: (!item.binary && !image).then_some(lines),
        image_side: image.then_some(STAT_IMAGE_SIDE),
    };
    let bytes = |bytes| StatisticsLimits {
        bytes,
        lines: None,
        image_side: None,
    };
    Some(match (method, manual) {
        (CompareMethod::FullContents, _) if panes == 3 => limits(STAT_BYTES, STAT_LINES),
        (CompareMethod::FullContents, true) if item.binary => {
            limits(MANUAL_BINARY_BYTES, MANUAL_STAT_LINES)
        }
        (CompareMethod::FullContents, _) => limits(MANUAL_STAT_BYTES, MANUAL_STAT_LINES),
        (CompareMethod::QuickContents | CompareMethod::BinaryContents, true) => {
            bytes(MANUAL_BINARY_BYTES)
        }
        _ => return None,
    })
}

/// Why a calculation of `item` failed, in words: a limit names what statistics read.
pub fn statistics_failure_text(
    failure: StatisticsFailure,
    item: &DirItem,
    panes: usize,
    method: CompareMethod,
) -> String {
    use crate::i18n::{tr, trf};
    match failure {
        StatisticsFailure::Limit => statistics_limits(item, panes, method, true)
            .map_or_else(|| tr("folder.stats_limit").to_string(), limits_text),
        StatisticsFailure::Slow => trf(
            "folder.stats_slow",
            &[("s", super::diff::GAP_DEADLINE.as_secs().to_string())],
        ),
        _ => tr(failure.key()).to_string(),
    }
}

/// The limits a file is over, in words.
fn limits_text(limits: StatisticsLimits) -> String {
    use crate::i18n::trf;
    let size = super::report::fmt_size_compact(Some(limits.bytes as u64));
    if let Some(side) = limits.image_side {
        trf(
            "folder.stats_image_too_large",
            &[("size", size), ("px", side.to_string())],
        )
    } else if let Some(lines) = limits.lines {
        trf(
            "folder.stats_too_large",
            &[("size", size), ("lines", lines.to_string())],
        )
    } else {
        trf("folder.stats_too_large_bytes", &[("size", size)])
    }
}

/// Cheap eligibility check: no converter, filesystem read, or network request here.
/// The explicit operation may compare quick/binary results at fixed byte offsets, but
/// never silently upgrades a date/size verdict or invokes a document converter.
pub fn statistics_candidate(
    item: &DirItem,
    panes: usize,
    method: CompareMethod,
    manual: bool,
) -> bool {
    if !(2..=3).contains(&panes)
        || item.is_dir
        || !(item.status == CmpStatus::Different
            && item.exists[..panes].iter().all(|&exists| exists)
            || three_way_partial(item, panes))
    {
        return false;
    }
    let Some(limit) = statistics_limits(item, panes, method, manual).map(|l| l.bytes) else {
        return false;
    };
    item.size[..panes]
        .iter()
        .zip(&item.exists)
        .filter(|(_, &exists)| exists)
        .all(|(s, _)| s.is_some_and(|n| n <= limit as u64))
}

/// Exact image comparison at threshold zero over the same rectangular canvas as the
/// existing pixel comparison. Decode limits prevent a tiny compressed input expanding
/// into a huge allocation; regions are deliberately omitted (view-dependent grouping).
fn exact_image_statistics(
    a: &[u8],
    b: &[u8],
    cancel: &AtomicBool,
) -> std::result::Result<ChangeStats, StatisticsFailure> {
    use StatisticsFailure::*;
    let decode = |bytes: &[u8]| {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|_| Unsupported)?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(STAT_IMAGE_SIDE);
        limits.max_image_height = Some(STAT_IMAGE_SIDE);
        limits.max_alloc = Some(64 << 20);
        reader.limits(limits);
        let img = reader.decode().map_err(|err| match err {
            image::ImageError::Limits(_) => Limit,
            _ => Unsupported,
        })?;
        if img.width() > STAT_IMAGE_SIDE || img.height() > STAT_IMAGE_SIDE {
            return Err(Limit);
        }
        Ok(img.to_rgba8())
    };
    let (a, b) = (decode(a), decode(b));
    let (a, b) = match (a, b) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(a), Err(b)) => return Err(worse_failure(a, b)),
        (Err(e), _) | (_, Err(e)) => return Err(e),
    };
    let (changed, total) = super::image_cmp::exact_pixel_counts(&a, &b, cancel).ok_or(Canceled)?;
    // Equal pixels in files that differ (metadata, encoding) are not a measured change of
    // this file: as with text, a "Different" row never shows a 0% it cannot explain.
    if changed == 0 {
        return Err(Unsupported);
    }
    Ok(ChangeStats {
        unit: Unit::Pixels,
        changed,
        total,
        blocks: None,
        breakdown: None,
    })
}

/// Calculates a compact magnitude from the original listing, with bounded reads and
/// before/after metadata checks. Only called by a background worker.
pub fn calculate_statistics(
    roots: &[PathBuf],
    item: &DirItem,
    fopts: &FolderOptions,
    dopts: &DiffOptions,
    manual: bool,
    cancel: &AtomicBool,
) -> std::result::Result<FileStatistics, StatisticsFailure> {
    use StatisticsFailure::*;
    let panes = roots.len();
    if !statistics_candidate(item, panes, fopts.method, manual) {
        return Err(Limit);
    }
    let paths: Vec<_> = roots.iter().map(|r| item.path(r)).collect();
    if paths
        .iter()
        .any(|p| super::unpacker::find(dopts, p).is_some_and(|c| c.compares_by_text()))
    {
        return Err(Unsupported);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Canceled);
    }
    if !statistics_fresh(&paths, item) {
        return Err(Stale);
    }
    let byte_mode = matches!(
        fopts.method,
        CompareMethod::QuickContents | CompareMethod::BinaryContents
    );
    let cap = if panes == 3 && !byte_mode {
        STAT_BYTES
    } else if manual && (byte_mode || item.binary) {
        MANUAL_BINARY_BYTES
    } else {
        MANUAL_STAT_BYTES
    };
    let mut loaded: Vec<Option<Loaded>> = Vec::with_capacity(panes);
    for (side, path) in paths.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Canceled);
        }
        if !item.exists[side] {
            loaded.push(None);
            continue;
        }
        let mut file = super::export_cache::open(path).map_err(|_| Read)?;
        let mut bytes = Vec::with_capacity(item.size[side].unwrap_or(0) as usize);
        // A file growing after enumeration never causes an unbounded allocation.
        std::io::Read::take(&mut file, cap as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Read)?;
        if bytes.len() > cap {
            return Err(Limit);
        }
        if item.size[side] != Some(bytes.len() as u64) {
            return Err(Stale);
        }
        if let Some(expected) = &item.byte_sha256[side] {
            use sha2::{Digest, Sha256};
            if super::fsutil::hex(&Sha256::digest(&bytes)) != *expected {
                return Err(Stale);
            }
        }
        loaded.push(Some(Loaded {
            binary: text::looks_binary(&bytes),
            bytes,
        }));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Canceled);
    }
    let line_cap = if panes == 3 {
        STAT_LINES
    } else {
        MANUAL_STAT_LINES
    };
    let pair = |a: usize, b: usize| {
        let (Some(a), Some(b)) = (loaded[a].as_ref(), loaded[b].as_ref()) else {
            return Err(Unsupported);
        };
        // Identical bytes are an exact zero in any unit. A three-way deletion's surviving
        // copy has no scan verdict, so this is where its unchanged pair is established.
        if a.bytes == b.bytes {
            // In the unit the pair would be measured in, so folder totals stay exact.
            let native_text = !a.binary
                && !dopts.prettify
                && !(fopts.structured
                    && super::semantic::Format::of_extension(&text::extension(&paths[0]))
                        .is_some());
            let total = if byte_mode || a.binary && !text::is_image_path(&paths[0]) {
                Some((Unit::Bytes, a.bytes.len() as u64))
            } else if native_text && !text::is_image_path(&paths[0]) {
                let lines = text::doc_from_bytes(None, &a.bytes, None).lines.len();
                Some((Unit::Lines, lines as u64))
            } else {
                None
            };
            return Ok(
                total.map_or_else(ChangeStats::verified_equal, |(unit, total)| ChangeStats {
                    unit,
                    changed: 0,
                    total,
                    blocks: Some(0),
                    breakdown: None,
                }),
            );
        }
        if byte_mode {
            Ok(ChangeStats::from_bytes(&a.bytes, &b.bytes))
        } else if text::is_image_path(&paths[0]) {
            exact_image_statistics(&a.bytes, &b.bytes, cancel)
        } else if a.binary && b.binary && manual {
            Ok(ChangeStats::from_bytes(&a.bytes, &b.bytes))
        } else {
            loaded_statistics_with_limits(
                a,
                b,
                dopts,
                &paths[0],
                fopts.structured,
                cap.min(MANUAL_STAT_BYTES),
                line_cap,
            )
        }
    };
    let metric = if panes == 2 {
        pair(0, 1).map(FileStatistics::TwoWay)
    } else if byte_mode || text::is_image_path(&paths[0]) || three_way_partial(item, panes) {
        // A deletion has no conflict count of its own: that needs the merge engine.
        match (pair(1, 0), pair(1, 2)) {
            (Err(a), Err(b)) => Err(worse_failure(a, b)),
            (left, right) => Ok(FileStatistics::ThreeWay(Box::new(ThreeWayStats {
                left: left.ok(),
                right: right.ok(),
                conflicts: None,
            }))),
        }
    } else {
        let all: Vec<Loaded> = loaded.into_iter().flatten().collect();
        three_way_statistics(&all, dopts, &paths[0], fopts.structured, item.diff_side)
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(Canceled);
    }
    if !statistics_fresh(&paths, item) {
        return Err(Stale);
    }
    metric
}

/// A comparison that did not read the raw bytes, so it has no digest to hand to a sync plan.
fn without_hash(compared: Result<(CmpStatus, Option<usize>, bool)>) -> FileCompare {
    compared.map(|(status, diff_side, binary)| (status, diff_side, binary, [None, None, None]))
}

pub(super) fn compare_files_with_cancel(
    paths: &[PathBuf],
    item: &DirItem,
    fopts: &FolderOptions,
    dopts: &DiffOptions,
    norm: &Normalizer,
    cancel: Option<&AtomicBool>,
) -> FileCompare {
    compare_files_with_statistics(paths, item, fopts, dopts, norm, cancel, None, false)
}

#[allow(clippy::too_many_arguments)]
fn compare_files_with_statistics(
    paths: &[PathBuf],
    item: &DirItem,
    fopts: &FolderOptions,
    dopts: &DiffOptions,
    norm: &Normalizer,
    cancel: Option<&AtomicBool>,
    statistics: Option<&mut Option<FileStatistics>>,
    reuse_only: bool,
) -> FileCompare {
    let mut perf = crate::perf_monitor::op("folder.compare.file").total();
    if perf.active() {
        let rel = item.rel_path();
        if !rel.is_empty() {
            perf.set("path", rel);
        }
        perf.set(
            "method",
            match fopts.method {
                CompareMethod::FullContents => "full",
                CompareMethod::QuickContents => "quick",
                CompareMethod::BinaryContents => "binary",
                CompareMethod::Date => "date",
                CompareMethod::DateSize => "date_size",
                CompareMethod::Size => "size",
            },
        );
        let bytes = item.size.iter().copied().flatten().sum::<u64>();
        if bytes > 0 {
            perf.set_bytes(bytes);
        }
    }
    let n = paths.len();
    if fopts.method == CompareMethod::FullContents
        && paths
            .iter()
            .any(|p| super::unpacker::find(dopts, p).is_some_and(|c| c.compares_by_text()))
    {
        let docs = paths
            .iter()
            .map(|p| super::unpacker::load_compare_doc(p, dopts, cancel))
            .collect::<Result<Vec<_>>>()?;
        let mut statistics = statistics;
        return without_hash(pairwise(n, false, |a, b| {
            let refs = [docs[a].lines.as_slice(), docs[b].lines.as_slice()];
            let mut result = super::diff::compute_with(&refs, dopts, comments::for_path(&paths[a]));
            super::diff::include_doc_formats(&mut result, &[&docs[a], &docs[b]], dopts);
            if n == 2 {
                if let Some(out) = statistics.as_deref_mut() {
                    if statistics_fresh(paths, item) {
                        *out = ChangeStats::from_diff(&result, Unit::ExtractedLines)
                            .map(FileStatistics::TwoWay);
                    }
                }
            }
            Ok(result.is_identical())
        }));
    }
    let tol = fopts.time_tolerance_secs;
    let (size, mtime) = (&item.size, &item.mtime);
    match fopts.method {
        CompareMethod::Size => without_hash(pairwise(n, false, |a, b| Ok(size[a] == size[b]))),
        CompareMethod::Date => without_hash(pairwise(n, false, |a, b| {
            Ok(time_eq(mtime[a], mtime[b], tol))
        })),
        CompareMethod::DateSize => without_hash(pairwise(n, false, |a, b| {
            Ok(size[a] == size[b] && time_eq(mtime[a], mtime[b], tol))
        })),
        CompareMethod::QuickContents | CompareMethod::BinaryContents => {
            let binary = fopts.method == CompareMethod::BinaryContents;
            without_hash(pairwise(n, binary, |a, b| {
                same_bytes(&paths[a], &paths[b], size[a], size[b])
            }))
        }
        CompareMethod::FullContents => full_contents(
            paths,
            item,
            norm,
            (dopts, fopts.structured),
            LOAD_LIMIT,
            statistics,
            reuse_only,
        ),
    }
}

fn three_way_status(
    n: usize,
    e01: bool,
    e12: bool,
    e02: bool,
    binary: bool,
) -> (CmpStatus, Option<usize>, bool) {
    if n == 2 {
        let st = if e01 {
            CmpStatus::Identical
        } else {
            CmpStatus::Different
        };
        return (st, None, binary);
    }
    if e01 && e12 {
        return (CmpStatus::Identical, None, binary);
    }
    let side = if e02 {
        Some(1)
    } else if e01 {
        Some(2)
    } else if e12 {
        Some(0)
    } else {
        None
    };
    (CmpStatus::Different, side, binary)
}

/// Re-reads metadata and recompares a single file item in place.
pub fn refresh_file_item(
    items: &mut [DirItem],
    idx: usize,
    roots: &[PathBuf],
    fopts: &FolderOptions,
    dopts: &DiffOptions,
) {
    let n = roots.len();
    {
        let it = &mut items[idx];
        it.change_stats = None;
        for (side, root) in roots.iter().enumerate().take(n) {
            let p = it.path(root);
            match std::fs::metadata(&p) {
                Ok(md) => {
                    it.exists[side] = true;
                    it.size[side] = if md.is_dir() { None } else { Some(md.len()) };
                    it.mtime[side] = md.modified().ok();
                    it.ctime[side] = change_time(&md);
                }
                Err(_) => {
                    it.exists[side] = false;
                    it.size[side] = None;
                    it.mtime[side] = None;
                    it.ctime[side] = None;
                }
            }
        }
        if !it.is_dir {
            if it.exists[..n].iter().all(|&e| e) {
                let paths: Vec<PathBuf> = roots.iter().map(|r| it.path(r)).collect();
                let snapshot = it.clone();
                let norm = Normalizer::new(dopts);
                match compare_files_with_cancel(&paths, &snapshot, fopts, dopts, &norm, None) {
                    Ok((st, side, bin, sha)) => {
                        it.status = st;
                        it.diff_side = side;
                        it.binary = bin;
                        it.error = None;
                        it.byte_sha256 = sha;
                    }
                    Err(e) => {
                        it.status = CmpStatus::Error;
                        it.diff_side = None;
                        it.binary = false;
                        // With its cause, as the scan gives it.
                        it.error = Some(format!("{e:#}"));
                        it.byte_sha256 = [None, None, None];
                    }
                }
            } else {
                it.status = CmpStatus::Unique;
                it.diff_side = None;
                it.binary = false;
                it.error = None;
                it.byte_sha256 = [None, None, None];
            }
        }
    }
    aggregate(items, n);
}

/// Copies a file or folder over `to`. Refuses to copy a file onto itself (also through a link),
/// which would empty it, and a folder into itself, which would never end.
#[cfg(test)]
pub fn copy_recursive(from: &Path, to: &Path) -> Result<()> {
    copy_under(
        from,
        to,
        to.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
        None,
    )
}

/// Copies below the chosen destination root, optionally keeping only files selected by the filter.
pub fn copy_under(
    from: &Path,
    to: &Path,
    destination: &Path,
    keep: Option<(&FileFilter, &str)>,
) -> Result<()> {
    // Match chosen names as the source folder's filesystem does.
    let filter = keep
        .filter(|_| from.is_dir())
        .map(|(filter, _)| filter.with_name_fold(NameFold::of(&[from.to_path_buf()])));
    let keep = keep.map(|(original, rel)| (filter.as_ref().unwrap_or(original), rel));
    check_below(to, destination)?;
    let src = std::fs::canonicalize(from).with_context(|| format!("{}", from.display()))?;
    let source = std::fs::metadata(&src)?;
    if !source.is_dir() && !source.is_file() {
        bail!("{}: not a regular file", from.display());
    }
    let mut dest = to.to_path_buf();
    let mut missing = Vec::new();
    let dest = loop {
        match std::fs::canonicalize(&dest) {
            Ok(d) => break missing.into_iter().rev().fold(d, |d, n| d.join(n)),
            Err(_) => match (dest.parent(), dest.file_name()) {
                (Some(parent), Some(name)) => {
                    missing.push(name.to_owned());
                    dest = parent.to_path_buf();
                }
                _ => break to.to_path_buf(),
            },
        }
    };
    let file_identity = |path: &Path| {
        super::fsutil::open_regular(path)
            .and_then(same_file::Handle::from_file)
            .ok()
    };
    if dest == src
        || (source.is_dir() && dest.starts_with(&src))
        || (source.is_file()
            && file_identity(from).is_some_and(|src| Some(src) == file_identity(to)))
    {
        bail!(
            "{}: {} -> {}",
            tr("msg.copy_into_itself"),
            from.display(),
            to.display()
        );
    }
    let keep = keep.map(|(filter, rel)| (filter, rel.to_string()));
    copy_tree(
        from,
        to,
        destination,
        &dest,
        &mut Vec::new(),
        keep.as_ref().map(|(f, r)| (*f, r.as_str())),
    )
}

fn check_below(path: &Path, root: &Path) -> Result<()> {
    if !path
        .strip_prefix(root)
        .or_else(|err| {
            if root == Path::new(".") && path.is_relative() {
                Ok(path)
            } else {
                Err(err)
            }
        })
        .is_ok_and(|rel| {
            !rel.as_os_str().is_empty()
                && rel
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
        })
    {
        bail!("{}: {}", tr("msg.outside_folder"), path.display());
    }
    Ok(())
}

fn check_destination_dirs(start: &Path, root: &Path) -> Result<()> {
    let relative;
    let start = if root == Path::new(".") {
        relative = root.join(start.strip_prefix(root).unwrap_or(start));
        relative.as_path()
    } else {
        start
    };
    // The compare root itself may be a symlink or junction the user opened; only parents
    // created under it are refused when they are links.
    for dir in start
        .ancestors()
        .take_while(|p| p.starts_with(root) && *p != root)
    {
        match std::fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() && !destination_link(&m) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(_) => bail!("{}: {}", tr("msg.outside_folder"), dir.display()),
        }
    }
    Ok(())
}

pub(super) fn destination_link(md: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT includes directory junctions.
        md.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    md.file_type().is_symlink()
}

/// `inside` holds the folders being copied around `from`, so a link back to one of them stops
/// the copy instead of repeating it forever. With `keep`, only what the filter keeps is copied
/// of a folder, `from` being at the path given.
fn copy_tree(
    from: &Path,
    to: &Path,
    destination: &Path,
    output: &Path,
    inside: &mut Vec<PathBuf>,
    keep: Option<(&FileFilter, &str)>,
) -> Result<()> {
    let md = std::fs::metadata(from).with_context(|| format!("{}", from.display()))?;
    // Check every destination directory from the selected path down, including junctions.
    let dir = if md.is_dir() {
        to
    } else {
        to.parent().unwrap_or(destination)
    };
    check_destination_dirs(dir, destination)?;
    if md.is_dir() {
        let real = std::fs::canonicalize(from)?;
        if inside.contains(&real) || real.starts_with(output) || output.starts_with(&real) {
            bail!("{}: {}", tr("msg.copy_into_itself"), from.display());
        }
        std::fs::create_dir_all(to)?;
        inside.push(real);
        for e in std::fs::read_dir(from)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = keep.map(|(_, rel)| {
                if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                }
            });
            if let (Some((filter, _)), Some(rel)) = (keep, &rel) {
                let dir = std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir());
                let kept = if dir {
                    filter.include_dir(rel, &name)
                } else {
                    filter.include_file(rel, &name)
                };
                if !kept {
                    continue;
                }
            }
            let keep = keep
                .zip(rel.as_deref())
                .map(|((filter, _), rel)| (filter, rel));
            copy_tree(
                &e.path(),
                &to.join(e.file_name()),
                destination,
                output,
                inside,
                keep,
            )?;
        }
        inside.pop();
    } else {
        super::fsutil::copy_atomic(from, to, false)?;
    }
    Ok(())
}

pub fn delete_under(path: &Path, root: &Path, use_recycle_bin: bool) -> Result<()> {
    check_below(path, root)?;
    check_destination_dirs(path.parent().unwrap_or(root), root)?;
    delete_path(path, use_recycle_bin)
}

pub fn delete_path(path: &Path, use_recycle_bin: bool) -> Result<()> {
    // Not followed: a link whose target is gone is still there to delete.
    let Ok(md) = std::fs::symlink_metadata(path) else {
        bail!("{} does not exist", path.display());
    };
    if use_recycle_bin {
        // Never deleted for good instead: whoever chose the trash expects to get it back.
        return trash::delete(path).context("not moved to the trash, so not deleted");
    }
    if md.is_dir() {
        std::fs::remove_dir_all(path)?;
    } else if let Err(e) = std::fs::remove_file(path) {
        // Windows removes a link to a folder, or a junction, as a folder.
        if !(cfg!(windows) && md.file_type().is_symlink()) {
            return Err(e.into());
        }
        std::fs::remove_dir(path)?;
    }
    Ok(())
}

pub fn status_counts(items: &[DirItem]) -> (usize, usize, usize, usize) {
    let (mut same, mut diff, mut uniq, mut err) = (0, 0, 0, 0);
    for it in items {
        if it.is_dir {
            if it.status == CmpStatus::Error && it.error.is_some() {
                err += 1;
            }
            continue;
        }
        match it.status {
            CmpStatus::Identical => same += 1,
            CmpStatus::Different => diff += 1,
            CmpStatus::Unique => uniq += 1,
            CmpStatus::Error => err += 1,
            CmpStatus::NotCompared | CmpStatus::Pending => {}
        }
    }
    (same, diff, uniq, err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_listed_link_has_the_size_of_its_target_and_a_link_to_no_file_is_special() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.bin");
        std::fs::write(&target, vec![7u8; 5000]).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("file-link")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("gone"), dir.path().join("dangling")).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("sub"), dir.path().join("dir-link")).unwrap();
        let entries = list_dir(dir.path(), false, true).unwrap();
        let entry = |name: &str| entries.iter().find(|e| e.name == name).unwrap();
        let link = entry("file-link");
        assert!(!link.is_dir && !link.special);
        assert_eq!(link.size, 5000);
        assert_eq!(
            link.mtime,
            std::fs::metadata(&target).unwrap().modified().ok()
        );
        for name in ["dangling", "dir-link"] {
            let e = entry(name);
            assert!(!e.is_dir && e.special, "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_listing_reads_size_and_time_from_the_enumeration_and_skips_hidden_names() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            SetFileAttributesW, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN,
        };

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, b"abc").unwrap();
        std::fs::write(dir.path().join(".secret"), b"hidden").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let md = std::fs::metadata(&path).unwrap();
        let entries = list_dir(dir.path(), false, true).unwrap();
        let entry = |name: &str| entries.iter().find(|e| e.name == name).unwrap();
        let note = entry("note.txt");
        assert!(!note.is_dir && !note.special);
        assert_eq!(note.size, 3);
        assert_eq!(note.mtime, md.modified().ok());
        assert!(entry("sub").is_dir);
        assert_eq!(entry(".secret").size, 6);

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        let set = unsafe {
            SetFileAttributesW(
                wide.as_ptr(),
                FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_ARCHIVE,
            )
        };
        assert_ne!(set, 0);
        let skipped = list_dir(dir.path(), true, false).unwrap();
        assert!(skipped
            .iter()
            .all(|e| e.name != "note.txt" && e.name != ".secret"));
        assert!(skipped.iter().any(|e| e.name == "sub"));
        let kept = list_dir(dir.path(), false, false).unwrap();
        assert!(kept.iter().any(|e| e.name == "note.txt"));
    }

    #[test]
    fn structured_files_equal_by_structure_are_identical_only_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let roots: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| dir.path().join(n)).collect();
        let files = [
            (
                "conf.json",
                "{\"a\": 1, \"b\": [1, 2]}",
                "{\n  \"b\": [1, 2],\n  \"a\": 1\n}\n",
            ),
            (
                "conf.yaml",
                "a: 1\nb: [1, 2]\n",
                "# same\nb:\n  - 1\n  - 2\na: 1\n",
            ),
            ("conf.toml", "a = 1\n", "a = 1.0 # same\n"),
            ("conf.xml", "<r a='1' b='2'/>", "<r b=\"2\" a=\"1\"></r>"),
            ("notes.txt", "a b", "a  b"),
            ("changed.json", "{\"a\": 1}", "{\"a\": 2}"),
        ];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        for (name, a, b) in files {
            std::fs::write(roots[0].join(name), a).unwrap();
            std::fs::write(roots[1].join(name), b).unwrap();
            std::fs::write(roots[2].join(name), a).unwrap();
        }
        let dopts = DiffOptions::default();
        let norm = Normalizer::new(&dopts);
        let status = |fopts: &FolderOptions, name: &str, n: usize| {
            let paths: Vec<PathBuf> = roots[..n].iter().map(|r| r.join(name)).collect();
            let mut item = DirItem {
                rel_dir: String::new(),
                name: name.into(),
                is_dir: false,
                exists: [true; 3],
                size: [None; 3],
                mtime: [None; 3],
                ctime: [None; 3],
                status: CmpStatus::Pending,
                diff_side: None,
                binary: false,
                error: None,
                depth: 0,
                parent: None,
                children: Vec::new(),
                byte_sha256: [None, None, None],
                change_stats: None,
            };
            for (side, path) in paths.iter().enumerate() {
                item.size[side] = Some(std::fs::metadata(path).unwrap().len());
            }
            let (status, diff_side, binary, _) =
                compare_files_with_cancel(&paths, &item, fopts, &dopts, &norm, None).unwrap();
            (status, diff_side, binary)
        };
        let mut fopts = FolderOptions::default();
        for (name, _, _) in files {
            assert_eq!(status(&fopts, name, 2).0, CmpStatus::Different, "{name}");
        }
        fopts.structured = true;
        for (name, _, _) in &files[..4] {
            assert_eq!(status(&fopts, name, 2).0, CmpStatus::Identical, "{name}");
            assert_eq!(status(&fopts, name, 3).0, CmpStatus::Identical, "{name}");
        }
        for name in ["notes.txt", "changed.json"] {
            assert_eq!(status(&fopts, name, 2).0, CmpStatus::Different, "{name}");
        }
        assert_eq!(
            status(&fopts, "changed.json", 3),
            (CmpStatus::Different, Some(1), false)
        );
        // byte methods are not affected
        fopts.method = CompareMethod::QuickContents;
        assert_eq!(status(&fopts, "conf.json", 2).0, CmpStatus::Different);
    }

    #[test]
    fn refreshing_a_file_gone_from_a_side_forgets_its_old_error() {
        let dir = tempfile::tempdir().unwrap();
        let roots: Vec<PathBuf> = ["a", "b"].iter().map(|n| dir.path().join(n)).collect();
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("f.txt"), "x").unwrap();
        let mut items = vec![DirItem {
            rel_dir: String::new(),
            name: "f.txt".into(),
            is_dir: false,
            exists: [true, true, false],
            size: [Some(1), Some(1), None],
            mtime: [None; 3],
            ctime: [None; 3],
            status: CmpStatus::Error,
            diff_side: None,
            binary: true,
            error: Some("cannot read".into()),
            depth: 0,
            parent: None,
            children: Vec::new(),
            byte_sha256: [None, None, None],
            change_stats: None,
        }];
        let (fopts, dopts) = (FolderOptions::default(), DiffOptions::default());
        refresh_file_item(&mut items, 0, &roots, &fopts, &dopts);
        assert_eq!(items[0].status, CmpStatus::Unique);
        assert_eq!((items[0].error.as_deref(), items[0].binary), (None, false));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_whose_target_is_gone_can_be_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path().join("gone"), &link).unwrap();
        delete_path(&link, false).unwrap();
        assert!(std::fs::symlink_metadata(&link).is_err());
        assert!(delete_path(&link, false).is_err());
    }

    /// The text of a program is only its header and section table, which two different builds
    /// can share, so programs are compared by their bytes.
    #[test]
    fn programs_with_the_same_header_and_different_code_are_different() {
        let dir = tempfile::tempdir().unwrap();
        let mut header = vec![0u8; 64];
        header[..4].copy_from_slice(b"\x7fELF");
        header[4] = 2;
        header[5] = 1;
        header[6] = 1;
        let paths = [dir.path().join("a/lib.so"), dir.path().join("b/lib.so")];
        for (path, code) in paths.iter().zip([b"code one", b"code two"]) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, [header.as_slice(), code].concat()).unwrap();
        }
        let dopts = DiffOptions::default();
        assert!(super::super::unpacker::find(&dopts, &paths[0]).is_some());
        let mut item = DirItem {
            rel_dir: String::new(),
            name: "lib.so".into(),
            is_dir: false,
            exists: [true, true, false],
            size: [Some(72), Some(72), None],
            mtime: [None; 3],
            ctime: [None; 3],
            status: CmpStatus::Pending,
            diff_side: None,
            binary: false,
            error: None,
            depth: 0,
            parent: None,
            children: Vec::new(),
            byte_sha256: [None, None, None],
            change_stats: None,
        };
        let fopts = FolderOptions::default();
        assert_eq!(fopts.method, CompareMethod::FullContents);
        let norm = Normalizer::new(&dopts);
        let status = compare_files_with_cancel(&paths, &item, &fopts, &dopts, &norm, None);
        assert_eq!(status.unwrap().0, CmpStatus::Different);
        std::fs::copy(&paths[0], &paths[1]).unwrap();
        item.status = CmpStatus::Pending;
        let status = compare_files_with_cancel(&paths, &item, &fopts, &dopts, &norm, None);
        assert_eq!(status.unwrap().0, CmpStatus::Identical);
    }

    #[test]
    fn only_byte_exact_compares_trust_an_identical_result() {
        assert!(CompareMethod::QuickContents.trusts_identical_bytes());
        assert!(CompareMethod::BinaryContents.trusts_identical_bytes());
        assert!(!CompareMethod::FullContents.trusts_identical_bytes());
        assert!(!CompareMethod::DateSize.trusts_identical_bytes());
    }

    /// A folder copied through a filter is copied without what the filter leaves out, at paths
    /// relative to the compared root.
    #[test]
    fn a_folder_copied_through_a_filter_leaves_out_what_it_does() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for file in [
            "lib/util.c",
            "lib/.svn/entries",
            "lib/deep/x.c",
            "lib/.gitignore",
        ] {
            let path = root.join("left").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, file).unwrap();
        }
        let filter = FileFilter::resolve(
            "[F] Exclude Source Control",
            &super::super::filter::builtin_filters(),
        );
        let (from, to) = (root.join("left/lib"), root.join("right/lib"));
        copy_under(&from, &to, &root.join("right"), Some((&filter, "lib"))).unwrap();
        assert!(to.join("util.c").is_file() && to.join("deep/x.c").is_file());
        assert!(!to.join(".svn").exists() && !to.join(".gitignore").exists());
        // Without a filter, all of it, as before.
        copy_recursive(&from, &root.join("all/lib")).unwrap();
        assert!(root.join("all/lib/.svn/entries").is_file());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_non_unicode_filename_cannot_alias_a_different_file() {
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let invalid = std::ffi::OsStr::from_bytes(b"item-\xff.txt");
        std::fs::write(dir.path().join(invalid), "native").unwrap();
        std::fs::write(dir.path().join("item-�.txt"), "unicode").unwrap();
        let error = list_dir(dir.path(), false, true).err().unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn recursive_copy_refuses_a_linked_destination_directory() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        let to = dir.path().join("to");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(from.join("nested")).unwrap();
        std::fs::create_dir(&to).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(from.join("nested/a.txt"), "source").unwrap();
        std::fs::write(outside.join("a.txt"), "keep").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, to.join("nested")).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .current_dir(dir.path())
            .args(["/C", "mklink", "/J", r"to\nested", "outside"])
            .status()
            .unwrap()
            .success());
        assert!(copy_recursive(&from, &to).is_err());
        assert_eq!(
            std::fs::read_to_string(outside.join("a.txt")).unwrap(),
            "keep"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_source_link_into_the_output_is_never_copied_recursively() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let output = dir.path().join("output");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(&output).unwrap();
        std::os::unix::fs::symlink(&output, source.join("loop")).unwrap();
        assert!(copy_under(&source, &output, dir.path(), None).is_err());
        assert!(!output.join("loop").exists());
    }

    #[cfg(unix)]
    #[test]
    fn deleting_a_selected_path_refuses_a_linked_parent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("destination");
        let outside = temp.path().join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "keep").unwrap();
        let link = root.join("nested");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(delete_under(&link.join("keep.txt"), &root, false).is_err());
        delete_under(&link, &root, false).unwrap();
        assert!(outside.join("keep.txt").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_compare_root_that_is_itself_a_symlink_still_accepts_copy_and_delete() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real");
        let root = temp.path().join("link-root");
        let source = temp.path().join("source.txt");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("old.txt"), "old").unwrap();
        std::fs::write(&source, "new").unwrap();
        std::os::unix::fs::symlink(&real, &root).unwrap();
        copy_under(&source, &root.join("copied.txt"), &root, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(real.join("copied.txt")).unwrap(),
            "new"
        );
        delete_under(&root.join("old.txt"), &root, false).unwrap();
        assert!(!real.join("old.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn copying_a_single_file_refuses_a_linked_destination_parent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("destination");
        let outside = temp.path().join("outside");
        let source = temp.path().join("source.txt");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(&source, "new").unwrap();
        std::fs::write(outside.join("target.txt"), "keep").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("nested")).unwrap();
        assert!(copy_under(&source, &root.join("nested/target.txt"), &root, None).is_err());
        assert_eq!(
            std::fs::read_to_string(outside.join("target.txt")).unwrap(),
            "keep"
        );
    }

    #[cfg(unix)]
    #[test]
    fn named_pipes_are_reported_without_opening_them() {
        let dir = tempfile::tempdir().unwrap();
        let roots = vec![dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
            assert!(std::process::Command::new("mkfifo")
                .arg(root.join("pipe"))
                .status()
                .unwrap()
                .success());
        }
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::parse_mask("*.*"),
            fopts: &FolderOptions::default(),
            dopts: &DiffOptions::default(),
            progress: &Progress::default(),
        }
        .run();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].status, CmpStatus::Error);
        let out = dir.path().join("output");
        assert!(copy_recursive(&roots[0].join("pipe"), &out).is_err());
        assert!(!out.exists());
    }

    #[test]
    fn refuses_to_copy_onto_itself_or_into_itself() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub/deeper")).unwrap();
        std::fs::write(root.join("sub/f.txt"), "keep\n").unwrap();
        assert!(copy_recursive(&root.join("sub/f.txt"), &root.join("sub/./f.txt")).is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("sub/f.txt")).unwrap(),
            "keep\n"
        );
        assert!(copy_recursive(&root.join("sub"), &root.join("sub/deeper/new/sub")).is_err());
        copy_recursive(&root.join("sub"), &root.join("copy/sub")).unwrap();
        assert!(root.join("copy/sub/f.txt").is_file());
        copy_recursive(&root.join("sub/f.txt"), &root.join("copy/sub/f.txt")).unwrap();

        std::fs::hard_link(root.join("sub/f.txt"), root.join("hard.txt")).unwrap();
        assert!(copy_recursive(&root.join("sub/f.txt"), &root.join("hard.txt")).is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("hard.txt")).unwrap(),
            "keep\n"
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("sub"), root.join("sub/deeper/up")).unwrap();
            assert!(copy_recursive(&root.join("sub"), &root.join("looped")).is_err());
        }
    }

    #[test]
    fn name_keys_fold_case_and_unicode_form_only_as_asked() {
        let (composed, decomposed) = ("Caf\u{e9}.txt", "cafe\u{301}.TXT");
        let both = NameFold {
            case: true,
            unicode: true,
        };
        assert_eq!(both.key(composed), both.key(decomposed));
        let case_only = NameFold {
            case: true,
            unicode: false,
        };
        assert_ne!(case_only.key(composed), case_only.key(decomposed));
        assert_eq!(case_only.key("A.txt"), case_only.key("a.txt"));
        let unicode_only = NameFold {
            case: false,
            unicode: true,
        };
        assert_eq!(
            unicode_only.key("caf\u{e9}"),
            unicode_only.key("cafe\u{301}")
        );
        assert_ne!(unicode_only.key("A.txt"), unicode_only.key("a.txt"));
    }

    #[test]
    fn names_one_side_lists_twice_pair_with_their_own_spelling() {
        let fold = NameFold {
            case: true,
            unicode: false,
        };
        let left = vec![("A.txt", false), ("a.txt", false), ("B.txt", false)];
        let right = vec![("a.txt", false), ("A.txt", false), ("b.txt", false)];
        let keys = row_keys(&[left, right], fold);
        // Each spelling of the clashing name has a row of its own, on both sides alike.
        assert_eq!(keys[0][0], keys[1][1]);
        assert_eq!(keys[0][1], keys[1][0]);
        assert_ne!(keys[0][0], keys[0][1]);
        // A name no side lists twice still matches in other case.
        assert_eq!(keys[0][2], keys[1][2]);
        // A file and a folder of one name are two rows, not a clash.
        let keys = row_keys(&[vec![("x", false), ("X", true)]], fold);
        assert_eq!(keys[0][0].2, "");
        assert_eq!(keys[0][1].2, "");
    }

    #[test]
    fn names_match_in_either_unicode_form_where_the_file_system_does() {
        let composed = "caf\u{e9}.txt";
        let decomposed = "cafe\u{301}.txt";
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::fs::write(a.path().join(composed), "x").unwrap();
        std::fs::write(b.path().join(decomposed), "x").unwrap();
        let roots = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        let progress = Progress::default();
        let filter = FileFilter::default();
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &filter,
            fopts: &fopts,
            dopts: &dopts,
            progress: &progress,
        }
        .run();
        let files: Vec<_> = items.iter().filter(|i| !i.is_dir).collect();
        if NameFold::of(&roots).unicode {
            assert_eq!(files.len(), 1, "{files:?}");
            assert_eq!(files[0].status, CmpStatus::Identical);
        } else {
            assert_eq!(files.len(), 2, "{files:?}");
            assert!(files.iter().all(|f| f.status == CmpStatus::Unique));
        }
        // APFS and HFS+ find either form.
        if cfg!(target_os = "macos") {
            assert!(NameFold::of(&roots).unicode);
        }
    }

    /// A small case-sensitive APFS volume mounted at `at` while it lives, or `None` where
    /// `hdiutil` cannot make one.
    #[cfg(target_os = "macos")]
    struct Mounted(PathBuf);

    #[cfg(target_os = "macos")]
    impl Mounted {
        fn case_sensitive(image: &Path, at: &Path) -> Option<Self> {
            let run = |args: &[&std::ffi::OsStr]| {
                std::process::Command::new("/usr/bin/hdiutil")
                    .args(args)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            };
            let made = run(&[
                "create".as_ref(),
                "-size".as_ref(),
                "8m".as_ref(),
                "-fs".as_ref(),
                "Case-sensitive APFS".as_ref(),
                "-volname".as_ref(),
                "om".as_ref(),
                image.as_os_str(),
            ]);
            std::fs::create_dir_all(at).ok()?;
            let attached = made
                && run(&[
                    "attach".as_ref(),
                    "-nobrowse".as_ref(),
                    "-mountpoint".as_ref(),
                    at.as_os_str(),
                    image.as_os_str(),
                ]);
            attached.then(|| Mounted(at.to_path_buf()))
        }
    }

    #[cfg(target_os = "macos")]
    impl Drop for Mounted {
        fn drop(&mut self) {
            let _ = std::process::Command::new("/usr/bin/hdiutil")
                .args(["detach", "-force"])
                .arg(&self.0)
                .stdout(std::process::Stdio::null())
                .status();
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_case_sensitive_volume_mounted_inside_a_root_keeps_its_names_apart() {
        let work = tempfile::tempdir().unwrap();
        let (a, b) = (work.path().join("a"), work.path().join("b"));
        std::fs::create_dir_all(a.join("vol")).unwrap();
        // On the right, so that a row named as the left spells it would be looked up there
        // under a name the volume does not have.
        let Some(_mounted) = Mounted::case_sensitive(&work.path().join("v.dmg"), &b.join("vol"))
        else {
            eprintln!("hdiutil could not mount a volume; not tested");
            return;
        };
        let roots = vec![a.clone(), b.clone()];
        if !NameFold::of(&roots).case {
            eprintln!("the roots are case-sensitive themselves; not tested");
            return;
        }
        std::fs::write(a.join("vol/Readme.txt"), "same").unwrap();
        std::fs::write(b.join("vol/README.txt"), "same").unwrap();
        std::fs::write(b.join("vol/x.txt"), "1").unwrap();
        std::fs::write(b.join("vol/X.txt"), "2").unwrap();
        // Outside the volume, case is still ignored.
        std::fs::write(a.join("Top.txt"), "t").unwrap();
        std::fs::write(b.join("top.txt"), "t").unwrap();
        let progress = Progress::default();
        let filter = FileFilter::default();
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &filter,
            fopts: &fopts,
            dopts: &dopts,
            progress: &progress,
        }
        .run();
        let row = |rel_dir: &str, name: &str| {
            items
                .iter()
                .find(|i| i.rel_dir == rel_dir && i.name == name)
                .unwrap_or_else(|| panic!("{rel_dir}/{name}: {items:?}"))
        };
        // Two names on the case-sensitive volume: neither row is looked up under the other.
        assert_eq!(row("vol", "Readme.txt").exists[..2], [true, false]);
        assert_eq!(row("vol", "README.txt").exists[..2], [false, true]);
        assert_eq!(row("vol", "x.txt").exists[..2], [false, true]);
        assert_eq!(row("vol", "X.txt").exists[..2], [false, true]);
        assert!(
            items.iter().all(|i| i.status != CmpStatus::Error),
            "{items:?}"
        );
        assert_eq!(row("", "Top.txt").status, CmpStatus::Identical);
        // The merge's checks see the volume the same way.
        let folds = Folds::new(&roots);
        assert!(!folds.of_folder("vol").case);
        assert!(folds.of_folder("").case);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_on_one_side_only_is_judged_by_its_own_root() {
        let work = tempfile::tempdir().unwrap();
        let (a, b) = (work.path().join("a"), work.path().join("b"));
        let Some(_mounted) = Mounted::case_sensitive(&work.path().join("v.dmg"), &a) else {
            eprintln!("hdiutil could not mount a volume; not tested");
            return;
        };
        std::fs::create_dir_all(b.join("x")).unwrap();
        let roots = vec![a, b];
        let folds = Folds::new(&roots);
        // `x` is only on the right, on the right root's own volume: nothing mounted there.
        assert_eq!(folds.of_folder("x"), NameFold::of(&roots));
        assert!(!folds.of_folder("x").case);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_inside_a_mounted_volume_matches_names_as_the_volume_does() {
        let work = tempfile::tempdir().unwrap();
        let (a, b) = (work.path().join("a"), work.path().join("b"));
        let Some(_mounted) = Mounted::case_sensitive(&work.path().join("v.dmg"), &a.join("m"))
        else {
            eprintln!("hdiutil could not mount a volume; not tested");
            return;
        };
        for root in [&a, &b] {
            std::fs::create_dir_all(root.join("m/sub/deeper")).unwrap();
            std::fs::create_dir_all(root.join("plain/sub")).unwrap();
        }
        let roots = vec![a, b];
        let folds = Folds::new(&roots);
        if !folds.of_folder("").case {
            eprintln!("the roots are case-sensitive themselves; not tested");
            return;
        }
        // Below the mount point, as the mounted volume does, however deep.
        assert!(!folds.of_folder("m").case);
        assert!(!folds.of_folder("m/sub").case);
        assert!(!folds.of_folder("m/sub/deeper").case);
        // Elsewhere, as the roots do.
        assert_eq!(folds.of_folder("plain/sub"), folds.of_folder(""));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_filtered_copy_matches_chosen_names_as_the_folder_copied_does() {
        let work = tempfile::tempdir().unwrap();
        let vol = work.path().join("vol");
        let Some(_mounted) = Mounted::case_sensitive(&work.path().join("v.dmg"), &vol) else {
            eprintln!("hdiutil could not mount a volume; not tested");
            return;
        };
        let (from, to) = (vol.join("src"), vol.join("dst"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join("A.txt"), "upper").unwrap();
        std::fs::write(from.join("a.txt"), "lower").unwrap();
        let filter = FileFilter::Only(
            Box::new(FileFilter::parse_mask("*.*")),
            std::sync::Arc::new(crate::core::filter::Chosen::new(["src/A.txt".to_string()])),
        );
        copy_under(&from, &to, to.parent().unwrap(), Some((&filter, "src"))).unwrap();
        let mut copied: Vec<String> = std::fs::read_dir(&to)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        copied.sort();
        assert_eq!(copied, ["A.txt"]);
        assert_eq!(std::fs::read_to_string(to.join("A.txt")).unwrap(), "upper");
    }

    #[test]
    fn folder_compare() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::fs::write(a.path().join("same.txt"), "x\n").unwrap();
        std::fs::write(b.path().join("same.txt"), "x\r\n").unwrap();
        std::fs::write(a.path().join("diff.txt"), "1\n").unwrap();
        std::fs::write(b.path().join("diff.txt"), "2\n").unwrap();
        std::fs::create_dir(a.path().join("sub")).unwrap();
        std::fs::write(a.path().join("sub").join("only.txt"), "o").unwrap();
        let roots = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        let progress = Progress::default();
        let filter = FileFilter::default();
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &filter,
            fopts: &fopts,
            dopts: &dopts,
            progress: &progress,
        }
        .run();
        let find = |n: &str| items.iter().find(|i| i.name == n).unwrap();
        assert_eq!(find("same.txt").status, CmpStatus::Identical);
        assert_eq!(find("diff.txt").status, CmpStatus::Different);
        assert_eq!(find("sub").status, CmpStatus::Unique);
        assert_eq!(find("only.txt").status, CmpStatus::Unique);
    }

    #[test]
    fn streamed_updates_rebuild_the_result() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for root in [a.path(), b.path()] {
            std::fs::create_dir_all(root.join("deep").join("er")).unwrap();
            std::fs::create_dir(root.join("empty")).unwrap();
            std::fs::create_dir(root.join("same")).unwrap();
            std::fs::write(root.join("same").join("s.txt"), "s").unwrap();
        }
        std::fs::write(a.path().join("deep").join("er").join("d.txt"), "1").unwrap();
        std::fs::write(b.path().join("deep").join("er").join("d.txt"), "2").unwrap();
        std::fs::write(a.path().join("deep").join("u.txt"), "u").unwrap();
        let roots = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        let progress = Progress::live();
        let filter = FileFilter::default();
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &filter,
            fopts: &fopts,
            dopts: &dopts,
            progress: &progress,
        }
        .run();

        let updates = progress.take_updates();
        let mut streamed: Vec<DirItem> = Vec::new();
        for it in updates.items {
            if let Some(p) = it.parent {
                let idx = streamed.len();
                streamed[p].children.push(idx);
            }
            streamed.push(it);
        }
        for o in updates.results {
            o.apply(&mut streamed);
        }
        aggregate(&mut streamed, 2);

        let summary = |v: &[DirItem]| -> Vec<(String, CmpStatus, Vec<usize>)> {
            v.iter()
                .map(|i| (i.rel_path(), i.status, i.children.clone()))
                .collect()
        };
        assert_eq!(summary(&streamed), summary(&items));
        let find = |n: &str| items.iter().find(|i| i.rel_path() == n).unwrap();
        assert_eq!(find("deep").status, CmpStatus::Different);
        assert_eq!(find("deep/er").status, CmpStatus::Different);
        assert_eq!(find("empty").status, CmpStatus::Identical);
        assert_eq!(find("same").status, CmpStatus::Identical);
        assert_eq!(progress.total.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn large_and_small_files_compare_alike() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        let text: String = (0..60_000).map(|i| format!("line {i}\n")).collect();
        let mut binary = vec![0u8; 2 * CHUNK];
        binary[5] = 1;
        let mut binary2 = binary.clone();
        *binary2.last_mut().unwrap() = 9;
        let cases = [
            (
                "same",
                text.as_bytes().to_vec(),
                text.as_bytes().to_vec(),
                true,
            ),
            (
                "eol",
                text.as_bytes().to_vec(),
                text.replace('\n', "\r\n").into_bytes(),
                true,
            ),
            (
                "text",
                text.as_bytes().to_vec(),
                text.replace("line 7\n", "x\n").into_bytes(),
                false,
            ),
            ("bin", binary.clone(), binary.clone(), true),
            ("bin2", binary, binary2, false),
        ];
        let dopts = DiffOptions::default();
        let norm = Normalizer::new(&dopts);
        for (name, a, b, equal) in cases {
            let paths = vec![
                write(&format!("{name}.a"), &a),
                write(&format!("{name}.b"), &b),
            ];
            let mut item = DirItem {
                rel_dir: String::new(),
                name: name.into(),
                is_dir: false,
                exists: [true, true, false],
                size: [Some(a.len() as u64), Some(b.len() as u64), None],
                mtime: [None; 3],
                ctime: [None; 3],
                status: CmpStatus::Pending,
                diff_side: None,
                binary: false,
                error: None,
                depth: 0,
                parent: None,
                children: Vec::new(),
                byte_sha256: [None, None, None],
                change_stats: None,
            };
            let expected = if equal {
                CmpStatus::Identical
            } else {
                CmpStatus::Different
            };
            for limit in [0, LOAD_LIMIT] {
                let (status, _, _, _) =
                    full_contents(&paths, &item, &norm, (&dopts, false), limit, None, false)
                        .unwrap();
                assert_eq!(status, expected, "{name} with load limit {limit}");
            }
            item.size[1] = item.size[0];
            let quick = same_bytes(&paths[0], &paths[1], item.size[0], item.size[1]).unwrap();
            assert_eq!(quick, a == b, "{name} byte compare");
        }
    }

    #[test]
    fn unscanned_folders_stay_pending() {
        let mut items = vec![DirItem {
            rel_dir: String::new(),
            name: "dir".into(),
            is_dir: true,
            exists: [true, true, false],
            size: [None; 3],
            mtime: [None; 3],
            ctime: [None; 3],
            status: CmpStatus::Pending,
            diff_side: None,
            binary: false,
            error: None,
            depth: 0,
            parent: None,
            children: Vec::new(),
            byte_sha256: [None, None, None],
            change_stats: None,
        }];
        aggregate(&mut items, 2);
        assert_eq!(items[0].status, CmpStatus::Pending);
    }

    /// The bulk listing has to agree with `stat` on type, size and time, including a link.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_directory_listing_matches_stat() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("plain.txt"), b"hello").unwrap();
        std::fs::write(root.join("café.txt"), "é".as_bytes()).unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join(".hidden"), b"h").unwrap();
        std::fs::create_dir(root.join(".oxidemerge-undo-1")).unwrap();
        std::os::unix::fs::symlink("plain.txt", root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink("missing", root.join("gone.txt")).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(root.join("plain.txt"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let mut bulk = super::list_dir_macos(root, true, true).unwrap();
        let mut portable = super::list_dir_portable(root, true, true).unwrap();
        bulk.sort_by_key(|e| e.name.clone());
        portable.sort_by_key(|e| e.name.clone());
        let show = |e: &super::Entry| {
            format!(
                "{} dir={} special={} size={} mtime={:?} ctime={:?} dev={:?}",
                e.name, e.is_dir, e.special, e.size, e.mtime, e.ctime, e.device
            )
        };
        let bulk: Vec<_> = bulk.iter().map(show).collect();
        let portable: Vec<_> = portable.iter().map(show).collect();
        assert_eq!(bulk, portable);
        assert!(portable.iter().any(|s| s.starts_with("plain.txt")));
        assert!(portable.iter().any(|s| s.starts_with("café.txt")));
        assert!(portable.iter().all(|s| !s.starts_with('.')));
        use std::os::unix::fs::MetadataExt;
        let plan = super::list_for_plan(root).unwrap();
        let plain = plan.iter().find(|e| e.name == "plain.txt").unwrap();
        let dev = std::fs::symlink_metadata(root.join("plain.txt"))
            .unwrap()
            .dev();
        assert_eq!(plain.device, Some(dev));
        let plain_md = std::fs::symlink_metadata(root.join("plain.txt")).unwrap();
        assert_eq!(plain.ctime, super::change_time(&plain_md));
        assert!(plain.ctime.is_some());
        assert!(plain.is_file && !plain.is_link);
        let link = plan.iter().find(|e| e.name == "link.txt").unwrap();
        assert!(link.is_link && !link.is_file);
    }

    /// The plan listing has to agree with `stat` on size and time, and with the file's volume
    /// serial, so a sync can trust a pair without opening every file.
    #[cfg(windows)]
    #[test]
    fn windows_plan_listing_matches_stat() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("plain.txt"), b"hello").unwrap();
        std::fs::write(root.join("café.txt"), "é".as_bytes()).unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("nested.txt"), b"nest").unwrap();
        std::fs::write(root.join(".hidden"), b"h").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(root.join("plain.txt"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let plan = super::list_for_plan(root).unwrap();
        let check = |name: &str, path: &std::path::Path| {
            let e = plan.iter().find(|e| e.name == name).unwrap();
            let md = std::fs::symlink_metadata(path).unwrap();
            assert!(e.is_file && !e.is_link && !e.is_dir, "{name}");
            assert_eq!(e.size, md.len(), "{name}");
            assert_eq!(e.mtime, md.modified().ok(), "{name}");
            let serial = super::super::folder_sync::volume_of_path(path);
            assert_eq!(e.device, serial, "{name}");
            assert_eq!(e.device, super::volume_serial(root), "{name}");
        };
        check("plain.txt", &root.join("plain.txt"));
        check("café.txt", &root.join("café.txt"));
        check(".hidden", &root.join(".hidden"));
        let sub = super::list_for_plan(&root.join("sub")).unwrap();
        let nested = sub.iter().find(|e| e.name == "nested.txt").unwrap();
        let nested_path = root.join("sub").join("nested.txt");
        let md = std::fs::symlink_metadata(&nested_path).unwrap();
        assert_eq!(nested.size, md.len());
        assert_eq!(nested.mtime, md.modified().ok());
        assert_eq!(
            nested.device,
            super::super::folder_sync::volume_of_path(&nested_path)
        );
        assert!(plan
            .iter()
            .any(|e| e.name == "sub" && e.is_dir && !e.is_file));
    }
}
