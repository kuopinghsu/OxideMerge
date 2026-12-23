//! Binary (hex) compare view.

mod outline;

use crate::config::{Config, TextLayout};
use crate::core::binary;
use crate::i18n::{tr, trf};
use crate::ui::commands::Cmd;
use crate::ui::theme::{self, Colors};
use crate::ui::widgets::{self, Icon, Mark, Outcome};
use egui::text::LayoutJob;
use egui::{
    pos2, vec2, Color32, FontId, Key, Modifiers, Rect, Sense, Stroke, StrokeKind, TextFormat, Ui,
};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

/// One undo or redo step: the bytes it puts back in place of the `len` bytes at `at` of side
/// `side`, and the contents that leaves, to tell them from those saved.
struct Step {
    side: usize,
    at: usize,
    len: usize,
    bytes: Vec<u8>,
    state: u64,
}

/// Display positions `at..at + len` of the aligned layout, where each side shows `count` of its
/// bytes from offset `start`, then blank cells.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Run {
    at: usize,
    len: usize,
    sides: [(usize, usize); 3],
}

/// The middle side, which the aligned layout lines each other side up with.
const HUB: usize = 1;

/// The moved blocks between side `other` and the middle side that keep their order on both,
/// longest in total, as ranges of `other` and of the middle side: those that can stand side
/// by side.
fn aligned_chain(moved: &[binary::MovedBlock], other: usize) -> Vec<(Range<usize>, Range<usize>)> {
    let mut blocks: Vec<_> = moved
        .iter()
        .filter_map(|m| {
            if (m.from, m.to) == (other, HUB) {
                Some((m.source.clone(), m.target.clone()))
            } else if (m.from, m.to) == (HUB, other) {
                Some((m.target.clone(), m.source.clone()))
            } else {
                None
            }
        })
        .collect();
    blocks.sort_unstable_by_key(|(s, t)| (s.start, t.start));
    let mut best: Vec<(usize, Option<usize>)> = Vec::with_capacity(blocks.len());
    for (i, (s, t)) in blocks.iter().enumerate() {
        let before = (0..i)
            .filter(|&j| blocks[j].0.end <= s.start && blocks[j].1.end <= t.start)
            .max_by_key(|&j| best[j].0);
        best.push((before.map_or(0, |j| best[j].0) + s.len(), before));
    }
    let mut at = (0..blocks.len()).max_by_key(|&i| best[i].0);
    let mut chain = Vec::new();
    while let Some(i) = at {
        chain.push(blocks[i].clone());
        at = best[i].1;
    }
    chain.reverse();
    chain
}

/// `hub` bytes of the middle side beside `other` bytes of another side, the same bytes when
/// `matched`.
#[derive(Clone, Copy)]
struct Stretch {
    hub: usize,
    other: usize,
    matched: bool,
}

/// Another side of lengths `lens` (its own, then the middle side's) beside the middle side, from
/// start to end: its anchors that still fit, and the bytes between them.
fn stretches(
    anchors: &[(Range<usize>, Range<usize>)],
    lens: (usize, usize),
) -> std::collections::VecDeque<Stretch> {
    let (mut out, mut next) = (std::collections::VecDeque::new(), (0, 0));
    let gap = |out: &mut std::collections::VecDeque<Stretch>,
               to: (usize, usize),
               next: (usize, usize)| {
        let (other, hub) = (to.0 - next.0, to.1 - next.1);
        if other + hub > 0 {
            out.push_back(Stretch {
                hub,
                other,
                matched: false,
            });
        }
    };
    for (o, h) in anchors {
        if o.start < next.0 || h.start < next.1 || o.end > lens.0 || h.end > lens.1 {
            continue;
        }
        gap(&mut out, (o.start, h.start), next);
        out.push_back(Stretch {
            hub: h.len(),
            other: o.len(),
            matched: true,
        });
        next = (o.end, h.end);
    }
    gap(&mut out, lens, next);
    out
}

/// The moved blocks being found on another thread, from buffers it shares with the view.
struct MovedScan {
    rx: std::sync::mpsc::Receiver<Option<Vec<binary::MovedBlock>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

impl MovedScan {
    /// Stops the scan and waits the moment it takes, so the buffers are the view's alone again.
    fn finish(self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = self.thread.join();
    }
}

impl Drop for BinaryView {
    /// A closed view stops its scan, which lets go of the buffers it shares soon after.
    fn drop(&mut self) {
        if let Some(job) = &self.moved_job {
            job.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

pub struct BinaryView {
    pub paths: Vec<PathBuf>,
    pub data: Vec<Arc<Vec<u8>>>,
    pub modified: Vec<bool>,
    pub read_only: Vec<bool>,
    /// A merge whose result path is an output file (`git mergetool`): saving it may finalize.
    pub merge_output: bool,
    /// Inputs of that merge, so a save is not finalized after they change.
    pub merge_sources: Option<crate::core::merge_session::Sources>,
    /// The result of a 3-way merge goes to a file of its own, which the first save asks for.
    pub ask_result: bool,
    /// The mergetool output path is not the file the result was opened from, and has not
    /// been written yet. Undo back to the opened bytes must not clear that.
    pub output_pending: bool,
    /// The mergetool result has been written at least once in this view, so a later save
    /// that only finishes a remaining input can still finalize.
    result_written: bool,
    /// Digest of the result bytes this view last wrote, so a later save does not finalize
    /// a file that was replaced on disk.
    result_digest: Option<[u8; 32]>,
    /// The result pane as it was opened, so saving the base bytes again is a draft.
    pub opened_result: Option<Vec<u8>>,
    /// A folder docked preview: locked for the whole view, with no unlock control.
    pub preview: bool,
    pub diffs: Vec<Range<usize>>,
    pub moved: Vec<binary::MovedBlock>,
    detect_moved: bool,
    /// The moved-block setting last read from the settings.
    moved_setting: Option<bool>,
    /// Set when the moved-block checkbox was turned on or off, for the settings.
    pub moved_choice: Option<bool>,
    moved_dirty: bool,
    moved_due: Option<f64>,
    moved_job: Option<MovedScan>,
    moved_ranges: Vec<Vec<Range<usize>>>,
    /// The text layout last read from the settings.
    layout: TextLayout,
    /// Set when a layout was chosen on the toolbar, for the settings.
    pub layout_choice: Option<TextLayout>,
    /// For each side but the middle one, the moved blocks it shares with the middle side that the
    /// aligned layout puts side by side (see `aligned_chain`), kept while an edit waits for the
    /// next scan so the rows do not jump at every keystroke.
    anchors: Vec<Vec<(Range<usize>, Range<usize>)>>,
    /// The aligned layout; empty when each side shows its bytes at their own offsets.
    runs: Vec<Run>,
    pub cur: Option<usize>,
    pub cursor: Option<usize>,
    /// What was chosen in the Outline, with the cursor it left.
    chosen: Option<(crate::core::outline::Place, usize)>,
    /// The sections and symbols of the files, for the Outline.
    programs: outline::Programs,
    scroll: f32,
    /// Shared horizontal offset keeps corresponding byte columns aligned.
    hscroll: f32,
    /// An offset of the side with the cursor to bring into view.
    scroll_to: Option<usize>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// A number for the contents of each side, new for each change, and the one saved.
    state: Vec<u64>,
    saved: Vec<u64>,
    last_state: u64,
    pub status: String,
    /// Message about an edit that changed many differences at once, for an undo toast.
    pub bulk_edit: Option<String>,
    /// Set when difference navigation ran past the last (true) or first (false) difference,
    /// so the app can move on to the next or previous file of the folder compare.
    pub step_file: Option<bool>,
    pub find: crate::ui::text_view::FindState,
    /// The side and bytes found last, highlighted.
    hit: Option<(usize, Range<usize>)>,
    /// Text of the open "Go to offset" dialog.
    pub goto: Option<String>,
    /// The side that typing edits, chosen by clicking one of its bytes.
    pub pane: Option<usize>,
    /// The cursor is in the text column rather than the hexadecimal one.
    pub ascii: bool,
    /// Typing inserts bytes instead of replacing the bytes at the cursor.
    pub insert: bool,
    /// Side and offset of a byte whose first hexadecimal digit was typed.
    nibble: Option<(usize, usize)>,
    /// Side and cursor offset where an edit continues the undo step of the previous one.
    run: Option<(usize, usize)>,
    page_rows: usize,
    id: egui::Id,
    bpl: usize,
    /// A number new for each change of the differences, the moved blocks or the layout.
    generation: u64,
    /// The marks of the location pane, built again only when what they show changes: those of
    /// every difference and moved block, then `marks_base..` those of the current difference.
    marks: Vec<Mark>,
    marks_base: usize,
    marks_key: Option<MarksKey>,
    marks_cur: Option<usize>,
    /// The side the last find hit is on, to bring into view rather than the side being edited.
    pub scroll_side: Option<usize>,
    /// Of this view alone.
    serial: u64,
    /// Side and contents state left by "Copy all", which its undo toast may undo.
    bulk_step: Option<(usize, u64)>,
}

/// What the cached location-pane marks were built for: the generation, bytes per line, how
/// many rows apart marks are merged, and the colors of moved blocks, changes and the current
/// difference.
type MarksKey = (u64, usize, usize, Color32, Color32, Color32);

/// Adds a mark of rows `start..=end` in column `p`, merged into the last mark when that has the
/// same column and color and ends at most `merge` rows before it.
fn push_mark(
    marks: &mut Vec<Mark>,
    p: usize,
    (start, end): (usize, usize),
    color: Color32,
    merge: usize,
) {
    if let Some(last) = marks.last_mut() {
        let mut columns = [None; 3];
        columns[p] = Some(color);
        if last.columns == columns && start <= last.start + last.len + merge {
            last.len = last.len.max(end + 1 - last.start);
            return;
        }
    }
    let mut columns = [None; 3];
    columns[p] = Some(color);
    marks.push(Mark {
        start,
        len: end + 1 - start,
        columns,
    });
}

impl BinaryView {
    pub fn load(paths: Vec<PathBuf>) -> anyhow::Result<Self> {
        let mut data = Vec::new();
        for p in &paths {
            if p.exists() {
                data.push(std::fs::read(p).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?);
            } else {
                data.push(Vec::new());
            }
        }
        let n = paths.len();
        let mut v = BinaryView {
            paths,
            data: data.into_iter().map(Arc::new).collect(),
            modified: vec![false; n],
            read_only: vec![false; n],
            merge_output: false,
            merge_sources: None,
            ask_result: false,
            output_pending: false,
            result_written: false,
            result_digest: None,
            opened_result: None,
            preview: false,
            diffs: Vec::new(),
            moved: Vec::new(),
            detect_moved: true,
            moved_setting: None,
            moved_choice: None,
            moved_dirty: true,
            moved_due: None,
            moved_job: None,
            moved_ranges: vec![Vec::new(); n],
            layout: TextLayout::Compact,
            layout_choice: None,
            anchors: vec![Vec::new(); n],
            runs: Vec::new(),
            cur: None,
            cursor: None,
            chosen: None,
            programs: Default::default(),
            scroll: 0.0,
            hscroll: 0.0,
            scroll_to: None,
            undo: Vec::new(),
            redo: Vec::new(),
            state: vec![0; n],
            saved: vec![0; n],
            last_state: 0,
            status: String::new(),
            bulk_edit: None,
            id: egui::Id::unique(("binview", std::time::Instant::now())),
            step_file: None,
            find: Default::default(),
            hit: None,
            goto: None,
            pane: None,
            ascii: false,
            insert: false,
            nibble: None,
            run: None,
            page_rows: 1,
            bpl: 16,
            generation: 0,
            marks: Vec::new(),
            marks_base: 0,
            marks_key: None,
            marks_cur: None,
            scroll_side: None,
            serial: super::outline_panel::next_serial(),
            bulk_step: None,
        };
        v.recompute();
        v.moved_due = Some(0.0);
        if !v.diffs.is_empty() {
            v.select(0);
        }
        Ok(v)
    }

    pub fn n(&self) -> usize {
        self.data.len()
    }

    pub fn title(&self) -> String {
        self.paths
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let name = p
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if self.modified[i] {
                    format!("{name}*")
                } else {
                    name
                }
            })
            .collect::<Vec<_>>()
            .join(" ↔ ")
    }

    pub fn is_modified(&self) -> bool {
        self.output_pending || self.modified.iter().any(|&m| m)
    }

    fn result_pane(&self) -> usize {
        if self.n() == 3 {
            1
        } else {
            self.n().saturating_sub(1)
        }
    }

    fn refresh_modified(&mut self, p: usize) {
        self.modified[p] =
            self.state[p] != self.saved[p] || (self.output_pending && p == self.result_pane());
    }

    fn recompute(&mut self) {
        self.invalidate_moved();
        let refs: Vec<&[u8]> = self.data.iter().map(|d| d.as_slice()).collect();
        self.diffs = binary::diff_ranges(&refs);
        if let Some(c) = self.cur {
            if c >= self.diffs.len() {
                self.cur = None;
            }
        }
    }

    /// The differences again after bytes `lo..hi` of a side changed: only there and in the
    /// differences touching them. After a change of length, `hi` is `usize::MAX`, as every
    /// byte after the change moved.
    fn recompute_bytes(&mut self, lo: usize, hi: usize) {
        self.invalidate_moved();
        let first = self.diffs.partition_point(|r| r.end < lo);
        let last = self.diffs.partition_point(|r| r.start <= hi);
        let touching = &self.diffs[first..last];
        let (lo, hi) = match (touching.first(), touching.last()) {
            (Some(a), Some(b)) => (a.start.min(lo), b.end.max(hi)),
            _ => (lo, hi),
        };
        let refs: Vec<&[u8]> = self
            .data
            .iter()
            .map(|d| &d[lo.min(d.len())..hi.min(d.len())])
            .collect();
        let fresh = binary::diff_ranges(&refs)
            .into_iter()
            .map(|r| r.start + lo..r.end + lo);
        self.diffs.splice(first..last, fresh);
        if let Some(c) = self.cur {
            if c >= self.diffs.len() {
                self.cur = None;
            }
        }
    }

    fn invalidate_moved(&mut self) {
        self.generation += 1;
        self.stop_moved_scan();
        self.moved.clear();
        for ranges in &mut self.moved_ranges {
            ranges.clear();
        }
        self.moved_dirty = true;
        self.moved_due = None;
    }

    fn start_moved_scan(&mut self, ctx: &egui::Context) {
        self.moved_dirty = false;
        self.moved_due = None;
        if !self.detect_moved || self.diffs.is_empty() {
            for anchors in &mut self.anchors {
                anchors.clear();
            }
            return;
        }
        // The worker shares the buffers; an edit stops it first (see `stop_moved_scan`), so no
        // buffer is ever copied for it.
        let data = self.data.clone();
        let ctx = ctx.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let refs: Vec<_> = data.iter().map(|d| d.as_slice()).collect();
            let found = binary::moved_blocks_until(&refs, &flag);
            drop(refs);
            drop(data);
            if tx.send(found).is_ok() {
                ctx.request_repaint();
            }
        });
        self.moved_job = Some(MovedScan { rx, stop, thread });
    }

    /// Stops a scan sharing the buffers, before they change.
    fn stop_moved_scan(&mut self) {
        if let Some(job) = self.moved_job.take() {
            job.finish();
        }
    }

    fn poll_moved_scan(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(job) = &self.moved_job else { return };
        let result = job.rx.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            return;
        }
        self.moved_job = None;
        // Any edit or toggle since launch invalidates the snapshot.
        if self.moved_dirty {
            return;
        }
        if let Ok(Some(moved)) = result {
            self.apply_moved(moved);
        }
    }

    #[cfg(test)]
    pub(super) fn wait_for_moved_scan(&mut self) {
        if let Some(job) = self.moved_job.take() {
            let moved = job
                .rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            if let (false, Some(moved)) = (self.moved_dirty, moved) {
                self.apply_moved(moved);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn row_of(&self, p: usize, off: usize) -> usize {
        self.position_of(p, off) / self.bpl
    }

    #[cfg(test)]
    fn refresh_moved(&mut self) {
        self.moved_dirty = false;
        self.moved_due = None;
        let refs: Vec<_> = self.data.iter().map(|d| d.as_slice()).collect();
        let moved = if self.detect_moved {
            binary::moved_blocks(&refs)
        } else {
            Vec::new()
        };
        self.apply_moved(moved);
    }

    fn apply_moved(&mut self, moved: Vec<binary::MovedBlock>) {
        self.generation += 1;
        self.anchors = (0..self.n())
            .map(|p| {
                if p == HUB {
                    Vec::new()
                } else {
                    aligned_chain(&moved, p)
                }
            })
            .collect();
        self.moved = moved;
        for ranges in &mut self.moved_ranges {
            ranges.clear();
        }
        for m in &self.moved {
            self.moved_ranges[m.from].push(m.source.clone());
            self.moved_ranges[m.to].push(m.target.clone());
        }
        for ranges in &mut self.moved_ranges {
            ranges.sort_unstable_by_key(|r| (r.start, r.end));
            let mut merged: Vec<Range<usize>> = Vec::new();
            for r in ranges.drain(..) {
                match merged.last_mut() {
                    Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                    _ => merged.push(r),
                }
            }
            *ranges = merged;
        }
    }

    /// Lays out the rows again for the layout, the anchors and the lengths of the sides, keeping
    /// the bytes at the top of the view there.
    fn align(&mut self) {
        let mut runs = Vec::new();
        let hub_len = self.data[HUB].len();
        let mut sides: Vec<_> =
            if self.layout == TextLayout::Aligned && self.detect_moved && !self.diffs.is_empty() {
                (0..self.n())
                    .filter(|&p| p != HUB)
                    .map(|p| {
                        (
                            p,
                            stretches(&self.anchors[p], (self.data[p].len(), hub_len)),
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };
        if sides.iter().any(|(_, s)| s.iter().any(|s| s.matched)) {
            // Along the middle side, a stretch of another side is cut where one of the others
            // starts or ends, its bytes beside those of the middle side.
            let (mut next, mut at) = ([0; 3], 0);
            while sides.iter().any(|(_, s)| !s.is_empty()) {
                let mut counts = [0; 3];
                if sides
                    .iter()
                    .any(|(_, s)| s.front().is_some_and(|s| s.hub == 0))
                {
                    for (p, s) in &mut sides {
                        if let Some(only) = s.front().filter(|s| s.hub == 0) {
                            counts[*p] = only.other;
                            s.pop_front();
                        }
                    }
                } else {
                    let k = sides
                        .iter()
                        .filter_map(|(_, s)| s.front().map(|s| s.hub))
                        .min()
                        .unwrap_or(0);
                    counts[HUB] = k;
                    for (p, s) in &mut sides {
                        let Some(first) = s.front_mut() else { continue };
                        let take = if k == first.hub {
                            first.other
                        } else if first.matched {
                            k
                        } else {
                            first.other.min(k)
                        };
                        counts[*p] = take;
                        first.hub -= k;
                        first.other -= take;
                        if first.hub == 0 {
                            s.pop_front();
                        }
                    }
                }
                let len = counts.into_iter().max().unwrap_or(0);
                if len > 0 {
                    runs.push(Run {
                        at,
                        len,
                        sides: std::array::from_fn(|p| (next[p], counts[p])),
                    });
                    at += len;
                    for (next, count) in next.iter_mut().zip(counts) {
                        *next += count;
                    }
                }
            }
        }
        if runs != self.runs {
            let top = self.offset_at(0, self.scroll as usize * self.bpl);
            let within = self.scroll.fract();
            self.runs = runs;
            self.generation += 1;
            self.scroll = (self.position_of(0, top) / self.bpl) as f32 + within;
        }
    }

    /// The run of the aligned layout at display position `d`.
    fn run_at(&self, d: usize) -> Option<&Run> {
        self.runs
            .get(self.runs.partition_point(|r| r.at + r.len <= d))
    }

    /// The offset of the byte of side `p` at display position `d`, if it shows one.
    fn byte_at(&self, p: usize, d: usize) -> Option<usize> {
        if self.runs.is_empty() {
            return (d < self.data[p].len()).then_some(d);
        }
        let r = self.run_at(d)?;
        let (start, count) = r.sides[p];
        (d - r.at < count).then(|| start + d - r.at)
    }

    /// The offset of side `p` at display position `d`: of its byte there, or of the next one
    /// after a blank cell.
    fn offset_at(&self, p: usize, d: usize) -> usize {
        if self.runs.is_empty() {
            return d;
        }
        match self.run_at(d) {
            Some(r) => r.sides[p].0 + (d - r.at).min(r.sides[p].1),
            None => self.data[p].len(),
        }
    }

    /// The display position of offset `off` of side `p`, counting on after its last byte.
    fn position_of(&self, p: usize, off: usize) -> usize {
        if self.runs.is_empty() {
            return off;
        }
        let len = self.data[p].len();
        if off >= len {
            let after = len
                .checked_sub(1)
                .map_or(0, |last| self.position_of(p, last) + 1);
            return after + off - len;
        }
        let i = self
            .runs
            .partition_point(|r| r.sides[p].0 + r.sides[p].1 <= off);
        self.runs.get(i).map_or(off, |r| r.at + off - r.sides[p].0)
    }

    /// The side whose rows show offset `off`: the side being edited, else the first that has it.
    fn side_of(&self, off: usize) -> usize {
        self.pane.unwrap_or_else(|| {
            (0..self.n())
                .find(|&p| off < self.data[p].len())
                .unwrap_or(0)
        })
    }

    /// Display positions in all.
    fn shown_len(&self) -> usize {
        match self.runs.last() {
            Some(r) => r.at + r.len,
            None => self.data.iter().map(|d| d.len()).max().unwrap_or(0),
        }
    }

    /// Whether the cells at display position `d` differ, a blank cell from any byte.
    fn differs_at(&self, refs: &[&[u8]], d: usize) -> bool {
        if self.runs.is_empty() {
            return d < self.shown_len() && binary::byte_differs(refs, d);
        }
        let cell = |p: usize| self.byte_at(p, d).map(|o| refs[p][o]);
        (1..refs.len()).any(|p| cell(p) != cell(0))
    }

    /// The bytes of side `p` in difference `r` that no moved block accounts for.
    fn changed_parts(&self, p: usize, r: &Range<usize>, mut out: impl FnMut(Range<usize>)) {
        let moved = &self.moved_ranges[p];
        let (mut start, end) = (r.start, r.end.min(self.data[p].len()));
        let mut j = moved.partition_point(|m| m.end <= start);
        while start < end {
            match moved.get(j) {
                Some(m) if m.start <= start => {
                    start = m.end;
                    j += 1;
                }
                Some(m) if m.start < end => {
                    out(start..m.start);
                    start = m.end;
                    j += 1;
                }
                _ => {
                    out(start..end);
                    start = end;
                }
            }
        }
    }

    /// The bytes of side `p` in each difference that no moved block accounts for, with the
    /// index of the difference.
    #[cfg(test)]
    fn changed_bytes(&self, p: usize) -> Vec<(usize, Range<usize>)> {
        let mut out = Vec::new();
        for (i, r) in self.diffs.iter().enumerate() {
            self.changed_parts(p, r, |part| out.push((i, part)));
        }
        out
    }

    /// The difference at offset `off`, if any.
    fn diff_at(&self, off: usize) -> Option<usize> {
        let i = self.diffs.partition_point(|r| r.end <= off);
        self.diffs.get(i).filter(|r| r.contains(&off)).map(|_| i)
    }

    /// The rows of the location pane that bytes `r` of side `p` are on, first and last.
    fn mark_rows(&self, p: usize, r: &Range<usize>, bpl: usize) -> (usize, usize) {
        (
            self.position_of(p, r.start) / bpl,
            self.position_of(p, r.end - 1) / bpl,
        )
    }

    /// Drops location-pane marks rebuilt when the tab is drawn again. Keeps bytes, diffs,
    /// undo, scroll and cursor.
    pub(crate) fn release_recomputable_caches(&mut self) {
        self.marks.clear();
        self.marks_base = 0;
        self.marks_key = None;
        self.marks_cur = None;
    }

    /// Brings the cached location-pane marks up to date: moved blocks shaded, then the changed
    /// bytes, then those of the current difference in the accent color, painted last. Only
    /// the last part is rebuilt when just the current difference changes, so moving between
    /// differences of a file that differs in millions of places stays quick.
    fn update_marks(&mut self, key: MarksKey) {
        let (_, bpl, merge, moved_color, change, accent) = key;
        if self.marks_key != Some(key) {
            let mut marks = Vec::new();
            for p in 0..self.n() {
                for r in &self.moved_ranges[p] {
                    push_mark(&mut marks, p, self.mark_rows(p, r, bpl), moved_color, merge);
                }
            }
            for p in 0..self.n() {
                for r in &self.diffs {
                    self.changed_parts(p, r, |part| {
                        push_mark(&mut marks, p, self.mark_rows(p, &part, bpl), change, merge);
                    });
                }
            }
            self.marks_base = marks.len();
            self.marks = marks;
            self.marks_key = Some(key);
            self.marks_cur = None;
        }
        if self.marks_cur != self.cur {
            let mut marks = std::mem::take(&mut self.marks);
            marks.truncate(self.marks_base);
            if let Some(r) = self.cur.and_then(|i| self.diffs.get(i)) {
                for p in 0..self.n() {
                    let mut parts = Vec::new();
                    self.changed_parts(p, r, |part| parts.push(part));
                    for part in parts {
                        let rows = self.mark_rows(p, &part, bpl);
                        // Never merged into a mark of the base.
                        let mut columns = [None; 3];
                        columns[p] = Some(accent);
                        marks.push(Mark {
                            start: rows.0,
                            len: rows.1 + 1 - rows.0,
                            columns,
                        });
                    }
                }
            }
            self.marks = marks;
            self.marks_cur = self.cur;
        }
    }

    fn is_moved(&self, pane: usize, offset: usize) -> bool {
        let ranges = &self.moved_ranges[pane];
        let i = ranges.partition_point(|r| r.end <= offset);
        ranges.get(i).is_some_and(|r| r.contains(&offset))
    }

    /// The corresponding byte in another pane, preserving the offset within the block.
    pub fn moved_partner(&self) -> Option<(usize, usize)> {
        let (pane, offset) = (self.pane?, self.cursor?);
        self.moved.iter().find_map(|m| {
            if pane == m.from && m.source.contains(&offset) {
                Some((m.to, m.target.start + offset - m.source.start))
            } else if pane == m.to && m.target.contains(&offset) {
                Some((m.from, m.source.start + offset - m.target.start))
            } else {
                None
            }
        })
    }

    pub fn go_to_moved_partner(&mut self) {
        if let Some((pane, offset)) = self.moved_partner() {
            self.pane = Some(pane);
            self.move_cursor(offset);
        }
    }

    /// Replaces bytes `range` of side `p` with `bytes`, as part of the last undo step.
    fn splice(&mut self, p: usize, range: Range<usize>, bytes: &[u8]) {
        self.stop_moved_scan();
        let data = Arc::make_mut(&mut self.data[p]);
        if let Some(step) = self.undo.last_mut().filter(|s| s.side == p) {
            if step.len == 0 && step.bytes.is_empty() {
                step.at = range.start;
            }
            // what the step covers grows to cover the range too
            let lo = step.at.min(range.start);
            let hi = (step.at + step.len).max(range.end);
            let mut old = Vec::with_capacity(hi - lo - step.len + step.bytes.len());
            old.extend_from_slice(&data[lo..step.at]);
            old.extend_from_slice(&step.bytes);
            old.extend_from_slice(&data[step.at + step.len..hi]);
            (step.at, step.len, step.bytes) = (lo, hi - lo - range.len() + bytes.len(), old);
        }
        let same = range.len() == bytes.len();
        data.splice(range.clone(), bytes.iter().copied());
        self.refresh_modified(p);
        // After a change of length, every byte after it moved; those before it did not.
        self.recompute_bytes(range.start, if same { range.end } else { usize::MAX });
    }

    fn select(&mut self, i: usize) {
        self.cur = Some(i);
        self.cursor = Some(self.diffs[i].start);
        self.scroll_to = Some(self.diffs[i].start);
        self.scroll_side = None;
        self.nibble = None;
        self.run = None;
    }

    /// Selects difference `n`, when it exists.
    pub fn go_to_diff(&mut self, n: usize) {
        if n < self.diffs.len() {
            self.select(n);
        }
    }

    /// The current difference and how many there are, for the status bar.
    pub fn diff_position(&self) -> (Option<usize>, usize) {
        (self.cur, self.diffs.len())
    }

    /// Selects the next difference; false when there is none after the cursor.
    pub fn next_diff(&mut self) -> bool {
        let off = self.cursor.map(|c| c as i64).unwrap_or(-1);
        let found = self.diffs.iter().position(|r| r.start as i64 > off);
        if let Some(i) = found {
            self.select(i);
        }
        found.is_some()
    }

    /// Selects the previous difference; false when there is none before the cursor.
    pub fn prev_diff(&mut self) -> bool {
        let off = self.cursor.unwrap_or(usize::MAX);
        let found = self.diffs.iter().rposition(|r| r.end <= off);
        if let Some(i) = found {
            self.select(i);
        }
        found.is_some()
    }

    pub fn first_diff(&mut self) {
        if !self.diffs.is_empty() {
            self.select(0);
        }
    }

    pub fn last_diff(&mut self) {
        if !self.diffs.is_empty() {
            self.select(self.diffs.len() - 1);
        }
    }

    pub fn open_find(&mut self) {
        self.find.open = true;
        self.find.focus = true;
    }

    /// Finds the hex bytes or text of the find bar in any pane, after or before the cursor,
    /// wrapping around at the end. The side being edited wins a tie; when one is chosen,
    /// editing moves to the side of the hit, which is brought into view.
    pub fn find_next(&mut self, forward: bool) {
        let Some(needle) = binary::parse_pattern(&self.find.query) else {
            return;
        };
        let search = |from: Option<usize>| {
            (0..self.n())
                .filter_map(|p| binary::find(&self.data[p], &needle, from, forward).map(|o| (o, p)))
                .min_by_key(|&(o, p)| {
                    let order = if forward { o } else { usize::MAX - o };
                    (order, self.pane != Some(p), p)
                })
        };
        match search(self.cursor).or_else(|| search(None)) {
            Some((off, p)) => {
                if self.pane.is_some() {
                    self.pane = Some(p);
                }
                self.go_to(off);
                self.hit = Some((p, off..off + needle.len()));
                self.scroll_side = Some(p);
                self.status.clear();
            }
            None => self.status = trf("msg.not_found", &[("text", self.find.query.clone())]),
        }
    }

    pub fn go_to(&mut self, off: usize) {
        let max = self.data.iter().map(|d| d.len()).max().unwrap_or(0);
        let off = off.min(max.saturating_sub(1));
        self.cursor = Some(off);
        self.cur = self.diff_at(off);
        self.scroll_to = Some(off);
        self.scroll_side = None;
        self.hit = None;
        self.nibble = None;
        self.run = None;
    }

    /// Applies a shareable binary range location (scrolls to `start`).
    pub fn apply_change_location(
        &mut self,
        loc: &crate::core::change_explorer::ChangeLocation,
    ) -> Result<(), &'static str> {
        use crate::core::change_explorer::ChangeLocation;
        match loc {
            ChangeLocation::BinaryRange { start, end, .. } => {
                if *end < *start {
                    return Err("msg.change_location_not_found");
                }
                let max = self.data.iter().map(|d| d.len()).max().unwrap_or(0) as u64;
                if *start > max {
                    return Err("msg.change_location_stale");
                }
                self.go_to(*start as usize);
                if *end > *start {
                    let end = (*end as usize).min(max as usize);
                    self.hit = Some((self.pane.unwrap_or(0), *start as usize..end));
                }
                Ok(())
            }
            _ => Err("msg.change_location_wrong_file"),
        }
    }

    /// Cursor (or current difference) as a shareable binary range, when a relative file name is known.
    pub fn change_location(
        &self,
        file: String,
    ) -> Option<crate::core::change_explorer::ChangeLocation> {
        let start = self
            .cursor
            .or_else(|| self.cur.and_then(|i| self.diffs.get(i)).map(|r| r.start))?
            as u64;
        let end = self
            .hit
            .as_ref()
            .map(|(_, r)| r.end as u64)
            .or_else(|| {
                self.cur
                    .and_then(|i| self.diffs.get(i))
                    .map(|r| r.end as u64)
            })
            .unwrap_or(start.saturating_add(1));
        Some(crate::core::change_explorer::ChangeLocation::BinaryRange {
            file,
            start,
            end: end.max(start),
        })
    }

    /// Moves the cursor to `off`, at most just past the last byte of the side being edited (or
    /// of the longest side), where typing adds bytes.
    pub fn move_cursor(&mut self, off: usize) {
        let end = match self.pane {
            Some(p) => self.data[p].len(),
            None => self.data.iter().map(|d| d.len()).max().unwrap_or(0),
        };
        let off = off.min(end);
        self.cursor = Some(off);
        self.cur = self.diff_at(off);
        self.scroll_to = Some(off);
        self.scroll_side = None;
        self.hit = None;
        self.nibble = None;
        self.run = None;
    }

    /// Typing in the text column, where keys such as "?" are characters rather than commands.
    pub fn takes_text(&self) -> bool {
        self.ascii && self.pane.is_some()
    }

    /// The side and offset an edit changes, after starting a new undo step unless the edit
    /// continues the previous one; `None` when no side is chosen or it is read-only.
    fn edit_at(&mut self) -> Option<(usize, usize)> {
        let p = self.pane?;
        if self.read_only[p] {
            self.status = if self.preview {
                tr("msg.preview_read_only").into()
            } else {
                tr("msg.readonly").into()
            };
            return None;
        }
        let off = self.cursor.unwrap_or(0).min(self.data[p].len());
        if self.run != Some((p, off)) {
            self.push_undo(p);
        }
        Some((p, off))
    }

    /// After an edit of side `p` that leaves the cursor at `off`.
    fn edited(&mut self, p: usize, off: usize) {
        self.cursor = Some(off);
        self.cur = self.diff_at(off);
        self.scroll_to = Some(off);
        self.scroll_side = None;
        self.hit = None;
        self.run = Some((p, off));
    }

    /// Types `ch` at the cursor: in the hexadecimal column a digit, which sets the first and
    /// then the second half of a byte; in the text column a printable ASCII character.
    pub fn type_char(&mut self, ch: char) {
        if self.ascii {
            if ch.is_ascii_graphic() || ch == ' ' {
                self.write_bytes(&[ch as u8]);
            }
            return;
        }
        let Some(digit) = ch.to_digit(16).map(|d| d as u8) else {
            return;
        };
        // A new undo step forgets the half-typed byte; one begun before saving still gets its
        // second digit.
        let nibble = self.nibble;
        let Some((p, off)) = self.edit_at() else {
            return;
        };
        let data = &self.data[p];
        if nibble == Some((p, off)) && off < data.len() {
            let byte = data[off] & 0xF0 | digit;
            self.splice(p, off..off + 1, &[byte]);
            self.nibble = None;
            self.edited(p, off + 1);
        } else {
            if self.insert || off == data.len() {
                self.splice(p, off..off, &[digit << 4]);
            } else {
                let byte = data[off] & 0x0F | digit << 4;
                self.splice(p, off..off + 1, &[byte]);
            }
            self.edited(p, off);
            self.nibble = Some((p, off));
        }
    }

    /// Writes `bytes` at the cursor, over the bytes there or, in insert mode, before them, and
    /// moves the cursor past them.
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let Some((p, off)) = self.edit_at() else {
            return;
        };
        let end = if self.insert {
            off
        } else {
            (off + bytes.len()).min(self.data[p].len())
        };
        self.splice(p, off..end, bytes);
        self.nibble = None;
        self.edited(p, off + bytes.len());
    }

    /// Pastes text as its bytes in the text column, or in the hexadecimal column the bytes it
    /// writes in hexadecimal (`DE AD BE EF`). A paste is one undo step.
    pub fn paste(&mut self, text: &str) {
        let bytes = if self.ascii {
            Some(text.as_bytes().to_vec())
        } else {
            binary::parse_hex(text)
        };
        match bytes {
            Some(bytes) => {
                self.run = None;
                self.write_bytes(&bytes);
                self.run = None;
            }
            None if !text.trim().is_empty() => self.status = tr("msg.paste_not_hex").into(),
            None => {}
        }
    }

    /// Deletes the byte at the cursor or, with `back`, the one before it.
    pub fn delete(&mut self, back: bool) {
        let Some(p) = self.pane else { return };
        let at = self.cursor.unwrap_or(0).min(self.data[p].len());
        let off = if back {
            match at.checked_sub(1) {
                Some(o) => o,
                None => return,
            }
        } else {
            at
        };
        if off >= self.data[p].len() || self.edit_at().is_none() {
            return;
        }
        self.splice(p, off..off + 1, &[]);
        self.nibble = None;
        self.edited(p, off);
    }

    /// Starts an undo step for a change of side `side`.
    fn push_undo(&mut self, side: usize) {
        self.undo.push(Step {
            side,
            at: 0,
            len: 0,
            bytes: Vec::new(),
            state: self.state[side],
        });
        self.last_state += 1;
        self.state[side] = self.last_state;
        self.redo.clear();
        self.run = None;
        self.nibble = None;
        if self.undo.len() > 20 {
            self.undo.remove(0);
        }
    }

    /// Puts back the side of `step`, returning the step that brings the current bytes back.
    fn swap_step(&mut self, step: Step) -> Step {
        let (s, at, len) = (step.side, step.at, step.bytes.len());
        let same = len == step.len;
        self.stop_moved_scan();
        let removed = Arc::make_mut(&mut self.data[s])
            .splice(at..at + step.len, step.bytes)
            .collect();
        let back = Step {
            side: s,
            at,
            len,
            bytes: removed,
            state: std::mem::replace(&mut self.state[s], step.state),
        };
        self.refresh_modified(s);
        self.run = None;
        self.nibble = None;
        self.recompute_bytes(at, if same { at + len } else { usize::MAX });
        back
    }

    pub fn undo(&mut self) {
        if let Some(step) = self.undo.pop() {
            let back = self.swap_step(step);
            self.redo.push(back);
        }
    }

    pub fn redo(&mut self) {
        if let Some(step) = self.redo.pop() {
            let back = self.swap_step(step);
            self.undo.push(back);
        }
    }

    pub fn copy_range(&mut self, i: usize, from: usize, to: usize) {
        if self.read_only[to] {
            self.status = if self.preview {
                tr("msg.preview_read_only").into()
            } else {
                tr("msg.readonly").into()
            };
            return;
        }
        let r = self.diffs[i].clone();
        self.push_undo(to);
        let src_end = r.end.min(self.data[from].len());
        let src = self.data[from][r.start.min(src_end)..src_end].to_vec();
        let dst_end = r.end.min(self.data[to].len());
        let dst_start = r.start.min(dst_end);
        self.splice(to, dst_start..dst_end, &src);
        let pos = r.start;
        if let Some(ni) = self.diffs.iter().position(|d| d.start >= pos) {
            self.select(ni);
        } else {
            self.cur = None;
        }
    }

    pub fn copy_current(&mut self, to_right: bool) {
        let Some(i) = self.cur else { return };
        let n = self.n();
        let (from, to) = match (n, to_right) {
            (2, true) => (0, 1),
            (2, false) => (1, 0),
            (_, true) => (0, 1),
            (_, false) => (2, 1),
        };
        self.copy_range(i, from, to);
    }

    pub fn copy_all(&mut self, to_right: bool) {
        let (from, to) = if to_right {
            (0, 1)
        } else {
            (self.n() - 1, self.n() - 2)
        };
        if self.read_only[to] || self.diffs.is_empty() {
            if self.read_only[to] {
                self.status = if self.preview {
                    tr("msg.preview_read_only").into()
                } else {
                    tr("msg.readonly").into()
                };
            }
            return;
        }
        let n = self.diffs.len();
        self.push_undo(to);
        let src = self.data[from].clone();
        self.splice(to, 0..self.data[to].len(), &src);
        self.bulk_step = Some((to, self.state[to]));
        self.bulk_edit = Some(trf("msg.copied_blocks", &[("n", n.to_string())]));
    }

    /// Saves what is changed, a merge result kept apart from its inputs to a file it asks for.
    pub fn save(&mut self) -> anyhow::Result<()> {
        if self.result_unsaved() {
            let Some(out) = crate::ui::file_dialog::ask_result(Some(&self.paths[1])) else {
                return Ok(());
            };
            let before = std::mem::replace(&mut self.paths[1], out);
            self.ask_result = false;
            let saved = self.save_changed();
            // Not written there: the next save asks again, rather than try the same file.
            if self.modified[1] {
                self.paths[1] = before;
                self.ask_result = true;
            }
            return saved;
        }
        self.save_changed()
    }

    /// Writes each changed side that is not read-only, even when another cannot be written,
    /// and returns the first error. Typing after saving starts a new undo step, though the
    /// second digit of a half-typed byte still completes it.
    fn save_changed(&mut self) -> anyhow::Result<()> {
        self.run = None;
        let mut error = None;
        let mut saved = Vec::new();
        let result = if self.n() == 3 {
            1
        } else {
            self.n().saturating_sub(1)
        };
        for i in 0..self.n() {
            if !self.modified[i] && !(self.output_pending && i == result) {
                continue;
            }
            let written = if self.read_only[i] {
                Err(anyhow::anyhow!("{}", tr("msg.readonly")))
            } else {
                crate::core::fsutil::write_atomic(&self.paths[i], &self.data[i])
            };
            match written {
                Ok(warning) => {
                    self.saved[i] = self.state[i];
                    self.modified[i] = false;
                    saved.push(crate::core::fsutil::saved_status(
                        self.paths[i].display().to_string(),
                        warning,
                    ));
                    // Saving an edited input, or the result over a captured input, is
                    // intentional: it is not a foreign change.
                    if let Some(sources) = &mut self.merge_sources {
                        sources.refresh_input(&self.paths[i]);
                    }
                    if i == result {
                        self.output_pending = false;
                        self.result_written = true;
                        self.result_digest = crate::core::vcs::file_digest(&self.paths[i]);
                    }
                }
                Err(e) => {
                    error.get_or_insert(e);
                }
            }
        }
        // A mergetool output: finalize only after every edited input has been written, as a
        // text merge saves left and right before the result. A retry that only writes a
        // remaining input still finalizes a result this view already wrote.
        if self.merge_output
            && error.is_none()
            && self.result_written
            && !self.modified[result]
            && !self.output_pending
            && self.result_digest == crate::core::vcs::file_digest(&self.paths[result])
        {
            let stale = self
                .merge_sources
                .as_ref()
                .is_some_and(|s| !s.stale().is_empty());
            let changed = self
                .opened_result
                .as_ref()
                .is_some_and(|opened| self.data[result].as_slice() != opened.as_slice());
            let finalized = changed && !stale;
            crate::core::merge_session::record_save(&self.paths[result], finalized);
        }
        if !saved.is_empty() {
            self.status = saved.join(" · ");
        }
        error.map_or(Ok(()), Err)
    }

    /// Whether the merge result is changed and no file has been chosen for it yet.
    pub fn result_unsaved(&self) -> bool {
        self.ask_result && self.n() == 3 && self.modified[1] && !self.read_only[1]
    }

    /// Undoes "Copy all" from its toast, unless something was changed or undone since.
    pub fn undo_bulk_edit(&mut self) {
        let Some((side, state)) = self.bulk_step.take() else {
            return;
        };
        if self.state[side] == state && self.undo.last().is_some_and(|s| s.side == side) {
            self.undo();
        }
    }

    pub fn outcome(&self) -> Outcome {
        if self.diffs.is_empty() {
            Outcome::Identical
        } else {
            Outcome::Different
        }
    }

    pub fn status_line(&self) -> String {
        let mut s = if self.diffs.is_empty() {
            tr("msg.binary_identical").to_string()
        } else {
            match self.cur {
                Some(c) => trf(
                    "msg.diff_of",
                    &[
                        ("n", (c + 1).to_string()),
                        ("total", self.diffs.len().to_string()),
                    ],
                ),
                None => trf("msg.diff_count", &[("total", self.diffs.len().to_string())]),
            }
        };
        let sizes: Vec<String> = self
            .data
            .iter()
            .map(|d| crate::core::report::fmt_size(Some(d.len() as u64)))
            .collect();
        s.push_str(&format!("  |  {}: {}", tr("col.size"), sizes.join(" / ")));
        if let Some(c) = self.cursor {
            s.push_str(&format!("  |  {} 0x{c:08X} ({c})", tr("label.offset")));
        }
        if !self.status.is_empty() {
            s.push_str("  |  ");
            s.push_str(&self.status);
        }
        s
    }

    pub fn ui(&mut self, ui: &mut Ui, cfg: &Config, c: &Colors) {
        if self.preview {
            self.read_only.fill(true);
        }
        if self.bpl != cfg.binary_bytes_per_line.clamp(4, 64) {
            self.bpl = cfg.binary_bytes_per_line.clamp(4, 64);
        }
        if self.moved_setting != Some(cfg.binary_moved_blocks) {
            self.moved_setting = Some(cfg.binary_moved_blocks);
            if self.detect_moved != cfg.binary_moved_blocks {
                self.detect_moved = cfg.binary_moved_blocks;
                self.invalidate_moved();
            }
        }
        self.layout = cfg.text_layout;
        self.align();
        let bpl = self.bpl;
        let active = ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Cut
                        | egui::Event::Key { pressed: true, .. }
                )
            })
        });
        self.handle_keys(ui);
        // Edits clear old annotations immediately. Wait briefly before finding new matches,
        // so typing does not scan the complete buffers at every keystroke.
        self.poll_moved_scan();
        if self.moved_dirty {
            let now = ui.input(|i| i.time);
            let due = *self.moved_due.get_or_insert(now + 0.15);
            if active {
                self.moved_due = Some(now + 0.15);
            } else if now >= due && self.moved_job.is_none() {
                self.start_moved_scan(ui.ctx());
            }
            if let Some(due) = self.moved_due.filter(|&due| due > now) {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(
                        (due - now).max(0.0),
                    ));
            }
        }
        // A folder docked preview uses the strip above for path / count / prev / next.
        if !self.preview {
            widgets::toolbar(ui, |ui| {
                let pal = widgets::pal(ui);
                let key = widgets::with_key;
                // Grouped and captioned as the text view's toolbar is.
                let wide = ui.available_width() > 1250.0;
                let caption = |k: &'static str| wide.then(|| tr(k));
                widgets::tool_group(ui, caption("toolbar.differences"), |ui| {
                    if widgets::icon_button(ui, Icon::First, &Cmd::FirstDiff.tip()).clicked() {
                        self.first_diff();
                    }
                    if widgets::icon_button_hint(
                        ui,
                        Icon::Prev,
                        &Cmd::PrevDiff.tip(),
                        tr("tip.nav_diff"),
                    )
                    .clicked()
                        && !self.prev_diff()
                    {
                        self.step_file = Some(false);
                    }
                    let counter = match self.cur {
                        Some(c) => format!("{} / {}", c + 1, self.diffs.len()),
                        None => format!("– / {}", self.diffs.len()),
                    };
                    widgets::chip(ui, &counter, pal.text, pal.control);
                    if widgets::icon_button_hint(
                        ui,
                        Icon::Next,
                        &Cmd::NextDiff.tip(),
                        tr("tip.nav_diff"),
                    )
                    .clicked()
                        && !self.next_diff()
                    {
                        self.step_file = Some(true);
                    }
                    if widgets::icon_button(ui, Icon::Last, &Cmd::LastDiff.tip()).clicked() {
                        self.last_diff();
                    }
                });
                widgets::tool_group(ui, caption("toolbar.copy"), |ui| {
                    if widgets::icon_button(ui, Icon::CopyRight, &Cmd::CopyRight.tip()).clicked() {
                        self.copy_current(true);
                    }
                    if widgets::icon_button(ui, Icon::CopyLeft, &Cmd::CopyLeft.tip()).clicked() {
                        self.copy_current(false);
                    }
                });
                widgets::tool_group(ui, caption("menu.edit"), |ui| {
                    if widgets::icon_button_enabled(
                        ui,
                        !self.undo.is_empty(),
                        Icon::Undo,
                        &Cmd::Undo.tip(),
                    )
                    .clicked()
                    {
                        self.undo();
                    }
                    if widgets::icon_button_enabled(
                        ui,
                        !self.redo.is_empty(),
                        Icon::Redo,
                        &Cmd::Redo.tip(),
                    )
                    .clicked()
                    {
                        self.redo();
                    }
                    if widgets::toggle_button(
                        ui,
                        &mut self.insert,
                        tr("label.insert_mode"),
                        &key(tr("tip.insert_mode"), "Insert"),
                    )
                    .clicked()
                    {
                        self.nibble = None;
                    }
                });
                widgets::tool_group(ui, caption("menu.view"), |ui| {
                    if widgets::icon_button(ui, Icon::Search, &Cmd::Find.tip()).clicked() {
                        self.open_find();
                    }
                    if widgets::icon_button(
                        ui,
                        Icon::Method,
                        &key(tr("cmd.goto_offset"), Cmd::GotoLine.key()),
                    )
                    .clicked()
                    {
                        self.goto = Some(String::new());
                    }
                    ui.add_enabled_ui(self.detect_moved, |ui| {
                        if widgets::layout_choice(ui, &mut self.layout) {
                            self.layout_choice = Some(self.layout);
                        }
                    });
                });
            });
            widgets::toolbar(ui, |ui| {
                if widgets::checkbox(ui, &mut self.detect_moved, tr("binary.moved_blocks"))
                    .on_hover_text(tr("binary.moved_hint"))
                    .changed()
                {
                    self.moved_choice = Some(self.detect_moved);
                    self.invalidate_moved();
                    self.moved_due = Some(0.0);
                    ui.ctx().request_repaint();
                }
                if self.detect_moved {
                    ui.add_space(f32::from(theme::space::SM));
                    let pal = widgets::pal(ui);
                    widgets::chip(ui, &self.moved.len().to_string(), pal.text, pal.control)
                        .on_hover_text(trf(
                            "binary.moved_count",
                            &[("n", self.moved.len().to_string())],
                        ));
                    widgets::toolbar_sep(ui);
                    if widgets::bar_button(
                        ui,
                        self.moved_partner().is_some(),
                        None,
                        tr("binary.moved_partner"),
                        false,
                    )
                    .clicked()
                    {
                        self.go_to_moved_partner();
                        ui.memory_mut(|m| m.request_focus(self.id.with("body")));
                    }
                    if let Some((p, at)) = self.moved_partner() {
                        ui.label(trf(
                            "binary.moved_at",
                            &[
                                ("side", crate::core::report::side_name(p, self.n()).into()),
                                ("offset", format!("{at:08X}")),
                            ],
                        ));
                    }
                }
            });
        }
        self.align();
        if self.find.open {
            self.find_bar(ui);
        }
        if self.outcome() == Outcome::Identical {
            let color = widgets::pal(ui).success;
            widgets::info_bar(ui, Icon::Check, tr("msg.binary_identical"), color);
        }
        let n = self.n();
        let avail = ui.available_rect_before_wrap();
        let header_h = 36.0;
        let loc_w = if cfg.show_location_pane {
            cfg.map_width(n)
        } else {
            0.0
        };
        let vbar_w = 12.0;
        let left = avail.left();
        let right = avail.right() - vbar_w - loc_w;
        let pane_w = (right - left) / n as f32;
        let top = avail.top() + header_h;
        let font = FontId::monospace(cfg.code_px());
        let row_h = ui.fonts_mut(|f| f.row_height(&font)) + 2.0;
        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let content_w = 8.0 + (11.0 + 4.0 * bpl as f32) * char_w;
        let overflow = (content_w - pane_w).max(0.0);
        self.hscroll = self.hscroll.clamp(0.0, overflow);
        let bottom = avail.bottom() - if overflow > 0.0 { 14.0 } else { 0.0 };
        let visible = (bottom - top) / row_h;
        self.page_rows = (visible.floor() as usize).saturating_sub(1).max(1);
        let max_len = self.data.iter().map(|d| d.len()).max().unwrap_or(0);
        let shown = self.shown_len();
        // The cursor can stand just past the last byte, where typing adds one.
        let end = shown.max(
            self.cursor
                .map_or(0, |c| self.position_of(self.side_of(c), c) + 1),
        );
        let total = end.div_ceil(bpl).max(1);

        let pal = widgets::pal(ui);
        // The gaps around the bytes (header row, corners) are one frame, as in text.
        ui.painter().rect_filled(avail, 0.0, pal.frame_background);
        // The right column (location pane and scroll bar) is one strip down to the bottom.
        let vtrack = if loc_w > 0.0 {
            c.overview_background
        } else {
            c.text_background
        };
        let column = Rect::from_min_max(pos2(right, top), avail.max);
        ui.painter().rect_filled(column, 0.0, vtrack);
        let header_rect =
            Rect::from_min_max(avail.min, pos2(avail.right(), avail.top() + header_h));
        ui.painter()
            .rect_filled(header_rect, 0.0, pal.frame_background);
        ui.painter().hline(
            header_rect.x_range(),
            header_rect.bottom() - 0.5,
            Stroke::new(1.0_f32, pal.border),
        );
        let active_side = self.cursor.map(|c| self.side_of(c));
        for p in 0..n {
            let r = Rect::from_min_size(
                pos2(left + p as f32 * pane_w, avail.top()),
                vec2(pane_w, header_h),
            );
            let path = self.paths[p].display().to_string();
            let name = self.paths[p]
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            let size = crate::core::report::fmt_size(Some(self.data[p].len() as u64));
            let label = crate::core::report::side_name(p, n);
            let modified = self.modified[p];
            let header = widgets::PaneHeader {
                side: p,
                panes: n,
                label,
                active: active_side == Some(p),
                name: &name,
                dir: "",
                hover: &path,
            };
            widgets::pane_header(ui, r, &header, |ui| {
                // A preview is read-only throughout: its header says so, with no lock to open.
                if !self.preview {
                    let lock = if self.read_only[p] {
                        Icon::Lock
                    } else {
                        Icon::Unlock
                    };
                    let lock_tip = if self.read_only[p] {
                        tr("tip.unlock_side")
                    } else {
                        tr("tip.lock_side")
                    };
                    let toggled = widgets::toggle_button_named(
                        ui,
                        &mut self.read_only[p],
                        Some(lock),
                        "",
                        tr("label.read_only"),
                        lock_tip,
                    );
                    // A file out of an archive that cannot be written back stays locked: saving
                    // it would change nothing but a temporary copy.
                    if toggled.clicked()
                        && !self.read_only[p]
                        && self
                            .paths
                            .get(p)
                            .is_some_and(|path| crate::core::archive::read_only_copy(path))
                    {
                        self.read_only[p] = true;
                        self.status = tr("msg.archive_copy_locked").to_string();
                    }
                }
                widgets::chip(ui, &size, pal.text_dim, pal.control);
                let access_key = if self.read_only[p] {
                    "label.read_only"
                } else {
                    "label.writable"
                };
                widgets::pane_state(
                    ui,
                    access_key,
                    modified,
                    self.preview.then(|| tr("msg.preview_read_only")),
                );
            });
        }

        let body = Rect::from_min_max(pos2(left, top), pos2(right, bottom));
        let resp = ui.interact(body, self.id.with("body"), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Document, true, tr("help.binary_compare"))
        });
        if ui.rect_contains_pointer(body) {
            self.scroll -= ui.input(|i| i.smooth_scroll_delta.y) / row_h;
            self.hscroll =
                (self.hscroll - ui.input(|i| i.smooth_scroll_delta.x)).clamp(0.0, overflow);
        }
        if let Some(off) = self.scroll_to.take() {
            let side = self.scroll_side.take().unwrap_or_else(|| self.side_of(off));
            let position = self.position_of(side, off);
            let l = (position / bpl) as f32;
            if l < self.scroll || l > self.scroll + visible - 2.0 {
                self.scroll = l - (visible / 3.0).floor();
            }
            let col = if self.ascii {
                11 + 3 * bpl + position % bpl
            } else {
                10 + 3 * (position % bpl)
            };
            let x = 4.0 + col as f32 * char_w;
            if x < self.hscroll {
                self.hscroll = x;
            } else if x + 2.0 * char_w > self.hscroll + pane_w {
                self.hscroll = x + 2.0 * char_w - pane_w;
            }
            self.hscroll = self.hscroll.clamp(0.0, overflow);
        }
        let max_scroll = (total as f32 - visible + 1.0).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max_scroll);
        let first = self.scroll.floor() as usize;
        let last = (first + visible.ceil() as usize + 1).min(total);
        // Character columns of a line: the offset, then each byte as "HH ", a space and the text.
        let hex_col = 10.0;
        let text_col = hex_col + 3.0 * bpl as f32 + 1.0;

        if resp.clicked() {
            resp.request_focus();
            if let Some(pos) = resp.interact_pointer_pos() {
                let line = (self.scroll + (pos.y - top) / row_h).floor() as usize;
                let p = (((pos.x - left) / pane_w).floor() as usize).min(n - 1);
                let col = (pos.x - (left + p as f32 * pane_w) - 4.0 + self.hscroll) / char_w;
                let hit = if (hex_col..text_col - 1.0).contains(&col) {
                    Some((((col - hex_col) / 3.0) as usize, false))
                } else if (text_col..text_col + bpl as f32).contains(&col) {
                    Some(((col - text_col) as usize, true))
                } else {
                    None
                };
                if let Some((k, ascii)) = hit {
                    self.pane = Some(p);
                    self.ascii = ascii;
                    self.move_cursor(self.offset_at(p, line * bpl + k));
                }
            }
        }

        let refs: Vec<&[u8]> = self.data.iter().map(|d| d.as_slice()).collect();
        let cur_range = self.cur.map(|i| self.diffs[i].clone());
        for p in 0..n {
            let x0 = left + p as f32 * pane_w;
            let rect = Rect::from_min_max(pos2(x0, top), pos2(x0 + pane_w - 2.0, bottom));
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, c.text_background);
            let cursor_at = self.cursor.map(|off| self.position_of(p, off));
            for line in first..last {
                let y = top + (line as f32 - self.scroll) * row_h;
                let mut job = LayoutJob::default();
                let fmt = |color: Color32, bg: Color32| TextFormat {
                    font_id: font.clone(),
                    color,
                    background: bg,
                    ..Default::default()
                };
                let row = line * bpl..(line + 1) * bpl;
                let label = if self.runs.is_empty() {
                    Some(row.start)
                } else {
                    row.clone().find_map(|d| self.byte_at(p, d))
                };
                job.append(
                    &label.map_or_else(|| " ".repeat(10), |off| format!("{off:08X}  ")),
                    0.0,
                    fmt(c.gutter_text, Color32::TRANSPARENT),
                );
                let mut ascii = LayoutJob::default();
                for d in row {
                    let at = self.byte_at(p, d);
                    let byte = at.map(|o| refs[p][o]);
                    // Compact rows keep the offset of a blank cell past the end of a side.
                    let off = if self.runs.is_empty() { Some(d) } else { at };
                    let differs = self.differs_at(&refs, d);
                    let sel =
                        off.is_some_and(|o| cur_range.as_ref().is_some_and(|r| r.contains(&o)));
                    let bg = match (at, differs, sel) {
                        (None, _, _) if d < shown => c.missing_line,
                        (Some(o), _, _) if self.is_moved(p, o) => c.moved_line,
                        (_, true, true) => c.changed_text_current,
                        (_, true, false) => c.changed_text,
                        _ => Color32::TRANSPARENT,
                    };
                    let found = at.is_some_and(|o| {
                        self.hit
                            .as_ref()
                            .is_some_and(|(side, h)| *side == p && h.contains(&o))
                    });
                    let bg = if cursor_at == Some(d) || found {
                        c.search_match
                    } else {
                        bg
                    };
                    let hex = byte
                        .map(|b| format!("{b:02X}"))
                        .unwrap_or_else(|| "  ".into());
                    job.append(&hex, 0.0, fmt(c.text, bg));
                    job.append(" ", 0.0, fmt(c.text, Color32::TRANSPARENT));
                    let ch = match byte {
                        Some(b) if (0x20..0x7f).contains(&b) => b as char,
                        Some(_) => '.',
                        None => ' ',
                    };
                    ascii.append(&ch.to_string(), 0.0, fmt(c.text, bg));
                }
                job.append(" ", 0.0, fmt(c.text, Color32::TRANSPARENT));
                for s in ascii.sections.iter() {
                    let t = &ascii.text[s.byte_range.start.0..s.byte_range.end.0];
                    job.append(t, 0.0, s.format.clone());
                }
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                painter.galley(pos2(x0 + 4.0 - self.hscroll, y + 1.0), galley, c.text);
            }
            if let (Some(off), Some(pos), true) = (self.cursor, cursor_at, self.pane == Some(p)) {
                let line = pos / bpl;
                if (first..last).contains(&line) {
                    let k = (pos % bpl) as f32;
                    let (col, width) = if self.ascii {
                        (text_col + k, 1.0)
                    } else if self.nibble == Some((p, off)) {
                        (hex_col + 3.0 * k + 1.0, 1.0)
                    } else {
                        (hex_col + 3.0 * k, 2.0)
                    };
                    let y = top + (line as f32 - self.scroll) * row_h;
                    let r = Rect::from_min_size(
                        pos2(x0 + 4.0 + col * char_w - self.hscroll, y + 1.0),
                        vec2(width * char_w, row_h - 2.0),
                    );
                    painter.rect_stroke(
                        r.expand(1.0),
                        theme::radius::XS,
                        Stroke::new(1.5_f32, c.ui.accent),
                        StrokeKind::Inside,
                    );
                }
            }
            ui.painter().line_segment(
                [
                    pos2(x0 + pane_w - 1.0, avail.top()),
                    pos2(x0 + pane_w - 1.0, avail.bottom()),
                ],
                Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
            );
        }

        if cfg.show_location_pane {
            let loc = Rect::from_min_max(pos2(right, top), pos2(right + loc_w - 2.0, bottom));
            // Marks less than a pixel apart look the same merged.
            let merge = (total as f32 / loc.height().max(1.0)) as usize;
            let moved = c.change_marker.gamma_multiply(0.35);
            self.update_marks((
                self.generation,
                bpl,
                merge,
                moved,
                c.change_marker,
                c.ui.accent,
            ));
            if let Some(t) = widgets::location_pane(
                ui,
                self.id.with("loc"),
                loc,
                total,
                n,
                &self.marks,
                self.scroll,
                visible,
                c.overview_background,
                c.overview_viewport,
            ) {
                self.scroll = (t - visible / 2.0).clamp(0.0, max_scroll);
            }
        }
        let vbar = Rect::from_min_max(pos2(right + loc_w, top), pos2(avail.right(), bottom));
        widgets::vscrollbar(
            ui,
            self.id.with("vbar"),
            vbar,
            &mut self.scroll,
            total + 1,
            visible,
        );
        if overflow > 0.0 {
            // Each pane has its own scroll bar, as in text; all move the one shared offset.
            for p in 0..n {
                let x0 = left + p as f32 * pane_w;
                let hbar =
                    Rect::from_min_max(pos2(x0, bottom), pos2(x0 + pane_w - 1.0, avail.bottom()));
                ui.painter().rect_filled(hbar, 0.0, c.text_background);
                widgets::hscrollbar(
                    ui,
                    self.id.with(("hbar", p)),
                    hbar,
                    &mut self.hscroll,
                    content_w,
                    pane_w,
                );
            }
        }
        ui.allocate_rect(avail, Sense::hover());
        self.goto_dialog(ui, max_len);
    }

    /// Cursor keys, and typing, deleting and pasting bytes on the side being edited.
    fn handle_keys(&mut self, ui: &Ui) {
        // A folder docked preview leaves Up/Down (and Page/Home/End) to the folder list, as a
        // text preview does with `keys_enabled = false`. Editing the hex view is for a tab.
        if self.preview {
            return;
        }
        let ctx = ui.ctx();
        if widgets::typing(ctx)
            // Toolbar controls own their keyboard input: Space on the moved-block checkbox
            // must never also overwrite a byte in the ASCII column.
            || ctx.memory(|m| m.focused()).is_some_and(|id| id != self.id.with("body"))
            || self.goto.is_some()
            || widgets::modal_open(ctx)
            || egui::Popup::is_any_open(ctx)
        {
            return;
        }
        let bpl = self.bpl;
        let page = bpl * self.page_rows;
        let end = match self.pane {
            Some(p) => self.data[p].len(),
            None => self.data.iter().map(|d| d.len()).max().unwrap_or(0),
        };
        let at = self.cursor.unwrap_or(0).min(end);
        let side = self.side_of(at);
        let d = self.position_of(side, at);
        let row = |d: usize| self.offset_at(side, d);
        let back = |d: usize| match self.byte_at(side, d) {
            None if !self.runs.is_empty() => row(d).saturating_sub(1),
            _ => row(d),
        };
        let line_start = d - d % bpl;
        let line_end = if self.runs.is_empty() {
            line_start + bpl - 1
        } else {
            (line_start..line_start + bpl)
                .rev()
                .find_map(|d| self.byte_at(side, d))
                .unwrap_or(at)
        };
        let down = if d + bpl <= self.position_of(side, end) {
            row(d + bpl)
        } else {
            at
        };
        let mut target = None;
        let (mut insert, mut delete) = (false, None);
        let mut typed = String::new();
        let mut pasted = None;
        ui.input_mut(|i| {
            for (modifiers, key, to) in [
                (Modifiers::COMMAND, Key::Home, 0),
                (Modifiers::COMMAND, Key::End, end),
                (Modifiers::NONE, Key::ArrowLeft, at.saturating_sub(1)),
                (Modifiers::NONE, Key::ArrowRight, at + 1),
                (
                    Modifiers::NONE,
                    Key::ArrowUp,
                    d.checked_sub(bpl).map_or(at, back),
                ),
                (Modifiers::NONE, Key::ArrowDown, down),
                (Modifiers::NONE, Key::PageUp, back(d.saturating_sub(page))),
                (Modifiers::NONE, Key::PageDown, row(d + page)),
                (Modifiers::NONE, Key::Home, row(line_start)),
                (Modifiers::NONE, Key::End, line_end),
            ] {
                if i.consume_key(modifiers, key) {
                    target = Some(to);
                }
            }
            insert = i.consume_key(Modifiers::NONE, Key::Insert);
            if i.consume_key(Modifiers::NONE, Key::Delete) {
                delete = Some(false);
            }
            if i.consume_key(Modifiers::NONE, Key::Backspace) {
                delete = Some(true);
            }
            for e in &i.events {
                match e {
                    egui::Event::Text(t) => typed.push_str(t),
                    egui::Event::Paste(t) => pasted = Some(t.clone()),
                    _ => {}
                }
            }
        });
        if let Some(to) = target {
            self.move_cursor(to);
        }
        if insert {
            self.insert = !self.insert;
            self.nibble = None;
        }
        if let Some(back) = delete {
            self.delete(back);
        }
        if self.pane.is_some() {
            for ch in typed.chars() {
                self.type_char(ch);
            }
            if let Some(text) = pasted {
                self.paste(&text);
            }
        }
    }

    fn find_bar(&mut self, ui: &mut Ui) {
        widgets::toolbar(ui, |ui| {
            let dim = widgets::pal(ui).text_dim;
            ui.add_space(f32::from(theme::space::XS));
            widgets::inline_icon(ui, Icon::Search, dim);
            ui.add_space(f32::from(theme::space::XS));
            let r = widgets::bar_field(ui, &mut self.find.query, tr("label.find_bytes"));
            if self.find.focus {
                r.request_focus();
                widgets::select_all(ui.ctx(), r.id, &self.find.query);
                self.find.focus = false;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                let back = ui.input(|i| i.modifiers.shift);
                self.find_next(!back);
                r.request_focus();
            }
            if ui.input(|i| i.key_pressed(Key::Escape))
                && self.goto.is_none()
                && !widgets::modal_open(ui.ctx())
            {
                self.find.open = false;
                self.hit = None;
            }
            let key = widgets::with_key;
            if widgets::icon_button(ui, Icon::Prev, &Cmd::FindPrev.tip()).clicked() {
                self.find_next(false);
            }
            if widgets::icon_button(ui, Icon::Next, &Cmd::FindNext.tip()).clicked() {
                self.find_next(true);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::Close, &key(tr("btn.close"), "Esc")).clicked() {
                    self.find.open = false;
                    self.hit = None;
                }
            });
        });
    }

    fn goto_dialog(&mut self, ui: &mut Ui, max_len: usize) {
        let Some(mut g) = self.goto.take() else {
            return;
        };
        let mut open = !ui.input(|i| i.key_pressed(Key::Escape));
        let mut go = false;
        // Floating, not modal, as the text view's Go to line: the bytes behind stay in reach.
        widgets::fixed_dialog_window(
            ui.ctx(),
            tr("cmd.goto_offset"),
            widgets::dialog_size::COMPACT,
        )
        .show(ui.ctx(), |ui| {
            // A menu or a dialog over this one has the keys while it is open.
            let covered = widgets::modal_open(ui.ctx()) || egui::Popup::is_any_open(ui.ctx());
            let keys = (!covered).then(|| widgets::DialogKeys::begin(ui));
            let moved = keys.as_ref().is_some_and(widgets::DialogKeys::moved);
            let close = widgets::dialog_title_close(ui, tr("cmd.goto_offset"));
            open &= !close.clicked();
            let field = ui.horizontal(|ui| {
                let caption = ui.label(tr("label.offset")).id;
                let hint = format!("0 – 0x{:X}", max_len.saturating_sub(1));
                let r = ui
                    .add(
                        egui::TextEdit::singleline(&mut g)
                            .hint_text(hint)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(caption);
                // Enter takes the keys from the field: look before giving them back.
                if !moved && r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    go = true;
                }
                r
            });
            widgets::dialog_footer(ui, |ui| {
                let ok = widgets::primary_button(ui, tr("btn.ok"));
                let cancel = widgets::secondary_button(ui, tr("btn.cancel"));
                go |= ok.clicked();
                open &= !cancel.clicked();
                if let Some(keys) = keys {
                    keys.end(ui.ctx(), &[&field.inner, &ok, &cancel, &close]);
                }
            });
        });
        if go {
            if let Ok(loc) = crate::core::change_explorer::parse_location(g.trim()) {
                match self.apply_change_location(&loc) {
                    Ok(()) => {}
                    Err(key) => self.status = crate::i18n::tr(key).to_string(),
                }
            } else {
                match binary::parse_offset(&g) {
                    // within the side being edited, or just past its end where typing adds bytes
                    Some(off) if self.pane.is_some() => self.move_cursor(off),
                    Some(off) => self.go_to(off),
                    None => self.status = trf("msg.not_found", &[("text", g)]),
                }
            }
        } else if open {
            self.goto = Some(g);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved_view() -> (tempfile::TempDir, BinaryView) {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c): (Vec<u8>, Vec<u8>, Vec<u8>) =
            ((0..64).collect(), (64..128).collect(), (128..192).collect());
        let paths = vec![dir.path().join("a.bin"), dir.path().join("b.bin")];
        std::fs::write(&paths[0], [a.clone(), b.clone(), c.clone()].concat()).unwrap();
        std::fs::write(&paths[1], [a, c, b].concat()).unwrap();
        let mut view = BinaryView::load(paths).unwrap();
        view.refresh_moved();
        (dir, view)
    }

    #[test]
    fn moved_blocks_navigate_without_editing_and_refresh_after_edits_and_undo() {
        let (_dir, mut v) = moved_view();
        let original = v.data.clone();
        let differences = v.diffs.clone();
        assert_eq!(v.moved.len(), 2);
        v.pane = Some(0);
        v.move_cursor(69);
        assert!(v.is_moved(0, 69));
        assert_eq!(v.moved_partner(), Some((1, 133)));
        v.read_only[1] = true;
        v.go_to_moved_partner();
        assert_eq!((v.pane, v.cursor), (Some(1), Some(133)));
        v.go_to_moved_partner();
        assert_eq!((v.pane, v.cursor), (Some(0), Some(69)));
        assert_eq!(v.data, original);
        assert_eq!(v.diffs, differences);
        assert!(v.undo.is_empty() && !v.is_modified());
        v.move_cursor(64);
        v.write_bytes(&[250; 64]);
        assert!(
            v.moved.is_empty(),
            "an old correspondence is never shown after an edit"
        );
        v.refresh_moved();
        assert!(!v.is_moved(0, 69));
        v.move_cursor(69);
        assert_eq!(v.moved_partner(), None);
        v.undo();
        v.refresh_moved();
        assert_eq!(v.data, original);
        assert_eq!(v.moved.len(), 2);
        v.redo();
        v.refresh_moved();
        assert!(!v.is_moved(0, 69));
        v.undo();
        v.refresh_moved();
        v.detect_moved = false;
        v.invalidate_moved();
        v.refresh_moved();
        assert!(v.moved.is_empty());
        assert!(!v.is_moved(0, 69));
        assert_eq!(v.diffs, differences);
        v.detect_moved = true;
        v.invalidate_moved();
        v.refresh_moved();
        v.pane = Some(1);
        v.move_cursor(133);
        let moves = v.moved.clone();
        v.write_bytes(&[0]);
        assert_eq!(v.data, original, "read-only side refuses writes");
        assert_eq!(v.moved, moves);
        v.read_only[1] = false;
        v.copy_all(true);
        v.refresh_moved();
        assert!(v.diffs.is_empty() && v.moved.is_empty());
        v.undo();
        v.refresh_moved();
        assert_eq!(v.data, original);
        assert_eq!(v.moved.len(), 2);
    }

    /// The runs of `samples/*/bin/firmware.bin` the two sides share: the right side's range
    /// and how far the left side's copy is from it.
    const FIRMWARE_RUNS: [(Range<usize>, isize); 18] = [
        (0x20..0x3f, 1),
        (0x41..0x100, -1),
        (0x105..0x200, -1),
        (0x200..0x380, 4),
        (0x383..0x3b5, 1),
        (0x3b7..0x3e8, 2),
        (0x3e9..0x4fd, 4),
        (0x4fd..0x5fd, 8),
        (0x604..0x66f, 1),
        (0x66f..0x692, 3),
        (0x697..0x6b5, 2),
        (0x6b5..0x800, 4),
        (0x805..0x822, 5),
        (0x823..0x838, 5),
        (0x838..0xef0, 7),
        (0xef0..0xf48, 17),
        (0xf49..0xf76, 17),
        (0xf78..0xff0, 21),
    ];

    fn firmware_paths() -> [std::path::PathBuf; 2] {
        ["left", "right"].map(|side| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("samples/{side}/bin/firmware.bin"))
        })
    }

    /// A view of `left` and `right` written to a temporary folder.
    fn view_of(left: &[u8], right: &[u8]) -> (tempfile::TempDir, BinaryView) {
        let dir = tempfile::tempdir().unwrap();
        let paths = vec![dir.path().join("left.bin"), dir.path().join("right.bin")];
        std::fs::write(&paths[0], left).unwrap();
        std::fs::write(&paths[1], right).unwrap();
        (dir, BinaryView::load(paths).unwrap())
    }

    /// Checks that each left byte of the runs, `extra` bytes further on, has its right byte as
    /// its moved partner; runs that line up again are only compared.
    fn assert_runs(v: &mut BinaryView, runs: &[(Range<usize>, isize)], extra: isize) {
        v.pane = Some(0);
        for (right_range, shift) in runs {
            for right in right_range.clone() {
                let left = right.checked_add_signed(shift + extra).unwrap();
                assert_eq!(v.data[0][left], v.data[1][right]);
                if shift + extra != 0 {
                    v.move_cursor(left);
                    assert_eq!(v.moved_partner(), Some((1, right)), "left {left:#x}");
                }
            }
        }
    }

    #[test]
    fn firmware_sample_leading_insertion_recovers_header_and_repeated_runs() {
        let mut v = BinaryView::load(firmware_paths().into()).unwrap();
        v.refresh_moved();
        let baseline_moves = v.moved.clone();
        v.pane = Some(0);
        v.move_cursor(0);
        v.insert = true;
        v.write_bytes(&[0xa5]);
        v.refresh_moved();
        assert_eq!(v.data[0][0], 0xa5);
        assert_ne!(v.data[0][0], v.data[1][0]);
        assert!(!v.is_moved(0, 0));
        assert_eq!(&v.data[0][1..0x21], &v.data[1][..0x20]);
        for offset in 1..0x21 {
            assert!(v.is_moved(0, offset));
            assert!(v.is_moved(1, offset - 1));
            v.move_cursor(offset);
            assert_eq!(v.moved_partner(), Some((1, offset - 1)));
        }
        assert!(!v.is_moved(0, 0x21), "the byte only the left side has");
        assert_runs(&mut v, &FIRMWARE_RUNS, 1);
        v.undo();
        v.refresh_moved();
        assert_eq!(v.moved, baseline_moves);
    }

    #[test]
    fn firmware_sample_balanced_edits_detect_local_shift() {
        let base = include_bytes!("../../samples/right/bin/firmware.bin");
        for deleted in [1, 2] {
            let (_dir, mut v) = view_of(base, base);
            v.pane = Some(0);
            v.insert = true;
            v.move_cursor(0x20);
            v.write_bytes(&[0xa5]);
            v.move_cursor(0x40);
            for _ in 0..deleted {
                v.delete(false);
            }
            assert_eq!(v.data[0].len() + deleted - 1, v.data[1].len());
            v.refresh_moved();
            for left in 0x21..0x40 {
                assert_eq!(v.data[0][left], v.data[1][left - 1]);
                assert!(v.is_moved(0, left));
                v.move_cursor(left);
                assert_eq!(v.moved_partner(), Some((1, left - 1)));
            }
            assert!(!v.is_moved(0, 0x20));
            for removed in 0x3f..0x3f + deleted {
                assert!(!v.is_moved(1, removed));
            }
            v.move_cursor(0x40);
            assert_eq!(v.moved_partner(), (deleted == 2).then_some((1, 0x41)));
        }
    }

    #[test]
    fn firmware_opposite_pane_edits_keep_short_match() {
        let shift = 2;
        let mut v = BinaryView::load(firmware_paths().into()).unwrap();
        let removed = v.data[1][0x2f];
        v.pane = Some(0);
        v.insert = true;
        v.move_cursor(0x20);
        v.write_bytes(&[0xa6]);
        v.pane = Some(1);
        v.move_cursor(0x2f);
        v.delete(false);
        v.refresh_moved();
        for right in 0x20..0x2f {
            let left = right + shift;
            assert_eq!(v.data[0][left], v.data[1][right]);
            v.move_cursor(right);
            assert_eq!(v.moved_partner(), Some((0, left)), "{right:#x}");
        }
        assert!(!v.is_moved(0, 0x20));
        assert_eq!(v.data[0][0x2f + shift], removed);
        assert!(!v.is_moved(0, 0x2f + shift));
    }

    #[test]
    fn firmware_sample_deletion_keeps_later_runs_aligned() {
        for prepend in [false, true] {
            let mut v = BinaryView::load(firmware_paths().into()).unwrap();
            v.pane = Some(0);
            if prepend {
                v.insert = true;
                v.move_cursor(0);
                v.write_bytes(&[0xa5]);
            }
            v.move_cursor(0x120);
            v.delete(false);
            v.delete(false);
            let removed = 2 - isize::from(prepend);
            assert_eq!(v.data[0].len() as isize, 4101 - removed);
            v.refresh_moved();
            assert_runs(&mut v, &FIRMWARE_RUNS[3..], -removed);
            // The ten bytes only the left side has stay unmatched.
            let only_left = 0xef7 - removed as usize..0xf01 - removed as usize;
            assert!(only_left.into_iter().all(|at| !v.is_moved(0, at)));
        }
    }

    #[test]
    fn firmware_sample_insertion_detects_shifted_bytes() {
        let left = include_bytes!("../../samples/left/bin/firmware.bin");
        let right = include_bytes!("../../samples/right/bin/firmware.bin");
        // Inside the header both sides have at the same offsets.
        let at = 0x10;
        for baseline in [&left[..], &right[..]] {
            let (_dir, mut v) = view_of(baseline, right);
            v.refresh_moved();
            let baseline_moves = v.moved.clone();
            v.pane = Some(1);
            v.move_cursor(at);
            v.insert = true;
            v.write_bytes(&[0xa5]);
            assert_eq!(v.data[1].len(), right.len() + 1);
            assert_eq!(v.data[1][at], 0xa5);
            assert_eq!(&v.data[1][at + 1..], &right[at..]);
            v.refresh_moved();
            let m = v.moved.iter().find(|m| m.source.contains(&at)).unwrap();
            assert_eq!(m.target.start, m.source.start + 1);
            assert_eq!(v.data[0][m.source.clone()], v.data[1][m.target.clone()]);
            v.move_cursor(at + 1);
            assert_eq!(v.moved_partner(), Some((0, at)));
            v.go_to_moved_partner();
            assert_eq!((v.pane, v.cursor), (Some(0), Some(at)));
            v.undo();
            v.refresh_moved();
            assert_eq!(v.data[1].as_slice(), right);
            assert_eq!(v.moved, baseline_moves);
            assert_eq!(std::fs::read(&v.paths[1]).unwrap(), right);
        }
    }

    #[test]
    fn complex_firmware_fixture_tracks_each_shift_and_leaves_edits_unmatched() {
        let mut v = BinaryView::load(firmware_paths().into()).unwrap();
        v.refresh_moved();
        let found: Vec<_> = v
            .moved
            .iter()
            .map(|m| (m.source.clone(), m.target.clone()))
            .collect();
        let expected: Vec<_> = FIRMWARE_RUNS
            .iter()
            .map(|(right, shift)| {
                let left = right.start.checked_add_signed(*shift).unwrap()
                    ..right.end.checked_add_signed(*shift).unwrap();
                (left, right.clone())
            })
            .collect();
        assert_eq!(found, expected);
        assert_runs(&mut v, &FIRMWARE_RUNS, 0);
        for unmatched in [
            0x20..0x21,
            0xff..0x104,
            0x1ff..0x204,
            0x501..0x505,
            0xef7..0xf01,
            0xf87..0xf8d,
        ] {
            assert!(unmatched.into_iter().all(|at| !v.is_moved(0, at)));
        }
    }

    #[test]
    fn an_edit_stops_the_moved_scan_and_changes_the_bytes_in_place() {
        let (_dir, mut v) = moved_view();
        let ctx = egui::Context::default();
        let before = Arc::as_ptr(&v.data[0]);
        v.invalidate_moved();
        v.start_moved_scan(&ctx);
        assert!(v.moved_job.is_some());
        v.pane = Some(0);
        v.move_cursor(64);
        v.write_bytes(&[250]);
        assert_eq!(v.data[0][64], 250);
        assert!(v.moved_job.is_none(), "the scan is stopped");
        assert_eq!(Arc::as_ptr(&v.data[0]), before, "the side was not copied");
        assert_eq!(Arc::strong_count(&v.data[0]), 1);
        assert!(v.moved_dirty && v.moved.is_empty());
    }

    #[test]
    fn a_stopped_scan_gives_nothing_and_a_closed_view_stops_its_scan() {
        let stop = std::sync::atomic::AtomicBool::new(true);
        let a: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut b = a.clone();
        b.rotate_left(4096);
        assert!(binary::moved_blocks_until(&[&a, &b], &stop).is_none());

        let (_dir, mut v) = moved_view();
        v.invalidate_moved();
        v.start_moved_scan(&egui::Context::default());
        let flag = v.moved_job.as_ref().unwrap().stop.clone();
        drop(v);
        assert!(flag.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn moved_blocks_wait_for_idle_after_binary_typing() {
        let (_dir, mut v) = moved_view();
        let ctx = egui::Context::default();
        let cfg = Config::default();
        let colors = crate::ui::theme::colors(false);
        let frame = |v: &mut BinaryView, time, events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    events,
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 820.0))),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| v.ui(ui, &cfg, &colors));
                },
            );
            out.textures_delta.clear();
        };
        v.pane = Some(0);
        v.move_cursor(64);
        v.write_bytes(&[250]);
        frame(&mut v, 0.0, vec![]);
        assert!(v.moved_dirty && v.moved.is_empty());
        frame(
            &mut v,
            0.1,
            vec![egui::Event::Key {
                key: Key::ArrowRight,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        frame(&mut v, 0.2, vec![]);
        assert!(v.moved_dirty && v.moved.is_empty());
        frame(&mut v, 0.3, vec![]);
        v.wait_for_moved_scan();
        assert!(!v.moved_dirty && !v.moved.is_empty());
        for m in &v.moved {
            assert_eq!(
                v.data[m.from][m.source.clone()],
                v.data[m.to][m.target.clone()]
            );
        }
    }

    #[test]
    fn the_moved_block_setting_is_followed_when_it_changes() {
        let (_dir, mut v) = moved_view();
        let ctx = egui::Context::default();
        let mut cfg = Config {
            binary_moved_blocks: false,
            ..Config::default()
        };
        let colors = crate::ui::theme::colors(false);
        let frame = |v: &mut BinaryView, cfg: &Config, time| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| v.ui(ui, cfg, &colors));
                },
            );
            out.textures_delta.clear();
        };
        frame(&mut v, &cfg, 0.0);
        frame(&mut v, &cfg, 1.0);
        assert!(v.moved_job.is_none() && v.moved.is_empty());
        assert_eq!(v.moved_choice, None);
        cfg.binary_moved_blocks = true;
        frame(&mut v, &cfg, 2.0);
        frame(&mut v, &cfg, 3.0);
        v.wait_for_moved_scan();
        assert!(!v.moved.is_empty());
    }

    #[test]
    fn edits_keep_the_differences_of_a_full_compare_and_undo_to_the_same_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = ["a.bin", "b.bin"]
            .iter()
            .map(|n| dir.path().join(n))
            .collect();
        let base: Vec<u8> = (0..4096u32).map(|i| (i * 7 % 251) as u8).collect();
        std::fs::write(&paths[0], &base).unwrap();
        std::fs::write(&paths[1], &base[..4000]).unwrap();
        let mut v = BinaryView::load(paths).unwrap();
        v.pane = Some(1);
        let mut seed = 12345u64;
        let mut next = |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        let full = |v: &BinaryView| {
            let refs: Vec<&[u8]> = v.data.iter().map(|d| d.as_slice()).collect();
            binary::diff_ranges(&refs)
        };
        let mut history = Vec::new();
        for round in 0..400 {
            let (before, state) = (v.data[1].clone(), v.last_state);
            v.move_cursor(next(v.data[1].len() + 1));
            v.insert = next(4) == 0;
            v.ascii = false;
            let digit = |n: usize| char::from_digit(n as u32, 16).unwrap();
            match next(4) {
                0 => v.type_char(digit(next(16))),
                // a byte typed digit by digit, and bytes written on, are one step each
                1 => {
                    v.type_char(digit(next(16)));
                    v.type_char(digit(next(16)));
                }
                2 => {
                    v.write_bytes(&[next(256) as u8; 3]);
                    v.write_bytes(&[next(256) as u8; 2]);
                }
                _ => v.delete(next(2) == 0),
            }
            assert_eq!(v.diffs, full(&v), "round {round}");
            if v.last_state != state {
                history.push(before);
            }
        }
        let last = v.data[1].clone();
        let steps = v.undo.len();
        for k in 0..steps {
            v.undo();
            assert_eq!(v.data[1], history[history.len() - 1 - k], "undo {k}");
            assert_eq!(v.diffs, full(&v), "undo {k}");
        }
        for _ in 0..steps {
            v.redo();
        }
        assert_eq!(v.data[1], last);
        assert_eq!(v.diffs, full(&v));
    }

    #[test]
    fn undo_and_redo_remain_relative_to_the_latest_save() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = ["a.bin", "b.bin"]
            .iter()
            .map(|n| dir.path().join(n))
            .collect();
        std::fs::write(&paths[0], b"aaa").unwrap();
        std::fs::write(&paths[1], b"bbb").unwrap();
        let mut v = BinaryView::load(paths.clone()).unwrap();
        v.copy_all(true);
        v.save().unwrap();
        v.undo();
        assert!(v.is_modified());
        assert_eq!(v.data[1].as_slice(), b"bbb");
        v.redo();
        assert!(!v.is_modified());
        v.undo();
        v.save().unwrap();
        assert_eq!(std::fs::read(&paths[1]).unwrap(), b"bbb");
        v.redo();
        assert!(v.is_modified());
        v.read_only[1] = true;
        assert!(v.save().is_err());
        assert_eq!(std::fs::read(&paths[1]).unwrap(), b"bbb");
    }

    #[test]
    fn typing_digits_and_text_edits_the_chosen_side() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = ["a.bin", "b.bin"]
            .iter()
            .map(|n| dir.path().join(n))
            .collect();
        std::fs::write(&paths[0], [0x00, 0x11, 0x22]).unwrap();
        std::fs::write(&paths[1], [0x00, 0x11, 0x22]).unwrap();
        let mut v = BinaryView::load(paths.clone()).unwrap();
        v.type_char('a');
        assert!(!v.is_modified(), "no side is chosen before a click");

        v.pane = Some(1);
        v.move_cursor(1);
        for ch in "abc".chars() {
            v.type_char(ch);
        }
        assert_eq!(v.data[1].as_slice(), [0x00, 0xAB, 0xC2]);
        assert_eq!(v.cursor, Some(2), "half a byte typed keeps the cursor");
        for ch in "dxef".chars() {
            v.type_char(ch);
        }
        assert_eq!(
            v.data[1].as_slice(),
            [0x00, 0xAB, 0xCD, 0xEF],
            "typed past the end adds bytes"
        );
        assert_eq!(v.diffs, [Range { start: 1, end: 4 }]);
        v.undo();
        assert_eq!(
            v.data[1].as_slice(),
            [0x00, 0x11, 0x22],
            "one typing run is one undo step"
        );
        assert!(!v.is_modified());
        v.redo();

        v.insert = true;
        v.ascii = true;
        v.move_cursor(0);
        for ch in "OKé".chars() {
            v.type_char(ch);
        }
        assert_eq!(v.data[1].as_slice(), [b'O', b'K', 0x00, 0xAB, 0xCD, 0xEF]);
        v.delete(true);
        v.delete(false);
        assert_eq!(v.data[1].as_slice(), [b'O', 0xAB, 0xCD, 0xEF]);

        v.insert = false;
        v.ascii = false;
        v.move_cursor(1);
        v.paste("DE AD BE EF");
        assert_eq!(v.data[1].as_slice(), [b'O', 0xDE, 0xAD, 0xBE, 0xEF]);
        v.undo();
        assert_eq!(
            v.data[1].as_slice(),
            [b'O', 0xAB, 0xCD, 0xEF],
            "a paste is its own undo step"
        );

        v.paste("123");
        v.paste("hello");
        assert_eq!(v.data[1].as_slice(), [b'O', 0xAB, 0xCD, 0xEF]);
        assert_eq!(v.status, tr("msg.paste_not_hex"));

        v.move_cursor(1);
        v.type_char('1');
        v.type_char('2');
        v.move_cursor(3);
        v.move_cursor(2);
        v.type_char('3');
        v.type_char('4');
        assert_eq!(v.data[1].as_slice(), [b'O', 0x12, 0x34, 0xEF]);
        v.undo();
        assert_eq!(
            v.data[1].as_slice(),
            [b'O', 0x12, 0xCD, 0xEF],
            "typing after moving the cursor is a new undo step"
        );

        v.move_cursor(1);
        v.type_char('9');
        v.copy_all(false);
        assert_eq!(v.data[0], v.data[1]);
        v.type_char('8');
        assert_eq!(v.data[1][1], 0x82, "a copy ends a half-typed byte");
        v.undo();
        v.undo();
        assert_eq!(
            v.data[1].as_slice(),
            [b'O', 0x92, 0xCD, 0xEF],
            "undoing a change of one side leaves the other"
        );
        assert_eq!(v.data[0].as_slice(), [0x00, 0x11, 0x22]);
        assert!(!v.modified[0]);
        v.undo();
        assert_eq!(v.data[1].as_slice(), [b'O', 0x12, 0xCD, 0xEF]);

        v.read_only[0] = true;
        v.pane = Some(0);
        v.move_cursor(0);
        v.type_char('f');
        assert_eq!(v.data[0].as_slice(), [0x00, 0x11, 0x22]);
        assert_eq!(v.status, tr("msg.readonly"));
        v.save().unwrap();
        assert_eq!(std::fs::read(&paths[1]).unwrap(), [b'O', 0x12, 0xCD, 0xEF]);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), [0x00, 0x11, 0x22]);
    }

    /// 64 bytes both sides share, 32 that only the right side inserts, and 64 shifted by them.
    fn inserted_view() -> (tempfile::TempDir, BinaryView) {
        let (a, inserted, c): (Vec<u8>, Vec<u8>, Vec<u8>) =
            ((0..64).collect(), (200..232).collect(), (64..128).collect());
        view_of(&[a.clone(), c.clone()].concat(), &[a, inserted, c].concat())
    }

    #[test]
    fn aligned_rows_put_moved_blocks_side_by_side_with_blank_cells_opposite_the_rest() {
        let (_dir, mut v) = inserted_view();
        v.refresh_moved();
        v.align();
        assert!(
            v.runs.is_empty(),
            "compact rows keep each byte at its offset"
        );
        assert_eq!((v.position_of(0, 64), v.position_of(1, 96)), (64, 96));
        v.scroll = 6.0;

        v.layout = TextLayout::Aligned;
        v.align();
        assert_eq!(v.position_of(0, 64), 96);
        assert_eq!(v.position_of(1, 96), 96);
        assert_eq!(v.scroll, 8.0, "the bytes at the top stay there");
        assert_eq!(v.shown_len(), 160);
        assert_eq!(v.byte_at(0, 63), Some(63));
        assert_eq!(
            v.byte_at(0, 64),
            None,
            "a blank cell opposite the inserted bytes"
        );
        assert_eq!(v.byte_at(1, 64), Some(64));
        assert_eq!(
            v.offset_at(0, 70),
            64,
            "a blank cell stands for the byte after it"
        );
        assert_eq!(v.position_of(0, 128), 160, "just past the end");
        assert_eq!((v.side_of(10), v.side_of(150)), (0, 1));
        assert_eq!(
            v.position_of(v.side_of(150), 150),
            150,
            "without a chosen side, an offset only the right side has is shown on its rows"
        );
        let refs: Vec<&[u8]> = v.data.iter().map(|d| d.as_slice()).collect();
        assert!(!v.differs_at(&refs, 10));
        assert!(v.differs_at(&refs, 64));
        assert!(
            !v.differs_at(&refs, 100),
            "the moved bytes match side by side"
        );

        v.pane = Some(0);
        v.insert = true;
        v.move_cursor(0);
        v.write_bytes(&[0xa5]);
        assert!(v.moved.is_empty());
        v.align();
        assert!(
            !v.runs.is_empty(),
            "an edit keeps the rows until the next scan"
        );
        v.refresh_moved();
        v.align();
        assert_eq!(v.position_of(0, 65), v.position_of(1, 96));
        assert_eq!(v.position_of(0, 1), v.position_of(1, 0));

        v.copy_all(true);
        assert!(v.diffs.is_empty() && !v.anchors[0].is_empty());
        v.align();
        assert!(v.runs.is_empty(), "identical sides are never shifted apart");
        v.undo();
        v.refresh_moved();

        v.detect_moved = false;
        v.invalidate_moved();
        v.align();
        assert!(
            v.runs.is_empty(),
            "without moved blocks there is nothing to align"
        );
    }

    #[test]
    fn the_location_pane_marks_the_changed_bytes_that_no_moved_block_accounts_for() {
        let (_dir, mut v) = inserted_view();
        assert_eq!(v.diffs.len(), 1);
        assert_eq!(v.diffs[0], 64..160);
        assert_eq!(v.changed_bytes(0), [(0, 64..128)]);
        assert_eq!(v.changed_bytes(1), [(0, 64..160)]);
        v.refresh_moved();
        assert!(v.changed_bytes(0).is_empty(), "the left bytes all moved");
        assert_eq!(v.changed_bytes(1), [(0, 64..96)], "only the inserted bytes");

        let mut v = BinaryView::load(firmware_paths().into()).unwrap();
        v.refresh_moved();
        let changed: Vec<_> = (0..2).map(|p| v.changed_bytes(p)).collect();
        assert!(
            changed[0].iter().any(|(_, r)| r.contains(&0x20)),
            "the inserted A5"
        );
        for (p, ranges) in changed.iter().enumerate() {
            for (_, r) in ranges {
                assert!(r.clone().all(|off| !v.is_moved(p, off)));
                assert!(r
                    .clone()
                    .all(|off| binary::byte_differs(&[&v.data[0], &v.data[1]], off)));
            }
        }
        let total: usize = changed.iter().flatten().map(|(_, r)| r.len()).sum();
        assert!(
            total < 200,
            "a few edits, not the {} bytes after A5",
            v.data[0].len() - 0x20
        );
    }

    #[test]
    fn location_marks_merge_dense_changes_and_rebuild_only_the_current_difference() {
        let left = vec![0u8; 64 * 1024];
        let right: Vec<u8> = (0..left.len()).map(|i| (i & 1) as u8).collect();
        let (_dir, mut v) = view_of(&left, &right);
        assert_eq!(v.diffs.len(), left.len() / 2);
        let (moved, change, accent) = (Color32::GRAY, Color32::RED, Color32::BLUE);
        let rows = left.len() / 16;
        v.update_marks((v.generation, 16, rows / 400, moved, change, accent));
        assert!(v.marks.len() <= 2 * 400, "{} marks", v.marks.len());
        for p in 0..2 {
            let covered: Vec<_> = v.marks[..v.marks_base]
                .iter()
                .filter(|m| m.columns[p].is_some())
                .collect();
            assert_eq!(covered.first().unwrap().start, 0);
            let last = covered.last().unwrap();
            assert_eq!(last.start + last.len, rows, "side {p}");
        }
        let base = v.marks_base;
        v.select(5);
        v.update_marks((v.generation, 16, rows / 400, moved, change, accent));
        assert_eq!(v.marks_base, base);
        assert_eq!(v.marks.len(), base + 2);
        assert!(v.marks[base..]
            .iter()
            .all(|m| m.columns.contains(&Some(accent)) && m.start == 0));
    }

    #[test]
    fn length_changing_edits_keep_the_differences_of_a_full_comparison() {
        let mut v = BinaryView::load(firmware_paths().into()).unwrap();
        v.insert = true;
        for (p, at, insert) in [
            (0, 0x120, true),
            (1, 0x40, false),
            (0, 0xfe0, false),
            (1, 0, true),
        ] {
            v.pane = Some(p);
            v.move_cursor(at);
            if insert {
                v.write_bytes(&[0xa5, 0x5a]);
            } else {
                v.delete(false);
            }
            let refs: Vec<&[u8]> = v.data.iter().map(|d| d.as_slice()).collect();
            assert_eq!(v.diffs, binary::diff_ranges(&refs), "after {p} {at:#x}");
        }
        for _ in 0..4 {
            v.undo();
            let refs: Vec<&[u8]> = v.data.iter().map(|d| d.as_slice()).collect();
            assert_eq!(v.diffs, binary::diff_ranges(&refs));
        }
    }

    #[test]
    fn saving_keeps_a_half_typed_byte_and_writes_every_side_it_can() {
        let (_dir, mut v) = view_of(&[0; 4], &[0; 4]);
        v.pane = Some(0);
        v.move_cursor(0);
        v.type_char('4');
        v.save().unwrap();
        v.type_char('1');
        assert_eq!((v.data[0][0], v.cursor), (0x41, Some(1)));
        v.undo();
        assert_eq!(v.data[0][0], 0x40);
        assert!(!v.is_modified(), "back to the saved bytes");

        v.pane = Some(1);
        v.move_cursor(0);
        v.write_bytes(&[7]);
        v.pane = Some(0);
        v.move_cursor(3);
        v.write_bytes(&[9]);
        v.read_only[0] = true;
        assert!(v.save().is_err());
        assert_eq!(std::fs::read(&v.paths[1]).unwrap(), [7, 0, 0, 0]);
        assert_eq!(v.modified, [true, false]);
    }

    #[test]
    fn copy_all_toast_undoes_only_the_copy() {
        let (_dir, mut v) = view_of(&[1; 32], &[2; 32]);
        v.copy_all(true);
        v.undo_bulk_edit();
        assert_eq!(v.data[1].as_slice(), [2; 32]);

        v.copy_all(true);
        v.pane = Some(0);
        v.move_cursor(0);
        v.write_bytes(&[9]);
        v.undo_bulk_edit();
        assert_eq!(v.data[0][0], 9, "the later edit stays");
        assert_eq!(v.data[1].as_slice(), [1; 32]);
    }

    #[test]
    fn find_brings_the_side_with_the_hit_into_view() {
        let right = [vec![0; 300], b"NEEDLE".to_vec()].concat();
        let (_dir, mut v) = view_of(&[0; 40], &right);
        v.find.query = "\"NEEDLE\"".into();
        v.find_next(true);
        assert_eq!((v.pane, v.cursor), (None, Some(300)));
        assert_eq!(v.hit, Some((1, 300..306)));
        assert_eq!(v.scroll_side, Some(1));
        v.pane = Some(0);
        v.move_cursor(0);
        v.find_next(true);
        assert_eq!((v.pane, v.cursor), (Some(1), Some(300)));
    }

    #[test]
    fn aligned_rows_put_only_blocks_in_the_same_order_side_by_side() {
        let (_dir, mut v) = moved_view();
        v.refresh_moved();
        v.layout = TextLayout::Aligned;
        v.align();
        assert_eq!(v.moved.len(), 2);
        assert_eq!(v.anchors[0].len(), 1, "the two blocks cross");
        let (s, t) = v.anchors[0][0].clone();
        for (left, right) in s.zip(t) {
            assert_eq!(v.position_of(0, left), v.position_of(1, right));
        }
        assert_eq!(v.position_of(0, 0), v.position_of(1, 0));
        for p in 0..2 {
            let shown: Vec<usize> = (0..v.shown_len()).filter_map(|d| v.byte_at(p, d)).collect();
            assert_eq!(shown, (0..v.data[p].len()).collect::<Vec<_>>(), "side {p}");
        }
    }

    #[test]
    fn aligned_rows_line_up_three_sides_with_the_middle_one() {
        let dir = tempfile::tempdir().unwrap();
        let (a, i, j, c): (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) = (
            (0..64).collect(),
            (200..232).collect(),
            (232..248).collect(),
            (64..128).collect(),
        );
        let sides = [
            [a.clone(), c.clone()].concat(),
            [a.clone(), i.clone(), c.clone()].concat(),
            [a, j, i, c].concat(),
        ];
        let paths: Vec<_> = (0..3)
            .map(|p| dir.path().join(format!("{p}.bin")))
            .collect();
        for (path, bytes) in paths.iter().zip(&sides) {
            std::fs::write(path, bytes).unwrap();
        }
        let mut v = BinaryView::load(paths).unwrap();
        v.refresh_moved();
        v.layout = TextLayout::Aligned;
        v.align();
        assert!(!v.runs.is_empty());
        for k in 0..64 {
            let at = v.position_of(1, 96 + k);
            assert_eq!(v.position_of(0, 64 + k), at, "C on the left");
            assert_eq!(v.position_of(2, 112 + k), at, "C on the right");
        }
        for k in 0..32 {
            assert_eq!(v.position_of(1, 64 + k), v.position_of(2, 80 + k), "I");
            assert_eq!(v.byte_at(0, v.position_of(1, 64 + k)), None);
        }
        for k in 0..16 {
            let at = v.position_of(2, 64 + k);
            assert_eq!((v.byte_at(0, at), v.byte_at(1, at)), (None, None), "J");
        }
        for p in 0..3 {
            let shown: Vec<usize> = (0..v.shown_len()).filter_map(|d| v.byte_at(p, d)).collect();
            assert_eq!(shown, (0..v.data[p].len()).collect::<Vec<_>>(), "side {p}");
        }
    }

    #[test]
    fn a_mergetool_save_of_the_untouched_base_is_not_finalized() {
        let dir = tempfile::tempdir().unwrap();
        let paths = vec![
            dir.path().join("left.bin"),
            dir.path().join("base.bin"),
            dir.path().join("right.bin"),
        ];
        std::fs::write(&paths[0], [1u8, 1]).unwrap();
        std::fs::write(&paths[1], [0u8, 0]).unwrap();
        std::fs::write(&paths[2], [2u8, 2]).unwrap();
        let out = dir.path().join("merged.bin");
        let mut v = BinaryView::load(paths.clone()).unwrap();
        v.merge_sources = Some(crate::core::merge_session::Sources::capture(
            paths.iter().map(|p| p.as_path()),
        ));
        v.opened_result = Some(v.data[1].as_ref().clone());
        v.paths[1] = out.clone();
        v.modified[1] = true;
        v.merge_output = true;
        v.output_pending = true;
        v.save().unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), [0, 0]);
        assert!(
            !crate::core::merge_session::is_finalized(&out),
            "saving the base unchanged must leave the merge unresolved"
        );
        v.copy_all(true);
        v.save().unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), [1, 1]);
        assert!(crate::core::merge_session::is_finalized(&out));
    }

    fn mergetool_binary() -> (
        tempfile::TempDir,
        BinaryView,
        Vec<std::path::PathBuf>,
        std::path::PathBuf,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = vec![
            dir.path().join("left.bin"),
            dir.path().join("base.bin"),
            dir.path().join("right.bin"),
        ];
        std::fs::write(&paths[0], [1u8, 1]).unwrap();
        std::fs::write(&paths[1], [0u8, 0]).unwrap();
        std::fs::write(&paths[2], [2u8, 2]).unwrap();
        let out = dir.path().join("merged.bin");
        let mut v = BinaryView::load(paths.clone()).unwrap();
        v.merge_sources = Some(crate::core::merge_session::Sources::capture(
            paths.iter().map(|p| p.as_path()),
        ));
        v.opened_result = Some(v.data[1].as_ref().clone());
        v.paths[1] = out.clone();
        v.modified[1] = true;
        v.merge_output = true;
        v.output_pending = true;
        (dir, v, paths, out)
    }

    /// A result that could not be written where it was to go is asked for again.
    #[test]
    fn a_result_that_could_not_be_saved_is_asked_for_again() {
        let (dir, mut v, paths, out) = mergetool_binary();
        v.paths[1] = paths[1].clone();
        v.merge_output = false;
        v.output_pending = false;
        v.ask_result = true;
        v.copy_all(true);
        let before = std::fs::read(&paths[1]).unwrap();
        crate::ui::file_dialog::answer_save(&dir.path().join("no-folder/x.bin"));
        assert!(v.save().is_err());
        assert!(v.result_unsaved() && v.paths[1] == paths[1]);
        crate::ui::file_dialog::answer_save(&out);
        v.save().unwrap();
        assert!(!v.result_unsaved() && v.paths[1] == out);
        assert_eq!(std::fs::read(&out).unwrap(), *v.data[1]);
        assert_eq!(std::fs::read(&paths[1]).unwrap(), before);
    }

    #[test]
    fn a_mergetool_save_after_an_edited_input_can_still_finalize() {
        let (_dir, mut v, paths, out) = mergetool_binary();
        v.data[0] = std::sync::Arc::new(vec![1, 9]);
        v.modified[0] = true;
        v.save().unwrap();
        assert_eq!(std::fs::read(&paths[0]).unwrap(), [1, 9]);
        v.copy_all(true);
        v.save().unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), [1, 9]);
        assert!(
            crate::core::merge_session::is_finalized(&out),
            "saving an edited input must not block a later result save"
        );

        let (_dir, mut v, _paths, out) = mergetool_binary();
        v.copy_all(true);
        v.data[0] = std::sync::Arc::new(vec![1, 9]);
        v.modified[0] = true;
        v.save().unwrap();
        assert!(
            crate::core::merge_session::is_finalized(&out),
            "saving an edited input together with the result must finalize"
        );

        let (_dir, mut v, paths, out) = mergetool_binary();
        v.copy_all(true);
        v.data[2] = std::sync::Arc::new(vec![2, 9]);
        v.modified[2] = true;
        v.save().unwrap();
        assert_eq!(std::fs::read(&paths[2]).unwrap(), [2, 9]);
        assert!(
            crate::core::merge_session::is_finalized(&out),
            "saving the right input together with the result must finalize"
        );
    }

    #[test]
    fn undoing_a_mergetool_edit_still_leaves_the_unwritten_output() {
        let (_dir, mut v, _paths, out) = mergetool_binary();
        v.output_pending = true;
        v.copy_all(true);
        v.undo();
        assert!(v.is_modified(), "the output file has not been written yet");
        v.save().unwrap();
        assert!(out.is_file(), "save must still write the mergetool output");
        assert!(!v.is_modified());
    }

    #[test]
    fn a_mergetool_save_over_the_captured_base_can_finalize() {
        let dir = tempfile::tempdir().unwrap();
        let paths = vec![
            dir.path().join("left.bin"),
            dir.path().join("base.bin"),
            dir.path().join("right.bin"),
        ];
        std::fs::write(&paths[0], [1u8, 1]).unwrap();
        std::fs::write(&paths[1], [0u8, 0]).unwrap();
        std::fs::write(&paths[2], [2u8, 2]).unwrap();
        let mut v = BinaryView::load(paths.clone()).unwrap();
        v.merge_sources = Some(crate::core::merge_session::Sources::capture(
            paths.iter().map(|p| p.as_path()),
        ));
        v.merge_output = true;
        v.opened_result = Some(v.data[1].as_ref().clone());
        v.copy_all(true);
        v.save().unwrap();
        assert_eq!(std::fs::read(&paths[1]).unwrap(), [1, 1]);
        assert!(
            crate::core::merge_session::is_finalized(&paths[1]),
            "writing the result over the captured base is the merge, not a foreign change"
        );
    }

    #[test]
    fn reverting_a_mergetool_result_to_the_base_is_not_finalized() {
        let (_dir, mut v, paths, out) = mergetool_binary();
        v.copy_all(true);
        v.data[1] = std::sync::Arc::new(std::fs::read(&paths[1]).unwrap());
        v.modified[1] = true;
        v.save().unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), [0, 0]);
        assert!(
            !crate::core::merge_session::is_finalized(&out),
            "saving the base bytes again must leave the merge unresolved"
        );
    }

    #[test]
    fn a_later_save_does_not_finalize_a_replaced_result() {
        let (_dir, mut v, _paths, out) = mergetool_binary();
        v.copy_all(true);
        v.save().unwrap();
        assert!(crate::core::merge_session::is_finalized(&out));
        std::fs::write(&out, [9u8, 9]).unwrap();
        assert!(!crate::core::merge_session::is_finalized(&out));
        v.save().unwrap();
        assert!(
            !crate::core::merge_session::is_finalized(&out),
            "a save that did not rewrite the result must not finalize replaced bytes"
        );
    }

    #[test]
    fn a_retry_save_after_an_input_write_fails_still_finalizes() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        let paths = vec![
            dir.path().join("left.bin"),
            dir.path().join("base.bin"),
            blocked.join("right.bin"),
        ];
        std::fs::write(&paths[0], [1u8, 1]).unwrap();
        std::fs::write(&paths[1], [0u8, 0]).unwrap();
        std::fs::write(&paths[2], [2u8, 2]).unwrap();
        let out = dir.path().join("merged.bin");
        let mut v = BinaryView::load(paths.clone()).unwrap();
        v.merge_sources = Some(crate::core::merge_session::Sources::capture(
            paths.iter().map(|p| p.as_path()),
        ));
        v.opened_result = Some(v.data[1].as_ref().clone());
        v.paths[1] = out.clone();
        v.modified[1] = true;
        v.merge_output = true;
        v.output_pending = true;
        v.copy_all(true);
        v.data[2] = std::sync::Arc::new(vec![2, 9]);
        v.modified[2] = true;
        // Unix refuses a new file in a read-only folder. Windows ignores a folder's read-only
        // flag, and a save there makes a read-only file writable to replace it, so on Windows
        // the file is held open, shared with no one, while the save is tried.
        #[cfg(unix)]
        {
            let mut frozen = std::fs::metadata(&blocked).unwrap().permissions();
            frozen.set_readonly(true);
            std::fs::set_permissions(&blocked, frozen).unwrap();
        }
        #[cfg(windows)]
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&paths[2])
                .unwrap()
        };
        assert!(v.save().is_err(), "the right input could not be written");
        assert_eq!(std::fs::read(&out).unwrap(), [1, 1]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut thawed = std::fs::metadata(&blocked).unwrap().permissions();
            thawed.set_mode(0o755);
            std::fs::set_permissions(&blocked, thawed).unwrap();
        }
        #[cfg(windows)]
        drop(held);
        v.save().unwrap();
        assert_eq!(std::fs::read(&paths[2]).unwrap(), [2, 9]);
        assert!(
            crate::core::merge_session::is_finalized(&out),
            "saving the remaining input must still finalize the result already written"
        );
    }

    #[test]
    fn a_mergetool_save_stays_a_draft_when_another_input_changed() {
        let (_dir, mut v, paths, out) = mergetool_binary();
        v.copy_all(true);
        std::fs::write(&paths[2], [3u8, 3]).unwrap();
        v.save().unwrap();
        assert!(
            !crate::core::merge_session::is_finalized(&out),
            "an input changed outside the save must leave the merge unresolved"
        );
    }

    #[test]
    fn aligned_rows_line_up_every_run_of_the_firmware_sample() {
        let mut v = BinaryView::load(firmware_paths().into()).unwrap();
        v.refresh_moved();
        v.layout = TextLayout::Aligned;
        v.align();
        for (right_range, shift) in &FIRMWARE_RUNS {
            for right in right_range.clone() {
                let left = right.checked_add_signed(*shift).unwrap();
                assert_eq!(
                    v.position_of(0, left),
                    v.position_of(1, right),
                    "right {right:#x}"
                );
            }
        }
    }
}
