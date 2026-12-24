//! A long list of numbers, written one after the other and read in stretches, and bytes sorted into
//! shelves: in memory while there are few, else in a temporary file that has no name and is gone
//! with the program, however that ends.
use anyhow::{ensure, Context, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

/// Numbers of one list held in memory (16 MiB).
const IN_MEMORY: usize = 2 << 20;
/// Bytes of all temporary files together.
const ON_DISK: u64 = 32 << 30;
static USED: AtomicU64 = AtomicU64::new(0);
/// The most bytes there were at once, for the benchmarks.
#[cfg(test)]
pub static MOST: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub struct Spill {
    /// The numbers after those in the file.
    memory: Vec<u64>,
    file: Option<File>,
    in_file: u64,
    limit: usize,
}

impl Spill {
    pub fn new() -> Spill {
        Spill::with_limit(IN_MEMORY)
    }

    fn with_limit(limit: usize) -> Spill {
        let mut out = Spill::default();
        out.limit = limit;
        out
    }

    pub fn len(&self) -> u64 {
        self.in_file + self.memory.len() as u64
    }

    pub fn push(&mut self, value: u64) -> Result<()> {
        if self.memory.len() >= self.limit {
            self.flush().context("temporary file")?;
        }
        self.memory.push(value);
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        let bytes = self.memory.len() as u64 * 8;
        let used = USED.fetch_add(bytes, Ordering::Relaxed);
        #[cfg(test)]
        MOST.fetch_max(used + bytes, Ordering::Relaxed);
        self.in_file += self.memory.len() as u64;
        ensure!(
            used + bytes <= ON_DISK,
            "the files have more lines than there is room for"
        );
        let file = match &mut self.file {
            Some(file) => file,
            None => self.file.insert(tempfile::tempfile()?),
        };
        file.seek(SeekFrom::End(0))?;
        let mut out = Vec::with_capacity(1 << 16);
        for part in self.memory.chunks(1 << 13) {
            super::cancel::check();
            out.clear();
            out.extend(part.iter().flat_map(|v| v.to_le_bytes()));
            file.write_all(&out)?;
        }
        self.memory.clear();
        Ok(())
    }

    /// The numbers in `range`, as far as there are.
    pub fn read(&mut self, range: Range<u64>) -> Result<Vec<u64>> {
        let range = range.start..range.end.min(self.len());
        let mut out = Vec::with_capacity(range.end.saturating_sub(range.start) as usize);
        let in_file = range.start..range.end.min(self.in_file);
        if let Some(file) = self.file.as_mut().filter(|_| !in_file.is_empty()) {
            file.seek(SeekFrom::Start(in_file.start * 8))?;
            let mut left = (in_file.end - in_file.start) as usize * 8;
            let mut buf = vec![0; left.min(1 << 16)];
            while left > 0 {
                let part = left.min(buf.len());
                file.read_exact(&mut buf[..part])
                    .context("temporary file")?;
                let numbers = buf[..part].as_chunks::<8>().0;
                out.extend(numbers.iter().map(|v| u64::from_le_bytes(*v)));
                left -= part;
            }
        }
        let from = range.start.max(self.in_file) - self.in_file;
        let to = range.end.max(self.in_file) - self.in_file;
        if from < to {
            out.extend_from_slice(&self.memory[from as usize..to as usize]);
        }
        Ok(out)
    }
}

impl Drop for Spill {
    fn drop(&mut self) {
        USED.fetch_sub(self.in_file * 8, Ordering::Relaxed);
    }
}

/// Bytes put on a number of shelves in any order, and read a shelf at a time.
pub struct Shelves {
    /// What was put on each shelf after its blocks.
    held: Vec<Vec<u8>>,
    /// Where the blocks of each shelf are in the file.
    blocks: Vec<Vec<Range<u64>>>,
    /// The bytes of a shelf held before they are written.
    block: usize,
    file: Option<File>,
    in_file: u64,
}

impl Shelves {
    pub fn new(count: usize, block: usize) -> Shelves {
        Shelves {
            held: vec![Vec::new(); count],
            blocks: vec![Vec::new(); count],
            block,
            file: None,
            in_file: 0,
        }
    }

    pub fn count(&self) -> usize {
        self.held.len()
    }

    /// Puts `pieces`, one after the other, behind what is on `shelf`.
    pub fn put(&mut self, shelf: usize, pieces: &[&[u8]]) -> Result<()> {
        let held = &mut self.held[shelf];
        for piece in pieces {
            held.extend_from_slice(piece);
        }
        if held.len() < self.block {
            return Ok(());
        }
        let bytes = held.len() as u64;
        let used = USED.fetch_add(bytes, Ordering::Relaxed);
        #[cfg(test)]
        MOST.fetch_max(used + bytes, Ordering::Relaxed);
        let start = self.in_file;
        self.in_file += bytes;
        ensure!(
            used + bytes <= ON_DISK,
            "the files have more records than there is room for"
        );
        let file = match &mut self.file {
            Some(file) => file,
            None => self
                .file
                .insert(tempfile::tempfile().context("temporary file")?),
        };
        file.seek(SeekFrom::Start(start))?;
        file.write_all(held).context("temporary file")?;
        held.clear();
        self.blocks[shelf].push(start..self.in_file);
        Ok(())
    }

    /// All that is on `shelf`.
    pub fn read(&self, shelf: usize) -> Result<Vec<u8>> {
        let (blocks, held) = (&self.blocks[shelf], &self.held[shelf]);
        let long: u64 = blocks.iter().map(|b| b.end - b.start).sum();
        let mut out = Vec::with_capacity(long as usize + held.len());
        for block in blocks {
            super::cancel::check();
            let mut file = self.file.as_ref().context("temporary file")?;
            file.seek(SeekFrom::Start(block.start))?;
            let read = file.take(block.end - block.start).read_to_end(&mut out);
            let read = read.context("temporary file")? as u64;
            ensure!(read == block.end - block.start, "temporary file");
        }
        out.extend_from_slice(held);
        Ok(out)
    }
}

impl Drop for Shelves {
    fn drop(&mut self) {
        USED.fetch_sub(self.in_file, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelves_keep_what_is_put_on_them_apart_and_in_order() {
        for block in [1, 5, 64, 1 << 20] {
            let mut shelves = Shelves::new(3, block);
            let mut want = vec![Vec::new(); 3];
            for n in 0..400u16 {
                let shelf = usize::from(n * 7 % 11 % 3);
                let bytes = vec![n as u8; usize::from(n % 5)];
                shelves.put(shelf, &[&bytes, b"|"]).unwrap();
                want[shelf].extend([&bytes[..], b"|"].concat());
                // What is there can be read while more follows.
                assert_eq!(shelves.read(shelf).unwrap(), want[shelf]);
            }
            assert_eq!(shelves.file.is_some(), block < 1 << 20);
            for (shelf, want) in want.iter().enumerate() {
                assert_eq!(shelves.read(shelf).unwrap(), *want);
            }
        }
        assert_eq!(Shelves::new(2, 8).read(1).unwrap(), b"");
    }

    #[test]
    fn lists_read_the_same_from_memory_and_from_a_file() {
        for limit in [1, 7, 100, 1000] {
            let mut list = Spill::with_limit(limit);
            for v in 0..500u64 {
                list.push(v * 3).unwrap();
            }
            assert_eq!(list.len(), 500);
            assert_eq!(list.file.is_some(), limit < 500);
            for range in [0..500, 3..4, 499..600, 98..103, 200..200, 700..800] {
                let want: Vec<u64> = range.clone().filter(|v| *v < 500).map(|v| v * 3).collect();
                assert_eq!(list.read(range).unwrap(), want);
            }
            // More can follow once it was read.
            list.push(7).unwrap();
            assert_eq!(list.read(499..501).unwrap(), [499 * 3, 7]);
        }
    }
}
