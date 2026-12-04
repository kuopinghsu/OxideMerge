//! Optional UI performance monitor for analysing frame cost.
//!
//! Off by default. Set `OXIDEMERGE_PERF_LOG` to enable:
//! - `1`, `true`, or `yes` — write summaries to stderr
//! - a file path — append summaries to that file
//! - `0`, `false`, or `no` — stay off
//!
//! When disabled, [`frame_begin`], [`frame_end`], and [`scope`] are cheap no-ops.
//!
//! Call [`frame_begin`] on egui pass 0 and [`frame_end`] on **every** pass. Multi-pass
//! frames keep the same start time and finalize when the next frame begins (or on
//! [`flush_on_exit`]), so pass 1+ work is included.
//!
//! [`scope`] may be used from any thread; samples are merged on the next
//! [`frame_end`] / [`flush_on_exit`] on the UI thread.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const ENV: &str = "OXIDEMERGE_PERF_LOG";
const FLUSH_EVERY: Duration = Duration::from_secs(1);

static ENABLED: AtomicBool = AtomicBool::new(false);
static INIT: OnceLock<()> = OnceLock::new();
static STATE: Mutex<Option<Monitor>> = Mutex::new(None);
/// Section samples live here (not in [`STATE`]) so [`Scope::drop`] cannot deadlock
/// with [`frame_begin`] / [`frame_end`], and so worker threads can record too.
static PENDING: Mutex<Vec<(&'static str, f32)>> = Mutex::new(Vec::new());
static WRITE_FAILED: AtomicBool = AtomicBool::new(false);
static POISON_LOGGED: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
static FORCE: AtomicBool = AtomicBool::new(false);

/// Whether the monitor is active. Cached after the first read of `OXIDEMERGE_PERF_LOG`.
pub fn enabled() -> bool {
    #[cfg(test)]
    if FORCE.load(Ordering::Relaxed) {
        return ENABLED.load(Ordering::Relaxed);
    }
    ensure_init();
    ENABLED.load(Ordering::Relaxed)
}

/// Marks the start of a UI frame (call on egui pass 0 only).
///
/// Commits any open multi-pass frame from the previous visual frame first.
pub fn frame_begin() {
    if !enabled() {
        return;
    }
    let _ = with_monitor(|mon| {
        mon.commit_open_frame();
        mon.frame_start = Some(Instant::now());
        mon.frame_end_at = None;
        if !mon.started {
            mon.window_start = Instant::now();
            mon.started = true;
        }
    });
}

/// Notes the end of the current egui pass. Call on every pass so multi-pass layout
/// is included; the sample is committed on the next [`frame_begin`] or flush.
///
/// Pass `may_flush = false` when egui will discard this pass (`Context::will_discard`)
/// so section stats from pass 0 and pass 1 of the same visual frame stay in one window.
pub fn frame_end(may_flush: bool) {
    if !enabled() {
        return;
    }
    drain_pending_sections();
    let _ = with_monitor(|mon| {
        if mon.frame_start.is_some() {
            mon.frame_end_at = Some(Instant::now());
        }
        if may_flush {
            mon.maybe_flush();
        }
    });
}

/// Writes any buffered samples. Call from app exit so the last window is not lost.
pub fn flush_on_exit() {
    // Use enabled() so a never-drawn window still parses OXIDEMERGE_PERF_LOG
    // (and so we match the frame hooks' init path).
    if !enabled() {
        return;
    }
    drain_pending_sections();
    let _ = with_monitor(|mon| {
        mon.commit_open_frame();
        if !mon.frames.is_empty() || !mon.sections.is_empty() {
            mon.flush();
        }
    });
}

/// Times a named section while the returned guard is alive. No-op when disabled.
///
/// Safe from any thread: samples are queued and merged on [`frame_end`] /
/// [`flush_on_exit`]. Ready for targeted call sites; none are wired yet.
#[allow(dead_code)]
pub fn scope(name: &'static str) -> Scope {
    if !enabled() {
        return Scope { name, start: None };
    }
    Scope {
        name,
        start: Some(Instant::now()),
    }
}

/// RAII timer for a named section.
#[allow(dead_code)]
pub struct Scope {
    name: &'static str,
    start: Option<Instant>,
}

impl Drop for Scope {
    fn drop(&mut self) {
        let Some(start) = self.start.take() else {
            return;
        };
        let ms = start.elapsed().as_secs_f32() * 1000.0;
        match PENDING.lock() {
            Ok(mut pending) => pending.push((self.name, ms)),
            Err(poisoned) => {
                // Keep the sample even if a prior panic poisoned the queue.
                poisoned.into_inner().push((self.name, ms));
            }
        }
    }
}

#[derive(Default)]
struct SectionStats {
    sum_ms: f64,
    max_ms: f32,
    n: u32,
}

enum Sink {
    Stderr,
    File(File),
}

struct Monitor {
    sink: Sink,
    /// Start of the current visual frame (pass 0).
    frame_start: Option<Instant>,
    /// End of the latest pass in that frame.
    frame_end_at: Option<Instant>,
    window_start: Instant,
    /// True after the first [`frame_begin`], so the first FPS window starts then.
    started: bool,
    frames: Vec<f32>,
    sections: HashMap<&'static str, SectionStats>,
}

impl Monitor {
    fn commit_open_frame(&mut self) {
        let Some(start) = self.frame_start.take() else {
            self.frame_end_at = None;
            return;
        };
        let end = self.frame_end_at.take().unwrap_or_else(Instant::now);
        let ms = end.saturating_duration_since(start).as_secs_f32() * 1000.0;
        self.frames.push(ms);
    }

    fn maybe_flush(&mut self) {
        if !self.started || self.window_start.elapsed() < FLUSH_EVERY {
            return;
        }
        // Leave the open visual frame pending so multi-pass timing is not split
        // or double-counted across the flush boundary.
        if self.frames.is_empty() && self.sections.is_empty() {
            self.window_start = Instant::now();
            return;
        }
        self.flush();
    }

    fn flush(&mut self) {
        let elapsed = self.window_start.elapsed().as_secs_f32().max(0.001);
        let n = self.frames.len();
        if n > 0 {
            let line = format_frame_summary(&self.frames, elapsed);
            write_line(&mut self.sink, &line);
        }
        let mut names: Vec<&'static str> = self.sections.keys().copied().collect();
        names.sort_unstable();
        for name in names {
            let Some(stats) = self.sections.get(name) else {
                continue;
            };
            if stats.n == 0 {
                continue;
            }
            let avg = stats.sum_ms / f64::from(stats.n);
            let line = format!(
                "perf section={name} avg_ms={avg:.1} max_ms={:.1} n={}",
                stats.max_ms, stats.n
            );
            write_line(&mut self.sink, &line);
        }
        self.frames.clear();
        self.sections.clear();
        self.window_start = Instant::now();
    }

    fn absorb_sections(&mut self, pending: Vec<(&'static str, f32)>) {
        for (name, ms) in pending {
            let entry = self.sections.entry(name).or_default();
            entry.sum_ms += f64::from(ms);
            entry.max_ms = entry.max_ms.max(ms);
            entry.n = entry.n.saturating_add(1);
        }
    }
}

/// Runs `f` with the live monitor. Returns `false` if the monitor is unavailable
/// (disabled mid-run or poisoned mutex); clears [`ENABLED`] on poison.
fn with_monitor(f: impl FnOnce(&mut Monitor)) -> bool {
    match STATE.lock() {
        Ok(mut guard) => {
            if let Some(mon) = guard.as_mut() {
                f(mon);
                true
            } else {
                false
            }
        }
        Err(_) => {
            disable_after_poison();
            false
        }
    }
}

fn disable_after_poison() {
    ENABLED.store(false, Ordering::Relaxed);
    if !POISON_LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!("{ENV}: performance monitor disabled after an internal lock error");
    }
}

fn take_pending() -> Vec<(&'static str, f32)> {
    match PENDING.lock() {
        Ok(mut pending) => std::mem::take(&mut *pending),
        Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
    }
}

fn restore_pending(samples: Vec<(&'static str, f32)>) {
    if samples.is_empty() {
        return;
    }
    match PENDING.lock() {
        Ok(mut pending) => pending.extend(samples),
        Err(poisoned) => poisoned.into_inner().extend(samples),
    }
}

fn drain_pending_sections() {
    let pending = take_pending();
    if pending.is_empty() {
        return;
    }
    match STATE.lock() {
        Ok(mut guard) => {
            if let Some(mon) = guard.as_mut() {
                mon.absorb_sections(pending);
            } else {
                restore_pending(pending);
            }
        }
        Err(_) => {
            restore_pending(pending);
            disable_after_poison();
        }
    }
}

fn format_frame_summary(frames: &[f32], window_secs: f32) -> String {
    let n = frames.len();
    let sum: f32 = frames.iter().sum();
    let avg = sum / n as f32;
    let min = frames.iter().copied().fold(f32::INFINITY, f32::min);
    let max = frames.iter().copied().fold(0.0_f32, f32::max);
    let p95 = percentile(frames, 0.95);
    let fps = n as f32 / window_secs;
    format!("perf frame_ms avg={avg:.1} min={min:.1} max={max:.1} p95={p95:.1} fps={fps:.1} n={n}")
}

fn percentile(samples: &[f32], p: f32) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let idx = ((sorted.len() as f32 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn write_line(sink: &mut Sink, line: &str) {
    match sink {
        Sink::Stderr => eprintln!("{line}"),
        Sink::File(file) => {
            if writeln!(file, "{line}").and_then(|_| file.flush()).is_err()
                && !WRITE_FAILED.swap(true, Ordering::Relaxed)
            {
                eprintln!("{ENV}: failed to write performance log");
            }
        }
    }
}

fn ensure_init() {
    INIT.get_or_init(|| match parse_env(std::env::var_os(ENV)) {
        None => {
            ENABLED.store(false, Ordering::Relaxed);
        }
        Some(sink) => match STATE.lock() {
            Ok(mut guard) => {
                *guard = Some(Monitor {
                    sink,
                    frame_start: None,
                    frame_end_at: None,
                    window_start: Instant::now(),
                    started: false,
                    frames: Vec::new(),
                    sections: HashMap::new(),
                });
                ENABLED.store(true, Ordering::Relaxed);
            }
            Err(_) => {
                ENABLED.store(false, Ordering::Relaxed);
                eprintln!("{ENV}: could not start performance monitor");
            }
        },
    });
}

fn parse_env(value: Option<std::ffi::OsString>) -> Option<Sink> {
    let value = value.filter(|v| !v.is_empty())?;
    let text = value.to_string_lossy();
    let lower = text.to_ascii_lowercase();
    if matches!(lower.as_str(), "0" | "false" | "no") {
        return None;
    }
    if matches!(lower.as_str(), "1" | "true" | "yes") {
        return Some(Sink::Stderr);
    }
    let path = PathBuf::from(value);
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => Some(Sink::File(file)),
        Err(e) => {
            eprintln!("{ENV}={}: {e}", path.display());
            None
        }
    }
}

#[cfg(test)]
pub(crate) fn force_for_test(on: bool) {
    FORCE.store(on, Ordering::Relaxed);
    ENABLED.store(on, Ordering::Relaxed);
    WRITE_FAILED.store(false, Ordering::Relaxed);
    POISON_LOGGED.store(false, Ordering::Relaxed);
    if let Ok(mut pending) = PENDING.lock() {
        pending.clear();
    }
    // Do not touch INIT: production ensure_init can still run later in this process.
    match STATE.lock() {
        Ok(mut guard) => {
            if on {
                *guard = Some(Monitor {
                    sink: Sink::Stderr,
                    frame_start: None,
                    frame_end_at: None,
                    window_start: Instant::now(),
                    started: false,
                    frames: Vec::new(),
                    sections: HashMap::new(),
                });
            } else {
                *guard = None;
            }
        }
        Err(poisoned) => {
            let mut guard = poisoned.into_inner();
            if on {
                *guard = Some(Monitor {
                    sink: Sink::Stderr,
                    frame_start: None,
                    frame_end_at: None,
                    window_start: Instant::now(),
                    started: false,
                    frames: Vec::new(),
                    sections: HashMap::new(),
                });
            } else {
                *guard = None;
            }
        }
    }
}

#[cfg(test)]
fn take_frames_for_test() -> Vec<f32> {
    match STATE.lock() {
        Ok(mut g) => g
            .as_mut()
            .map(|m| std::mem::take(&mut m.frames))
            .unwrap_or_default(),
        Err(poisoned) => poisoned
            .into_inner()
            .as_mut()
            .map(|m| std::mem::take(&mut m.frames))
            .unwrap_or_default(),
    }
}

#[cfg(test)]
fn abandon_open_frame_for_test() {
    let _ = with_monitor(|mon| {
        mon.frame_start = None;
        mon.frame_end_at = None;
    });
}

#[cfg(test)]
fn section_n_for_test(name: &str) -> u32 {
    drain_pending_sections();
    match STATE.lock() {
        Ok(g) => g
            .as_ref()
            .and_then(|m| m.sections.get(name).map(|s| s.n))
            .unwrap_or(0),
        Err(poisoned) => poisoned
            .into_inner()
            .as_ref()
            .and_then(|m| m.sections.get(name).map(|s| s.n))
            .unwrap_or(0),
    }
}

#[cfg(test)]
fn seed_open_frame_for_test(start: Instant, end: Instant) {
    let _ = with_monitor(|mon| {
        mon.started = true;
        mon.frame_start = Some(start);
        mon.frame_end_at = Some(end);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Serializes tests that toggle the process-wide monitor.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn off_by_default_when_env_unset() {
        assert!(parse_env(None).is_none());
        assert!(parse_env(Some(std::ffi::OsString::from(""))).is_none());
        assert!(parse_env(Some(std::ffi::OsString::from("0"))).is_none());
        assert!(parse_env(Some(std::ffi::OsString::from("false"))).is_none());
        assert!(parse_env(Some(std::ffi::OsString::from("NO"))).is_none());
    }

    #[test]
    fn env_values_select_stderr_or_file() {
        assert!(matches!(
            parse_env(Some(std::ffi::OsString::from("1"))),
            Some(Sink::Stderr)
        ));
        assert!(matches!(
            parse_env(Some(std::ffi::OsString::from("YES"))),
            Some(Sink::Stderr)
        ));
        assert!(matches!(
            parse_env(Some(std::ffi::OsString::from("true"))),
            Some(Sink::Stderr)
        ));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("perf.log");
        let sink = parse_env(Some(path.as_os_str().to_owned()));
        assert!(matches!(sink, Some(Sink::File(_))));
    }

    #[test]
    fn frame_summary_format_is_stable() {
        let samples = [2.0, 4.0, 6.0, 8.0];
        let line = format_frame_summary(&samples, 1.0);
        assert_eq!(
            line,
            "perf frame_ms avg=5.0 min=2.0 max=8.0 p95=8.0 fps=4.0 n=4"
        );
    }

    #[test]
    fn percentile_picks_near_the_top() {
        let samples = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 100.0];
        assert!((percentile(&samples, 0.95) - 100.0).abs() < 0.01);
        assert!((percentile(&samples, 0.0) - 1.0).abs() < 0.01);
        assert_eq!(percentile(&[], 0.95), 0.0);
    }

    #[test]
    fn forced_monitor_records_frames_and_scopes() {
        let _lock = TEST_LOCK.lock().unwrap();
        force_for_test(true);
        assert!(enabled());
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(5);
        seed_open_frame_for_test(t0, t1);
        {
            let _s = scope("unit_test_section");
        }
        // Next begin commits the seeded multi-pass-capable frame.
        frame_begin();
        abandon_open_frame_for_test();
        let frames = take_frames_for_test();
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert!((frames[0] - 5.0).abs() < 0.5, "{frames:?}");
        assert_eq!(section_n_for_test("unit_test_section"), 1);
        force_for_test(false);
        let _noop = scope("ignored");
        assert_eq!(section_n_for_test("ignored"), 0);
    }

    #[test]
    fn multipass_frame_keeps_one_sample() {
        let _lock = TEST_LOCK.lock().unwrap();
        force_for_test(true);
        let t0 = Instant::now();
        // Pass 0 ended at +4ms; pass 1 ended at +10ms — one visual frame.
        seed_open_frame_for_test(t0, t0 + Duration::from_millis(4));
        let _ = with_monitor(|mon| {
            mon.frame_end_at = Some(t0 + Duration::from_millis(10));
        });
        frame_begin(); // commits one sample spanning both passes
        abandon_open_frame_for_test();
        let frames = take_frames_for_test();
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert!((frames[0] - 10.0).abs() < 0.5, "{frames:?}");
        force_for_test(false);
    }

    #[test]
    fn scope_drop_does_not_need_frame_lock() {
        let _lock = TEST_LOCK.lock().unwrap();
        force_for_test(true);
        frame_begin();
        // Holding STATE while a scope drops would deadlock if Scope locked STATE.
        let guard = STATE.lock().unwrap();
        {
            let _s = scope("nested_safe");
        }
        drop(guard);
        frame_end(true);
        assert_eq!(section_n_for_test("nested_safe"), 1);
        force_for_test(false);
    }

    #[test]
    fn scope_from_another_thread_is_merged() {
        let _lock = TEST_LOCK.lock().unwrap();
        force_for_test(true);
        let handle = std::thread::spawn(|| {
            let _s = scope("worker_section");
        });
        handle.join().unwrap();
        frame_end(true);
        assert_eq!(section_n_for_test("worker_section"), 1);
        force_for_test(false);
    }

    #[test]
    fn defer_flush_keeps_sections_across_multipass() {
        let _lock = TEST_LOCK.lock().unwrap();
        force_for_test(true);
        frame_begin();
        {
            let _s = scope("pass0_section");
        }
        // Age the window so a flush would fire if allowed.
        let _ = with_monitor(|mon| {
            mon.window_start = Instant::now() - Duration::from_secs(2);
        });
        frame_end(false); // pass will be discarded — do not flush
        assert_eq!(section_n_for_test("pass0_section"), 1);
        {
            let _s = scope("pass1_section");
        }
        frame_end(true); // last pass — flush allowed
                         // Both sections were in the same monitor before flush; after flush they clear.
        assert_eq!(section_n_for_test("pass0_section"), 0);
        assert_eq!(section_n_for_test("pass1_section"), 0);
        force_for_test(false);
    }

    #[test]
    fn drain_restores_pending_when_monitor_missing() {
        let _lock = TEST_LOCK.lock().unwrap();
        force_for_test(true);
        {
            let _s = scope("orphan");
        }
        // Simulate monitor torn down while samples are queued.
        ENABLED.store(true, Ordering::Relaxed);
        if let Ok(mut g) = STATE.lock() {
            *g = None;
        }
        drain_pending_sections();
        // Samples were restored to PENDING.
        let pending = take_pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, "orphan");
        force_for_test(false);
    }

    #[test]
    fn flush_on_exit_writes_pending_frame() {
        let _lock = TEST_LOCK.lock().unwrap();
        force_for_test(true);
        let t0 = Instant::now();
        seed_open_frame_for_test(t0, t0 + Duration::from_millis(3));
        flush_on_exit();
        // After exit flush the open frame was committed and cleared with the window.
        let frames = take_frames_for_test();
        assert!(frames.is_empty(), "{frames:?}");
        force_for_test(false);
    }

    #[test]
    fn disabled_scope_is_noop() {
        let _lock = TEST_LOCK.lock().unwrap();
        force_for_test(false);
        assert!(!enabled());
        frame_begin();
        frame_end(true);
        assert!(take_frames_for_test().is_empty());
    }
}
