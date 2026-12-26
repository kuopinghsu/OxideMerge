//! A file read at any position without holding it, that notices when it is no longer the file it
//! was when it was opened.
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// The file was changed, replaced or cut short since it was opened.
#[derive(Debug)]
pub struct Changed(pub PathBuf);

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} changed while it was compared", self.0.display())
    }
}

impl std::error::Error for Changed {}

/// The device and the number of a file on it.
#[cfg(unix)]
type Place = (u64, u64);
#[cfg(windows)]
type Place = crate::core::folder_sync::ObjectId;

/// What tells a file from the one that was there before, without reading it.
#[derive(Clone, Debug)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    /// Where the system tells it.
    place: Option<Place>,
}

impl Stamp {
    fn new(meta: &std::fs::Metadata, place: Option<Place>) -> Stamp {
        Stamp {
            len: meta.len(),
            modified: meta.modified().ok(),
            place,
        }
    }

    #[cfg(unix)]
    fn of(file: &std::fs::File) -> std::io::Result<Stamp> {
        Ok(Self::with_place(&file.metadata()?))
    }

    /// Of the file that `path` leads to now.
    #[cfg(unix)]
    fn at(path: &Path) -> std::io::Result<Stamp> {
        Ok(Self::with_place(&std::fs::metadata(path)?))
    }

    #[cfg(unix)]
    fn with_place(meta: &std::fs::Metadata) -> Stamp {
        use std::os::unix::fs::MetadataExt;
        Self::new(meta, Some((meta.dev(), meta.ino())))
    }

    #[cfg(windows)]
    fn of(file: &std::fs::File) -> std::io::Result<Stamp> {
        Ok(Self::new(&file.metadata()?, Place::from_file(file).ok()))
    }

    /// Of the file that `path` leads to now. Windows tells the number of an open file only. This one
    /// is opened for that alone and not to read, which also works while others have it open.
    #[cfg(windows)]
    fn at(path: &Path) -> std::io::Result<Stamp> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
        std::fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .and_then(|file| Self::of(&file))
            .or_else(|_| Ok(Self::new(&std::fs::metadata(path)?, None)))
    }

    /// Whether `now` can be of the same file, unchanged. Two files written one after the other can
    /// have the same time, as Windows gives it, and a copy has that of the original: only their
    /// places tell those apart.
    fn is_still(&self, now: &Stamp) -> bool {
        let same_place = match (&self.place, &now.place) {
            (Some(place), Some(now)) => place == now,
            _ => true,
        };
        self.len == now.len && self.modified == now.modified && same_place
    }
}

enum Bytes {
    File(std::fs::File),
    #[cfg(test)]
    Memory(Vec<u8>),
}

pub struct Source {
    bytes: Bytes,
    len: u64,
    path: PathBuf,
    stamp: Option<Stamp>,
    /// Tells the blocks of this source from those of others in the cache.
    pub(super) id: u64,
}

static NEXT: AtomicU64 = AtomicU64::new(0);

impl Source {
    pub fn open(path: &Path) -> Result<Source> {
        let open = || {
            let file = crate::core::fsutil::open_regular(path)?;
            let stamp = Stamp::of(&file)?;
            std::io::Result::Ok((file, stamp))
        };
        let (file, stamp) = open().with_context(|| path.display().to_string())?;
        Ok(Source {
            bytes: Bytes::File(file),
            len: stamp.len,
            path: path.to_path_buf(),
            stamp: Some(stamp),
            id: NEXT.fetch_add(1, Ordering::Relaxed),
        })
    }

    #[cfg(test)]
    pub fn memory(bytes: impl Into<Vec<u8>>) -> Source {
        let bytes = bytes.into();
        Source {
            len: bytes.len() as u64,
            bytes: Bytes::Memory(bytes),
            path: PathBuf::from("memory"),
            stamp: None,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Fills `buf` from position `at`, less only at the end of the file. A file that ends before
    /// it did when it was opened has [`Changed`].
    pub fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<usize> {
        let left = self.len.saturating_sub(at);
        let want = usize::try_from(left).map_or(buf.len(), |left| left.min(buf.len()));
        let mut got = 0;
        while got < want {
            match self.read_some(at + got as u64, &mut buf[got..want]) {
                Ok(0) => return Err(Changed(self.path.clone()).into()),
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e).with_context(|| self.path.display().to_string()),
            }
        }
        Ok(want)
    }

    fn read_some(&self, at: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        match &self.bytes {
            #[cfg(unix)]
            Bytes::File(file) => std::os::unix::fs::FileExt::read_at(file, buf, at),
            #[cfg(windows)]
            Bytes::File(file) => std::os::windows::fs::FileExt::seek_read(file, buf, at),
            #[cfg(test)]
            Bytes::Memory(bytes) => {
                let from = &bytes[at as usize..];
                let n = from.len().min(buf.len());
                buf[..n].copy_from_slice(&from[..n]);
                Ok(n)
            }
        }
    }

    /// Fails with [`Changed`] when the file, or what is at its path now, is not as it was opened.
    pub fn check_fresh(&self) -> Result<()> {
        let Some(stamp) = &self.stamp else {
            return Ok(());
        };
        let still = |now: std::io::Result<Stamp>| now.is_ok_and(|now| stamp.is_still(&now));
        let held = match &self.bytes {
            Bytes::File(file) => still(Stamp::of(file)),
            #[cfg(test)]
            Bytes::Memory(_) => false,
        };
        if held && still(Stamp::at(&self.path)) {
            return Ok(());
        }
        Err(Changed(self.path.clone()).into())
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        super::cache::forget(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_beyond_four_gibibytes_are_read() {
        use std::io::{Seek, SeekFrom, Write};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sparse");
        let at = (5u64 << 30) + 7;
        let mut file = std::fs::File::create(&path).unwrap();
        if file.set_len(at).is_err() || file.seek(SeekFrom::Start(at)).is_err() {
            eprintln!("skipped: no sparse file here");
            return;
        }
        file.write_all(b"end").unwrap();
        drop(file);
        let source = Source::open(&path).unwrap();
        assert_eq!(source.len(), at + 3);
        let mut buf = [1; 8];
        assert_eq!(source.read_at(at - 2, &mut buf).unwrap(), 5);
        assert_eq!(&buf[..5], b"\0\0end");
        assert_eq!(source.read_at(at + 3, &mut buf).unwrap(), 0);
        assert_eq!(source.read_at(u64::MAX, &mut buf).unwrap(), 0);
        let block = super::super::cache::block(&source, at / super::super::cache::BLOCK as u64);
        assert!(block.unwrap().ends_with(b"end"));
    }

    #[test]
    fn a_file_that_changes_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        std::fs::write(&path, vec![1; 100]).unwrap();
        let source = Source::open(&path).unwrap();
        source.check_fresh().unwrap();
        // Cut short in place: the reader has the same file, which now ends sooner.
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(50).unwrap();
        let error = source.read_at(40, &mut [0; 40]).unwrap_err();
        assert!(error.is::<Changed>(), "{error:#}");
        assert!(source.check_fresh().unwrap_err().is::<Changed>());
        drop(file);

        // Another file of the same length and time in its place.
        std::fs::write(&path, vec![1; 100]).unwrap();
        let source = Source::open(&path).unwrap();
        source.check_fresh().unwrap();
        let time = std::fs::metadata(&path).unwrap().modified().unwrap();
        let other = dir.path().join("g");
        std::fs::write(&other, vec![2; 100]).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&other);
        file.unwrap().set_modified(time).unwrap();
        if std::fs::rename(&other, &path).is_ok() {
            assert!(source.check_fresh().is_err());
        }
        assert!(Source::open(dir.path()).is_err());
    }
}
