//! Optional UI performance monitor for analysing frame cost.
//!
//! Off by default. Set `OXIDEMERGE_PERF_LOG` to enable:
//! - `1`, `true`, or `yes` — write summaries to stderr
//! - a file path — append summaries to that file
//!
//! When disabled, [`frame_begin`], [`frame_end`], and [`scope`] are cheap no-ops.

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

#[cfg(test)]
static FORCE: AtomicBool = AtomicBool::new(false);

/// Whether the monitor is active. Cached after the first read of `OXIDEMERGE_PERF_LOG`.
pub fn enabled() -> bool {
    ensure_init();
    ENABLED.load(Ordering::Relaxed)
}

/// Marks the start of a UI frame (call on egui pass 0 only).
pub fn frame_begin() {
    if !enabled() {
        return;
    }
    if let Ok(mut guard) = STATE.lock() {
        if let Some(mon) = guard.as_mut() {
            mon.frame_start = Some(Instant::now());
        }
    }
}

/// Marks the end of a UI frame and may emit a periodic summary.
pub fn frame_end() {
    if !enabled() {
        return;
    }
    if let Ok(mut guard) = STATE.lock() {
        if let Some(mon) = guard.as_mut() {
            if let Some(start) = mon.frame_start.take() {
                let ms = start.elapsed().as_secs_f32() * 1000.0;
                mon.frames.push(ms);
            }
            mon.maybe_flush();
        }
    }
}

/// Times a named section while the returned guard is alive. No-op when disabled.
///
/// Ready for targeted call sites; none are wired yet so the API stays unused on purpose.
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
        if let Ok(mut guard) = STATE.lock() {
            if let Some(mon) = guard.as_mut() {
                let entry = mon.sections.entry(self.name).or_default();
                entry.sum_ms += f64::from(ms);
                entry.max_ms = entry.max_ms.max(ms);
                entry.n = entry.n.saturating_add(1);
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
    frame_start: Option<Instant>,
    window_start: Instant,
    frames: Vec<f32>,
    sections: HashMap<&'static str, SectionStats>,
}

impl Monitor {
    fn maybe_flush(&mut self) {
        if self.window_start.elapsed() < FLUSH_EVERY {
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
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }
}

fn ensure_init() {
    INIT.get_or_init(|| {
        #[cfg(test)]
        if FORCE.load(Ordering::Relaxed) {
            ENABLED.store(true, Ordering::Relaxed);
            if let Ok(mut guard) = STATE.lock() {
                *guard = Some(Monitor {
                    sink: Sink::Stderr,
                    frame_start: None,
                    window_start: Instant::now(),
                    frames: Vec::new(),
                    sections: HashMap::new(),
                });
            }
            return;
        }
        match parse_env(std::env::var_os(ENV)) {
            None => {
                ENABLED.store(false, Ordering::Relaxed);
            }
            Some(sink) => {
                ENABLED.store(true, Ordering::Relaxed);
                if let Ok(mut guard) = STATE.lock() {
                    *guard = Some(Monitor {
                        sink,
                        frame_start: None,
                        window_start: Instant::now(),
                        frames: Vec::new(),
                        sections: HashMap::new(),
                    });
                }
            }
        }
    });
}

fn parse_env(value: Option<std::ffi::OsString>) -> Option<Sink> {
    let value = value.filter(|v| !v.is_empty())?;
    let text = value.to_string_lossy();
    let lower = text.to_ascii_lowercase();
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
    // Allow re-init after toggling in tests that share the process.
    // OnceLock cannot reset; seed state directly when forcing on.
    ENABLED.store(on, Ordering::Relaxed);
    let _ = INIT.get_or_init(|| {});
    if let Ok(mut guard) = STATE.lock() {
        if on {
            *guard = Some(Monitor {
                sink: Sink::Stderr,
                frame_start: None,
                window_start: Instant::now(),
                frames: Vec::new(),
                sections: HashMap::new(),
            });
        } else {
            *guard = None;
        }
    }
}

#[cfg(test)]
fn take_frames_for_test() -> Vec<f32> {
    STATE
        .lock()
        .ok()
        .and_then(|mut g| g.as_mut().map(|m| std::mem::take(&mut m.frames)))
        .unwrap_or_default()
}

#[cfg(test)]
fn section_n_for_test(name: &str) -> u32 {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|m| m.sections.get(name).map(|s| s.n)))
        .unwrap_or(0)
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
        frame_begin();
        std::thread::sleep(Duration::from_millis(2));
        frame_end();
        {
            let _s = scope("unit_test_section");
            std::thread::sleep(Duration::from_millis(1));
        }
        let frames = take_frames_for_test();
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert!(frames[0] >= 1.0, "{frames:?}");
        assert_eq!(section_n_for_test("unit_test_section"), 1);
        force_for_test(false);
        let _noop = scope("ignored");
        assert_eq!(section_n_for_test("ignored"), 0);
    }

    #[test]
    fn disabled_scope_is_noop() {
        let _lock = TEST_LOCK.lock().unwrap();
        force_for_test(false);
        assert!(!enabled());
        frame_begin();
        frame_end();
        assert!(take_frames_for_test().is_empty());
    }
}
