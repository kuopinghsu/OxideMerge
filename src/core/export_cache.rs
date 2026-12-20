//! The bytes of files just written into a temporary export of a revision, kept so the compare
//! that follows reads them from memory instead of opening the new files again.
//!
//! Opening a file that was only just written is slow on Windows: the antivirus scans it then,
//! about 5 ms a file on one thread, which for a whole revision of a few thousand files took
//! longer than everything else the compare does. A file read from here is never opened, so it is
//! only scanned if someone opens it later, such as by showing its differences.
//!
//! An entry is used only while the file on disk still has the size and modification time it
//! was written with; otherwise the file is read as usual. The cache holds at most
//! [`MAX_TOTAL`] bytes, and no file larger than [`MAX_FILE`]. What was kept for an export is
//! dropped once its folder is gone, as when the compare showing it is closed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// The most bytes kept in all.
const MAX_TOTAL: usize = 256 << 20;
/// The largest file kept, as large as the largest file an export streams.
pub(crate) const MAX_FILE: usize = 64 << 20;
/// How often a lookup looks for exports that are gone.
const SWEEP_EVERY: Duration = Duration::from_secs(5);

struct Entry {
    bytes: Arc<[u8]>,
    mtime: SystemTime,
    /// The folder of the export the file was written into.
    root: Arc<Path>,
}

#[derive(Default)]
struct Cache {
    files: HashMap<PathBuf, Entry>,
    /// The folders of the exports with files kept.
    roots: Vec<Arc<Path>>,
    total: usize,
    swept: Option<Instant>,
}

impl Cache {
    fn remove(&mut self, path: &Path) {
        if let Some(old) = self.files.remove(path) {
            self.total -= old.bytes.len();
        }
    }

    /// Drops the files of every export whose folder is gone.
    fn sweep(&mut self) {
        self.swept = Some(Instant::now());
        let before = self.roots.len();
        self.roots.retain(|r| r.exists());
        if self.roots.len() != before {
            let live = &self.roots;
            self.files
                .retain(|_, e| live.iter().any(|r| Arc::ptr_eq(r, &e.root)));
            self.total = self.files.values().map(|e| e.bytes.len()).sum();
        }
    }
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Cache) -> T) -> T {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Cache::default))
}

/// Keeps `bytes` as the contents of `path`, just written into the export in folder `root`
/// with modification time `mtime`. Nothing is kept for a file too large, or when the cache is
/// full even after dropping the files of exports already removed.
pub(crate) fn insert(root: &Path, path: PathBuf, bytes: Arc<[u8]>, mtime: SystemTime) {
    if bytes.len() > MAX_FILE {
        return;
    }
    with(|c| {
        c.remove(&path);
        if c.total + bytes.len() > MAX_TOTAL {
            c.sweep();
            if c.total + bytes.len() > MAX_TOTAL {
                return;
            }
        }
        let root = match c.roots.iter().find(|r| ***r == *root) {
            Some(r) => Arc::clone(r),
            None => {
                let r: Arc<Path> = Arc::from(root);
                c.roots.push(Arc::clone(&r));
                r
            }
        };
        c.total += bytes.len();
        c.files.insert(path, Entry { bytes, mtime, root });
    });
}

/// The bytes of `path` as they were written, while the file still has that size and
/// modification time and is a regular file.
pub(crate) fn get(path: &Path) -> Option<Arc<[u8]>> {
    let (bytes, mtime) = with(|c| {
        if c.swept.is_none_or(|at| at.elapsed() >= SWEEP_EVERY) {
            c.sweep();
        }
        c.files.get(path).map(|e| (Arc::clone(&e.bytes), e.mtime))
    })?;
    let md = std::fs::symlink_metadata(path).ok()?;
    if md.is_file() && md.len() == bytes.len() as u64 && md.modified().ok() == Some(mtime) {
        Some(bytes)
    } else {
        forget(path);
        None
    }
}

/// Drops what is kept for `path`.
pub(crate) fn forget(path: &Path) {
    with(|c| c.remove(path));
}

/// Drops what is kept for every file under folder `root`.
pub(crate) fn forget_under(root: &Path) {
    with(|c| {
        c.files.retain(|p, _| !p.starts_with(root));
        c.total = c.files.values().map(|e| e.bytes.len()).sum();
        let files = &c.files;
        c.roots
            .retain(|r| files.values().any(|e| Arc::ptr_eq(r, &e.root)));
    });
}

/// A file opened for a compare: from the cache when it is there, otherwise from disk.
pub(crate) enum Source {
    File(std::fs::File),
    Memory(std::io::Cursor<Arc<[u8]>>),
}

impl std::io::Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Source::File(f) => f.read(buf),
            Source::Memory(m) => m.read(buf),
        }
    }
}

/// Opens regular file `path` for reading, from the cache when its bytes are kept, as
/// [`super::fsutil::open_regular`] would otherwise.
pub(crate) fn open(path: &Path) -> std::io::Result<Source> {
    if let Some(bytes) = get(path) {
        return Ok(Source::Memory(std::io::Cursor::new(bytes)));
    }
    super::fsutil::open_regular(path).map(Source::File)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn kept_bytes_are_read_until_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, b"from disk").unwrap();
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        // Same size as on disk, other bytes: only the cache could give these.
        insert(
            dir.path(),
            path.clone(),
            Arc::from(&b"from mem!"[..]),
            mtime,
        );
        let mut got = Vec::new();
        open(&path).unwrap().read_to_end(&mut got).unwrap();
        assert_eq!(got, b"from mem!");
        // A rewrite of another size goes to disk.
        std::fs::write(&path, b"rewritten on disk").unwrap();
        got.clear();
        open(&path).unwrap().read_to_end(&mut got).unwrap();
        assert_eq!(got, b"rewritten on disk");
        assert!(get(&path).is_none(), "the stale entry is dropped");
    }

    #[test]
    fn files_under_a_folder_are_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.txt");
        std::fs::write(&path, b"x").unwrap();
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        insert(dir.path(), path.clone(), Arc::from(&b"x"[..]), mtime);
        assert!(get(&path).is_some());
        forget_under(dir.path());
        assert!(get(&path).is_none());
    }

    #[test]
    fn an_export_removed_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("export");
        std::fs::create_dir(&root).unwrap();
        let path = root.join("c.txt");
        std::fs::write(&path, b"abc").unwrap();
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        insert(&root, path.clone(), Arc::from(&b"abc"[..]), mtime);
        assert!(with(|c| c.files.contains_key(&path)));
        std::fs::remove_dir_all(&root).unwrap();
        with(Cache::sweep);
        assert!(
            !with(|c| c.files.contains_key(&path)),
            "its bytes are no longer held"
        );
        assert!(!with(|c| c.roots.iter().any(|r| **r == *root)));
    }

    #[test]
    fn a_folder_or_a_missing_file_is_not_served() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone.txt");
        insert(
            dir.path(),
            gone.clone(),
            Arc::from(&b""[..]),
            SystemTime::UNIX_EPOCH,
        );
        assert!(get(&gone).is_none());
        assert!(open(dir.path()).is_err(), "a folder is still refused");
    }
}
