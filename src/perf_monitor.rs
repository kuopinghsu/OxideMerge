//! Optional performance monitor for frame cost and for the steps of a comparison.
//!
//! Off by default. Set `OXIDEMERGE_PERF_LOG` to enable:
//! - `1`, `true`, or `yes` — write summaries to stderr
//! - a file path — append summaries to that file
//! - `0`, `false`, or `no` — stay off
//!
//! When disabled, [`frame_begin`], [`frame_end`], [`scope`], and [`op`] are cheap no-ops.
//! A build leaves this log out unless it was made with `PERF_LOG=1`.
//!
//! Call [`frame_begin`] on egui pass 0 and [`frame_end`] on **every** pass. Multi-pass
//! frames keep the same start time and finalize when the next frame begins (or on
//! [`flush_on_exit`]), so pass 1+ work is included.
//!
//! [`scope`] and [`op`] may be used from any thread. Samples are merged on the next
//! [`frame_end`] / [`flush_on_exit`] on the UI thread. About once a second the log writes
//! the frame summary and a `section` line per name (average, max, count, and bytes).
//! An operation that takes at least 20 ms, or one marked [`Op::always`], is also
//! written on its own `op` line when it finishes, with the fields set on it. A line
//! marked `total=1` is a whole step. The section summary and the other lines are the
//! parts of those steps. A local compare and merge, and a merge of a remote file,
//! each name the step that took the time.

#[cfg(any(oxidemerge_perf_log, test))]
include!("perf_monitor_impl.rs");

// The program omits the log unless it was built with `PERF_LOG=1`. Tests still build it.
#[cfg(not(any(oxidemerge_perf_log, test)))]
include!("perf_monitor_stub.rs");
