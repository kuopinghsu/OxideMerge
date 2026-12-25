//! Comparing files that are too large to hold: they are read in blocks, positions are 64-bit, and
//! what is kept of them is a few numbers for each line or difference. Nothing here writes to a
//! compared file.
//!
//! Two lines or ranges of bytes are only ever called equal after they were compared; a hash
//! decides at most what is worth comparing. A result that had to give up precision to stay within
//! its room says so ([`text::TextDiff::exact`], [`binary::BinaryDiff::exact`]).
pub mod align;
pub mod binary;
pub mod cache;
pub mod lines;
pub mod report;
pub mod source;
pub mod spill;
pub mod text;

use super::cancel;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// When files are compared in parts instead of as a whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// When the files would take more memory than [`AUTO_ABOVE`].
    #[default]
    Auto,
    Always,
    Never,
}

/// The estimated memory from which on files are compared in parts.
pub const AUTO_ABOVE: u64 = 2 << 30;

/// About how much memory the views that hold their files take for files of `size` bytes together,
/// as measured in `docs/benchmarks.md`: the bytes themselves, or 3.5 times that for text.
pub fn estimated_memory(size: u64, binary: bool) -> u64 {
    if binary {
        size
    } else {
        size.saturating_mul(7) / 2
    }
}

/// Whether two files are to be compared in parts.
pub fn wanted(mode: Mode, paths: &[impl AsRef<Path>], binary: bool) -> bool {
    if paths.len() != 2 {
        return false;
    }
    let sizes = paths.iter().map(|p| {
        let meta = std::fs::metadata(p.as_ref()).ok()?;
        meta.is_file().then_some(meta.len())
    });
    let Some(sizes) = sizes.collect::<Option<Vec<u64>>>() else {
        return false;
    };
    match mode {
        Mode::Auto => estimated_memory(sizes.iter().sum(), binary) > AUTO_ABOVE,
        Mode::Always => true,
        Mode::Never => false,
    }
}

/// What a comparison is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Waiting,
    Reading,
    Comparing,
    Checking,
}

/// How far a comparison is, read by the window while it runs.
#[derive(Default)]
pub struct Progress {
    phase: AtomicU8,
    done: AtomicU64,
    total: AtomicU64,
}

impl Progress {
    pub fn begin(&self, phase: Phase, total: u64) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.phase.store(phase as u8, Ordering::Relaxed);
    }

    pub fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
    }

    /// The phase and the part of it that is done, if that is known.
    pub fn now(&self) -> (Phase, Option<f32>) {
        let phase = match self.phase.load(Ordering::Relaxed) {
            1 => Phase::Reading,
            2 => Phase::Comparing,
            3 => Phase::Checking,
            _ => Phase::Waiting,
        };
        let total = self.total.load(Ordering::Relaxed);
        let done = self.done.load(Ordering::Relaxed).min(total);
        (phase, (total > 0).then_some(done as f32 / total as f32))
    }
}

/// Comparisons of large files that run at the same time; each has its share of the memory.
const AT_ONCE: usize = 2;
static RUNNING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// The right to run one of the comparisons of large files, given back when dropped.
pub struct Turn(());

impl Turn {
    /// Waits until fewer than [`AT_ONCE`] run, or leaves with the job of this thread.
    pub fn wait() -> Turn {
        let mut running = RUNNING.0.lock().unwrap_or_else(|e| e.into_inner());
        while *running >= AT_ONCE {
            let waited = RUNNING.1.wait_timeout(running, Duration::from_millis(50));
            running = waited.unwrap_or_else(|e| e.into_inner()).0;
            cancel::check();
        }
        *running += 1;
        Turn(())
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *RUNNING.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        RUNNING.1.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_compared_in_parts_when_they_would_take_too_much_memory() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, len: u64| {
            let path = dir.path().join(name);
            std::fs::File::create(&path).unwrap().set_len(len).unwrap();
            path
        };
        let (small, large) = (file("s", 10), file("l", 700 << 20));
        assert!(!wanted(Mode::Auto, &[&small, &small], false));
        assert!(wanted(Mode::Auto, &[&small, &large], false));
        assert!(!wanted(Mode::Auto, &[&small, &large], true));
        assert!(wanted(Mode::Always, &[&small, &small], true));
        assert!(!wanted(Mode::Never, &[&large, &large], false));
        assert!(!wanted(Mode::Always, &[&small, &small, &small], true));
        assert!(!wanted(
            Mode::Always,
            &[&small, &dir.path().to_path_buf()],
            true
        ));
    }

    #[test]
    fn no_more_than_two_comparisons_run_and_a_waiting_one_can_be_stopped() {
        let turns = [Turn::wait(), Turn::wait()];
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let waiting = std::thread::spawn(move || cancel::run(flag, Turn::wait).is_none());
        std::thread::sleep(Duration::from_millis(20));
        assert!(!waiting.is_finished());
        stop.store(true, Ordering::Relaxed);
        assert!(waiting.join().unwrap());
        let next = std::thread::spawn(|| drop(Turn::wait()));
        drop(turns);
        next.join().unwrap();
    }
}
