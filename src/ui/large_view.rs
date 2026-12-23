//! The view of two files that are too large to hold: it shows what is on the screen, read from
//! the files as it is needed, and compares them on another thread. It never writes to them.
mod outline;

use crate::config::Config;
use crate::core::cancel;
use crate::core::diff::DiffOptions;
use crate::core::large_file::binary::{self, BinaryDiff, Moves, Pattern};
use crate::core::large_file::report::{self, Report};
use crate::core::large_file::source::{Changed, Source};
use crate::core::large_file::text::{self, TextDiff};
use crate::core::large_file::{cache, Phase, Progress, Turn};
use crate::core::report::{fmt_size, side_name};
use crate::core::rules::{self, RuleSet};
use crate::core::text::TextEncoding;
use crate::i18n::{tr, trf};
use crate::ui::commands::Cmd;
use crate::ui::file_dialog::Ask;
use crate::ui::text_view::{find_regex, FindState};
use crate::ui::theme::Colors;
use crate::ui::widgets::{self, Icon, Mark, Outcome};
use anyhow::Result;
use egui::text::LayoutJob;
use egui::{pos2, vec2, Color32, FontId, Key, Rect, Sense, Stroke, TextFormat, Ui};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

/// Bytes shown of a line; the rest is told by an ellipsis.
const LINE_SHOWN: usize = 4096;
/// Marks of the location pane, at most.
const MARKS: u64 = 2000;
/// Lines around a difference, and bytes of each side, that a part opened on its own has.
const PART_CONTEXT: u64 = 100;
const PART_BYTES: u64 = 16 << 20;
/// How often the files are looked at for changes while the view is drawn.
const FRESH_EVERY: f64 = 1.0;

/// Work on another thread, which stops when this is dropped.
struct Job<T> {
    rx: Receiver<Option<Result<T>>>,
    stop: Arc<AtomicBool>,
    progress: Arc<Progress>,
}

impl<T: Send + 'static> Job<T> {
    fn start(work: impl FnOnce(&Progress) -> Result<T> + Send + 'static) -> Job<T> {
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Progress::default());
        let (flag, told) = (stop.clone(), progress.clone());
        std::thread::spawn(move || {
            let _ = tx.send(cancel::run(flag, || work(&told)));
        });
        Job { rx, stop, progress }
    }

    /// What came of it, once it has ended: `None` in it when it was stopped.
    fn poll(&self) -> Option<Option<Result<T>>> {
        match self.rx.try_recv() {
            Ok(got) => Some(got),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Some(Err(anyhow::anyhow!("{}", tr("large.err_ended")))))
            }
        }
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

enum Found {
    Text(Arc<TextDiff>),
    Binary(Arc<BinaryDiff>),
}

enum State {
    Running(Job<Found>),
    Ready(Found),
    /// Canceled by the user.
    Stopped,
    /// A file is no longer the one that was compared.
    Changed(String),
    Failed(String),
}

/// Where to go among the differences.
#[derive(Clone, Copy)]
enum Step {
    Next,
    Previous,
    First,
    Last,
}

/// What a job beside the comparison gives.
enum Done {
    /// A line or a byte of a side.
    Hit(usize, Option<u64>),
}

/// A part of the files to be opened in a tab of its own, under all compare options.
pub struct Part {
    pub paths: Vec<PathBuf>,
    pub descriptions: Vec<String>,
    pub temp: tempfile::TempDir,
}

/// The fields of the dialog that writes a range of bytes to a file.
struct RangeDialog {
    side: usize,
    offset: String,
    length: String,
}

/// The rows last read for the screen.
#[derive(Default)]
struct Shown {
    rows: Range<u64>,
    lines: Vec<ShownRow>,
}

#[derive(Default)]
struct ShownRow {
    numbers: [Option<u64>; 2],
    hunk: Option<usize>,
    text: [String; 2],
    inline: [Vec<Range<usize>>; 2],
}

pub struct LargeView {
    pub paths: Vec<PathBuf>,
    is_binary: bool,
    /// The compare rules file of this comparison (a name or path, "" = none); `None` follows
    /// the options.
    pub rules: Option<String>,
    rule_set: Option<RuleSet>,
    /// The sides that may not be edited once the files are opened as a whole.
    pub read_only: Vec<bool>,
    options: DiffOptions,
    sources: Arc<[Source; 2]>,
    state: State,
    /// The number of the result, which no other has: what was told of another is not of this.
    result: u64,
    /// The step to take once the comparison has ended.
    land: Option<Step>,
    moves_job: Option<Job<Moves>>,
    moves: Option<Moves>,
    /// The places of `moves` in the order of the left side.
    moves_left: Vec<usize>,
    moves_wanted: bool,
    /// How much further on the right side is shown, to have a moved block beside itself.
    shift: i64,
    /// A search.
    task: Option<Job<Done>>,
    /// A patch or a range of bytes being written, and where to. Only the user stops it: neither
    /// a search nor another comparison does.
    writing: Option<(Job<()>, PathBuf)>,
    /// The first row shown, and the part of it that is scrolled away.
    top: f64,
    hscroll: f32,
    visible: f64,
    pub cur: Option<usize>,
    /// The side clicked last, which searches and commands are about.
    pane: usize,
    /// A line, or a byte, of that side.
    cursor: Option<u64>,
    /// What was chosen in the Outline, with the cursor it left.
    chosen: Option<(crate::core::outline::Place, u64)>,
    hit: Option<(usize, Range<u64>)>,
    shown: Shown,
    marks: Vec<Mark>,
    marks_of: (u64, Option<usize>),
    bpl: u64,
    checked: f64,
    pub find: FindState,
    pub goto: Option<String>,
    range: Option<RangeDialog>,
    pub status: String,
    /// Set when difference navigation ran past the last (true) or first (false) difference.
    pub step_file: Option<bool>,
    pub open_part: Option<Part>,
    /// The files are to be opened as a whole, to be edited.
    pub open_whole: bool,
    pub preview: bool,
    id: egui::Id,
}

/// The compare options, with the rules of one comparison where it has its own.
fn with_rules(cfg: &Config, own: &Option<String>, set: Option<&RuleSet>) -> DiffOptions {
    let options = cfg.comparison_options();
    match own {
        Some(_) => rules::options_with(&options, set),
        None => options,
    }
}

impl LargeView {
    pub fn open(
        paths: Vec<PathBuf>,
        is_binary: bool,
        rules: Option<String>,
        cfg: &Config,
    ) -> Result<LargeView> {
        let rule_set = rules.as_deref().and_then(rules::find);
        let options = with_rules(cfg, &rules, rule_set.as_ref());
        let sources = open_both(&paths)?;
        let mut view = LargeView {
            id: egui::Id::unique(("large_view", &paths)),
            state: State::Running(compare(&sources, is_binary, &options)),
            result: 0,
            land: None,
            paths,
            is_binary,
            rules,
            rule_set,
            read_only: Vec::new(),
            options,
            sources,
            moves_job: None,
            moves: None,
            moves_left: Vec::new(),
            moves_wanted: cfg.binary_moved_blocks,
            shift: 0,
            task: None,
            writing: None,
            top: 0.0,
            hscroll: 0.0,
            visible: 1.0,
            cur: None,
            pane: 0,
            cursor: None,
            chosen: None,
            hit: None,
            shown: Shown::default(),
            marks: Vec::new(),
            marks_of: (0, None),
            bpl: 16,
            checked: 0.0,
            find: FindState::default(),
            goto: None,
            range: None,
            status: String::new(),
            step_file: None,
            open_part: None,
            open_whole: false,
            preview: false,
        };
        view.bpl = cfg.binary_bytes_per_line.clamp(4, 64) as u64;
        Ok(view)
    }

    pub fn is_binary(&self) -> bool {
        self.is_binary
    }

    pub fn title(&self) -> String {
        let name = |p: &PathBuf| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string())
        };
        let (a, b) = (name(&self.paths[0]), name(&self.paths[1]));
        if a == b {
            a
        } else {
            format!("{a} ↔ {b}")
        }
    }

    /// Compares the files again as they are now.
    pub fn refresh(&mut self) {
        self.moves_job = None;
        self.task = None;
        self.moves = None;
        self.moves_left.clear();
        self.shift = 0;
        self.cur = None;
        self.land = None;
        self.cursor = None;
        self.chosen = None;
        self.hit = None;
        self.shown = Shown::default();
        self.marks.clear();
        self.marks_of = (0, None);
        self.status.clear();
        self.state = match open_both(&self.paths) {
            Ok(sources) => {
                self.sources = sources;
                let job = compare(&self.sources, self.is_binary, &self.options);
                State::Running(job)
            }
            Err(e) => State::Failed(format!("{e:#}")),
        };
    }

    /// Uses the compare rules file `rules` ("" = none); the next frame compares with it.
    pub fn set_rules(&mut self, rules: String) {
        self.rules = Some(rules);
        self.reload_rules();
    }

    /// Reads the compare rules file again.
    pub fn reload_rules(&mut self) {
        self.rule_set = self.rules.as_deref().and_then(rules::find);
    }

    /// Takes on the compare options, and compares again if they matter to the result.
    pub fn set_options(&mut self, options: &DiffOptions) {
        if *options == self.options {
            return;
        }
        self.options = options.clone();
        if !self.is_binary {
            self.refresh();
        }
    }

    fn text(&self) -> Option<&TextDiff> {
        match &self.state {
            State::Ready(Found::Text(diff)) => Some(diff),
            _ => None,
        }
    }

    fn binary(&self) -> Option<&BinaryDiff> {
        match &self.state {
            State::Ready(Found::Binary(diff)) => Some(diff),
            _ => None,
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Running(_))
            || self.moves_job.is_some()
            || self.task.is_some()
            || self.writing.is_some()
    }

    /// Stops the comparison, or else what else is running.
    pub fn cancel(&mut self) {
        if matches!(self.state, State::Running(_)) {
            self.state = State::Stopped;
        } else if self.task.take().is_none() {
            match self.stop_writing() {
                Some(told) => self.status = told,
                None => self.moves_job = None,
            }
        }
    }

    /// Stops what is being written, and says what no longer is. A file that was there before is
    /// left as it was.
    pub fn stop_writing(&mut self) -> Option<String> {
        let (_, to) = self.writing.take()?;
        let file = to.display().to_string();
        Some(trf("large.not_written", &[("file", file)]))
    }

    /// That a file is still being written, and which.
    pub fn still_writing(&self) -> Option<String> {
        let (_, to) = self.writing.as_ref()?;
        let file = to.display().to_string();
        Some(trf("large.still_writing", &[("file", file)]))
    }

    /// Whether nothing is being written, which has to end before something else is.
    fn may_start_writing(&mut self) -> bool {
        if let Some(told) = self.still_writing() {
            self.status = told;
        }
        self.writing.is_none()
    }

    /// Writes `to` for as long as the sender that is returned is kept.
    #[cfg(test)]
    pub fn write_slowly(&mut self, to: PathBuf) -> std::sync::mpsc::Sender<()> {
        let (go, wait) = std::sync::mpsc::channel();
        let job = Job::start(move |_| wait.recv().map_err(Into::into));
        self.writing = Some((job, to));
        go
    }

    /// Compares again, for as long as the sender that is returned is kept and not used.
    #[cfg(test)]
    pub fn compare_slowly(&mut self) -> std::sync::mpsc::Sender<()> {
        let (go, wait) = std::sync::mpsc::channel();
        let (sources, is_binary) = (self.sources.clone(), self.is_binary);
        let options = self.options.clone();
        self.state = State::Running(Job::start(move |progress| {
            wait.recv()?;
            find_differences(&sources, is_binary, &options, progress)
        }));
        go
    }

    pub fn outcome(&self) -> Option<Outcome> {
        Some(match &self.state {
            State::Running(_) => Outcome::Busy,
            State::Ready(Found::Text(d)) if d.identical() => Outcome::Identical,
            State::Ready(Found::Binary(d)) if d.identical() => Outcome::Identical,
            State::Ready(_) => Outcome::Different,
            State::Failed(_) => Outcome::Error,
            State::Stopped | State::Changed(_) => return None,
        })
    }

    /// Whether the differences are all known, for the files as they are.
    pub fn is_ready(&self) -> bool {
        matches!(self.state, State::Ready(_))
    }

    /// The differences that count.
    fn count(&self) -> usize {
        self.text().map_or_else(
            || self.binary().map_or(0, |d| d.runs.len()),
            TextDiff::significant,
        )
    }

    fn state_text(&self) -> String {
        match &self.state {
            State::Running(job) => progress_text(&job.progress),
            State::Ready(_) if self.outcome() == Some(Outcome::Identical) => {
                let key = match self.is_binary {
                    true => "msg.binary_identical",
                    false => "msg.identical",
                };
                tr(key).into()
            }
            State::Ready(_) => match self.position() {
                Some(n) => trf(
                    "msg.diff_of",
                    &[("n", n.to_string()), ("total", self.count().to_string())],
                ),
                None => trf("msg.diff_count", &[("total", self.count().to_string())]),
            },
            State::Stopped => tr("large.stopped").into(),
            State::Changed(_) => tr("large.changed").into(),
            State::Failed(e) => e.clone(),
        }
    }

    pub fn status_line(&self) -> String {
        let mut parts = vec![self.state_text()];
        if self.is_ready() && !self.exact() {
            parts.push(tr("large.coarse").into());
        }
        let sizes = [0, 1].map(|s| fmt_size(Some(self.sources[s].len())));
        parts.push(format!("{}: {}", tr("col.size"), sizes.join(" / ")));
        if let Some(at) = self.cursor {
            parts.push(match self.is_binary {
                true => format!("{} 0x{at:08X} ({at})", tr("label.offset")),
                false => format!("{} {}", tr("label.line"), at + 1),
            });
        }
        if let Some(job) = &self.moves_job {
            let told = progress_text(&job.progress);
            parts.push(format!("{}: {told}", tr("binary.moved_blocks")));
        }
        if let Some(job) = &self.task {
            parts.push(progress_text(&job.progress));
        }
        if let Some((job, to)) = &self.writing {
            let name = to.file_name().unwrap_or_default().to_string_lossy();
            parts.push(format!("{name}: {}", progress_text(&job.progress)));
        }
        parts.push(self.status.clone());
        parts.retain(|p| !p.is_empty());
        parts.join("  |  ")
    }

    fn exact(&self) -> bool {
        self.text().is_none_or(|d| d.exact) && self.binary().is_none_or(|d| d.exact)
    }

    /// The number of the current difference among those that count, from 1.
    fn position(&self) -> Option<usize> {
        let cur = self.cur?;
        match self.text() {
            Some(d) => Some(1 + d.hunks[..cur].iter().filter(|h| !h.ignored).count()),
            None => Some(cur + 1),
        }
    }

    // ---------- navigation ----------

    fn rows(&self) -> u64 {
        match self.text() {
            Some(d) => d.rows,
            None if self.is_binary => self.longest().div_ceil(self.bpl),
            None => 0,
        }
    }

    fn longest(&self) -> u64 {
        self.sources[0].len().max(self.sources[1].len())
    }

    fn select(&mut self, at: usize) {
        self.chosen = None;
        // The next search goes on from here.
        self.hit = None;
        self.cur = Some(at);
        let place = self
            .text()
            .map(|d| (d.row_of(at), &d.hunks[at]))
            .map(|(row, h)| {
                // The side that has lines here, the one clicked last if both have.
                let ranges = [&h.left, &h.right];
                let side = match ranges[self.pane].is_empty() {
                    true => 1 - self.pane,
                    false => self.pane,
                };
                (row, side, ranges[side].start)
            });
        let run = self.binary().map(|d| d.runs[at].start);
        if let Some((row, side, line)) = place {
            (self.pane, self.cursor) = (side, Some(line));
            self.bring(row);
        } else if let Some(at) = run {
            self.shift = 0;
            if at >= self.sources[self.pane].len() {
                self.pane = 1 - self.pane;
            }
            self.cursor = Some(at);
            self.bring(at / self.bpl);
        }
    }

    /// Scrolls to a row unless it is well in sight.
    fn bring(&mut self, row: u64) {
        let row = row as f64;
        if row < self.top || row > self.top + self.visible - 2.0 {
            self.top = row - (self.visible / 3.0).floor();
        }
    }

    /// The difference that counts next to number `from`, or at it with `here`.
    fn seek(&self, from: usize, forward: bool, here: bool) -> Option<usize> {
        let counts = |i: &usize| self.text().is_none_or(|d| !d.hunks[*i].ignored);
        let all = match (self.text(), self.binary()) {
            (Some(d), _) => d.hunks.len(),
            (_, Some(d)) => d.runs.len(),
            _ => 0,
        };
        if forward {
            (from + usize::from(!here)..all).find(counts)
        } else {
            (0..all.min(from + usize::from(here))).rev().find(counts)
        }
    }

    /// While the files are compared there is nothing to step to yet, nor are they without
    /// differences: the step is taken once that is known.
    fn waits(&mut self, step: Step) -> bool {
        let running = matches!(self.state, State::Running(_));
        if running {
            self.land = Some(step);
        }
        running
    }

    /// The number of the difference that the cursor is in, or none between those before and
    /// after it. Without a cursor, the difference gone to last.
    fn around(&self) -> Option<Range<usize>> {
        let Some(at) = self.cursor else {
            return self.cur.map(|cur| cur..cur + 1);
        };
        if let Some(diff) = self.text() {
            let row = diff.row_of_line(self.pane, at);
            let before = diff.hunk_before(row).map_or(0, |hunk| hunk + 1);
            let inside = diff.row(row).1.is_some();
            return Some(before - usize::from(inside)..before);
        }
        let diff = self.binary()?;
        let next = diff.run_at(at);
        let inside = diff.runs.get(next).is_some_and(|run| run.contains(&at));
        Some(next..next + usize::from(inside))
    }

    /// Whether there is a next difference, or may be one.
    pub fn next_diff(&mut self) -> bool {
        if self.waits(Step::Next) {
            return true;
        }
        let next = self.seek(self.around().map_or(0, |here| here.end), true, true);
        next.inspect(|at| self.select(*at)).is_some()
    }

    /// Whether there is a previous difference, or may be one.
    pub fn prev_diff(&mut self) -> bool {
        if self.waits(Step::Previous) {
            return true;
        }
        let from = self.around().map_or(usize::MAX, |here| here.start);
        let next = self.seek(from, false, false);
        next.inspect(|at| self.select(*at)).is_some()
    }

    pub fn first_diff(&mut self) {
        if self.waits(Step::First) {
            return;
        }
        if let Some(at) = self.seek(0, true, true) {
            self.select(at);
        }
    }

    pub fn last_diff(&mut self) {
        if self.waits(Step::Last) {
            return;
        }
        if let Some(at) = self.seek(usize::MAX - 1, false, true) {
            self.select(at);
        }
    }

    /// Shows a line, or a byte, of the side clicked last.
    pub fn go_to(&mut self, at: u64) {
        self.chosen = None;
        self.hit = None;
        let row = match self.text() {
            Some(d) => {
                let line = at.min(d.index[self.pane].lines.saturating_sub(1));
                self.cursor = Some(line);
                self.text().map_or(0, |d| d.row_of_line(self.pane, line))
            }
            None => {
                let at = at.min(self.sources[self.pane].len().saturating_sub(1));
                self.cursor = Some(at);
                self.row_of_byte(self.pane, at)
            }
        };
        self.bring(row);
    }

    fn row_of_byte(&self, side: usize, at: u64) -> u64 {
        let shift = if side == 1 { self.shift } else { 0 };
        (at as i64 - shift).max(0) as u64 / self.bpl
    }

    /// The byte shown at a place of a row, which may be before or behind the file.
    fn byte_at(&self, side: usize, place: u64) -> Option<u64> {
        let shift = if side == 1 { self.shift } else { 0 };
        let at = place.checked_add_signed(shift)?;
        (at < self.sources[side].len()).then_some(at)
    }

    // ---------- moved blocks ----------

    fn find_moves(&mut self) {
        let diff = match &self.state {
            State::Ready(Found::Binary(diff)) if !diff.identical() => diff.clone(),
            _ => return,
        };
        let sources = self.sources.clone();
        self.moves_job = Some(Job::start(move |progress| {
            let _turn = Turn::wait();
            binary::moved([&sources[0], &sources[1]], &diff, progress)
        }));
    }

    fn moved_at(&self, side: usize, at: u64) -> Option<usize> {
        let blocks = &self.moves.as_ref()?.blocks;
        if side == 1 {
            let n = blocks.partition_point(|m| m.right.end <= at);
            return blocks.get(n)?.right.contains(&at).then_some(n);
        }
        // They may overlap a little on this side, so the one before is looked at too.
        let n = self
            .moves_left
            .partition_point(|i| blocks[*i].left.start <= at);
        self.moves_left[n.saturating_sub(2)..n]
            .iter()
            .copied()
            .find(|i| blocks[*i].left.contains(&at))
    }

    /// The other side, and the place there of the byte at the cursor, if it is in a moved block.
    fn partner(&self) -> Option<(usize, u64)> {
        let at = self.cursor?;
        let m = &self.moves.as_ref()?.blocks[self.moved_at(self.pane, at)?];
        let ends = [m.left.start, m.right.start];
        Some((1 - self.pane, at - ends[self.pane] + ends[1 - self.pane]))
    }

    /// Goes to the same bytes on the other side, with both places side by side.
    pub fn go_to_partner(&mut self) {
        let (Some((side, to)), Some(at)) = (self.partner(), self.cursor) else {
            return;
        };
        let places = if side == 1 { [at, to] } else { [to, at] };
        self.chosen = None;
        self.shift = places[1] as i64 - places[0] as i64;
        (self.pane, self.cursor) = (side, Some(to));
        self.bring(places[0] / self.bpl);
    }

    // ---------- search ----------

    pub fn open_find(&mut self) {
        self.find.open = true;
        self.find.focus = true;
    }

    pub fn find_next(&mut self, forward: bool) {
        if self.find.query.is_empty() {
            self.open_find();
            return;
        }
        let side = self.pane;
        let sources = self.sources.clone();
        let from = match &self.hit {
            Some((at, range)) if *at == side => Some(range.start),
            _ => self.cursor,
        };
        // On from the place found last, not at it.
        let from = from.map_or(0, |at| at + u64::from(forward));
        self.status.clear();
        if self.is_binary {
            let Some(pattern) = Pattern::parse(&self.find.query) else {
                self.status = trf("msg.not_found", &[("text", self.find.query.clone())]);
                return;
            };
            self.task = Some(Job::start(move |progress| {
                let look = |from| binary::find(&sources[side], &pattern, from, forward, progress);
                let end = if forward { 0 } else { sources[side].len() };
                let found = look(from)?.map_or_else(|| look(end), |at| Ok(Some(at)))?;
                Ok(Done::Hit(side, found))
            }));
            return;
        }
        let f = &self.find;
        let needle = match find_regex(&f.query, f.match_case, f.whole_word, f.regex) {
            Ok(needle) => needle,
            Err(e) => {
                self.status = e.to_string();
                return;
            }
        };
        let State::Ready(Found::Text(diff)) = &self.state else {
            return;
        };
        let diff = diff.clone();
        self.task = Some(Job::start(move |progress| {
            let look = |from| {
                text::find(
                    &sources[side],
                    &diff.index[side],
                    &needle,
                    from,
                    forward,
                    progress,
                )
            };
            let end = if forward { 0 } else { diff.index[side].lines };
            let found = look(from)?.map_or_else(|| look(end), |at| Ok(Some(at)))?;
            Ok(Done::Hit(side, found))
        }));
    }

    // ---------- writing ----------

    /// Whether a complete result for the files as they are now can be written.
    fn may_write(&mut self) -> bool {
        self.look_for_changes();
        if !self.is_ready() {
            self.status = tr("large.not_complete").into();
        }
        self.is_ready()
    }

    pub fn export_report(&mut self) {
        if !self.may_write() {
            return;
        }
        let to = rfd::FileDialog::new()
            .set_title(tr("large.report"))
            .add_filter("HTML", &["html"])
            .add_filter("JSON", &["json"])
            .set_file_name("comparison.html")
            .ask_save();
        if let Some(to) = to {
            self.write_report(&to);
        }
    }

    pub fn write_report(&mut self, to: &Path) {
        let both = [&self.sources[0], &self.sources[1]];
        let told = match &self.state {
            State::Ready(Found::Text(diff)) => Report::text(both, diff),
            State::Ready(Found::Binary(diff)) => Report::binary(both, diff, self.moves.as_ref()),
            _ => return,
        };
        self.status = match told.write(to) {
            Ok(()) => trf("msg.saved", &[("file", to.display().to_string())]),
            Err(e) => format!("{e:#}"),
        };
    }

    pub fn export_patch(&mut self) {
        if !self.may_write() || !self.may_start_writing() {
            return;
        }
        let why = match self.text() {
            Some(diff) => report::no_patch(diff).map(|why| match why {
                report::NoPatch::Ignored => tr("large.no_patch"),
                _ => tr("large.no_patch_form"),
            }),
            None => Some(tr("large.no_binary_patch")),
        };
        if let Some(why) = why {
            self.status = why.into();
            return;
        }
        let to = rfd::FileDialog::new()
            .set_title(tr("menu.patch"))
            .set_file_name("changes.patch")
            .ask_save();
        if let Some(to) = to {
            self.write_patch(to);
        }
    }

    pub fn write_patch(&mut self, to: PathBuf) {
        if !self.may_start_writing() {
            return;
        }
        let State::Ready(Found::Text(diff)) = &self.state else {
            return;
        };
        let diff = diff.clone();
        let (sources, paths) = (self.sources.clone(), self.paths.clone());
        let file = to.clone();
        let job = Job::start(move |progress| {
            crate::core::analysis::check_output(&to, &paths)?;
            progress.begin(Phase::Checking, 0);
            let names = [0, 1].map(|i| paths[i].display().to_string());
            let names = [names[0].as_str(), names[1].as_str()];
            crate::core::fsutil::write_atomic_stream(&to, |out| {
                report::patch([&sources[0], &sources[1]], names, &diff, 3, out)
            })?;
            Ok(())
        });
        self.writing = Some((job, file));
    }

    pub fn write_range(&mut self, side: usize, range: Range<u64>, to: PathBuf) {
        if !self.may_start_writing() {
            return;
        }
        let sources = self.sources.clone();
        let file = to.clone();
        let job = Job::start(move |progress| binary::export(&sources[side], range, &to, progress));
        self.writing = Some((job, file));
    }

    /// Copies what is around the current difference, or else what is on the screen, to files of
    /// their own, which are then compared as any other two.
    pub fn open_as_part(&mut self) {
        match self.part() {
            Ok(part) => self.open_part = part,
            Err(e) => self.status = format!("{e:#}"),
        }
    }

    fn part(&self) -> Result<Option<Part>> {
        let first = self.top as u64;
        let mut ranges = [0..0, 0..0];
        let mut told = ["–".to_string(), "–".to_string()];
        if let Some(diff) = self.text() {
            // From the difference on, or from what is seen of one that starts further up.
            let rows = match self.cur {
                Some(cur) => {
                    let (row, hunk) = (diff.row_of(cur), &diff.hunks[cur]);
                    let end = row
                        + (hunk.left.end - hunk.left.start).max(hunk.right.end - hunk.right.start);
                    let from = if (row..end).contains(&first) {
                        first
                    } else {
                        row
                    };
                    from.saturating_sub(PART_CONTEXT)..end + PART_CONTEXT
                }
                None => first..first + self.visible as u64 + PART_CONTEXT,
            };
            let rows = rows.start..rows.end.min(diff.rows).min(rows.start + (1 << 20));
            let lines_and_bytes = |side: usize, rows: Range<u64>| -> Result<_> {
                let line = |row: u64| diff.row(row).0[side];
                let Some(from) = rows.clone().find_map(line) else {
                    return Ok(None);
                };
                let to = rows.rev().find_map(line).unwrap_or(from);
                let source = &self.sources[side];
                let start = diff.index[side].walk(source, from)?.position();
                let end = diff.index[side].walk(source, to + 1)?.position();
                Ok(Some((from..to + 1, start..end)))
            };
            let fits = |rows: Range<u64>| -> Result<bool> {
                for side in 0..2 {
                    let found = lines_and_bytes(side, rows.clone())?;
                    if found.is_some_and(|(_, bytes)| bytes.end - bytes.start > PART_BYTES) {
                        return Ok(false);
                    }
                }
                Ok(true)
            };
            // Both sides end at the same row, or lines cut off one of them alone would seem to
            // be missing there.
            let mut end = rows.end;
            if !fits(rows.clone())? {
                let mut fitting = rows.start + 1;
                while end - fitting > 1 {
                    let middle = fitting + (end - fitting) / 2;
                    if fits(rows.start..middle)? {
                        fitting = middle;
                    } else {
                        end = middle;
                    }
                }
                end = fitting;
            }
            for side in 0..2 {
                if let Some((lines, bytes)) = lines_and_bytes(side, rows.start..end)? {
                    // A single line can be longer than a part.
                    let cut = bytes.end - bytes.start > PART_BYTES;
                    ranges[side] = bytes.start..bytes.end.min(bytes.start + PART_BYTES);
                    let more = if cut { "…" } else { "" };
                    told[side] = format!("{}–{}{more}", lines.start + 1, lines.end);
                }
            }
        } else if self.is_binary {
            let row = self.bpl * first;
            let run = self
                .cur
                .and_then(|cur| self.binary()?.runs.get(cur).cloned());
            let run = run.unwrap_or(row..row + self.bpl * self.visible as u64);
            let from = run.start.saturating_sub(4096) / 16 * 16;
            for side in 0..2 {
                let len = self.sources[side].len();
                let end = run.end.saturating_add(4096).min(len).min(from + PART_BYTES);
                ranges[side] = from.min(end)..end;
                told[side] = format!("0x{from:08X}–0x{:08X}", end.saturating_sub(1));
            }
        } else {
            return Ok(None);
        }
        let temp = tempfile::tempdir()?;
        let (mut paths, mut descriptions) = (Vec::new(), Vec::new());
        for side in 0..2 {
            let name = self.paths[side].file_name().unwrap_or_default();
            let dir = temp.path().join(["left", "right"][side]);
            std::fs::create_dir(&dir)?;
            let to = dir.join(name);
            // A part says of its encoding what the file says, and UTF-16 cannot be told without.
            let mark: &[u8] = match self.text().map(|diff| &diff.index[side]) {
                Some(index) => match index.encoding {
                    TextEncoding::Utf16Le => &[0xff, 0xfe],
                    TextEncoding::Utf16Be => &[0xfe, 0xff],
                    TextEncoding::Utf8 if index.bom => &[0xef, 0xbb, 0xbf],
                    _ => &[],
                },
                None => &[],
            };
            let part = cache::read(&self.sources[side], ranges[side].clone())?;
            std::fs::write(&to, [mark, &part[..]].concat())?;
            self.sources[side].check_fresh()?;
            paths.push(to);
            descriptions.push(format!("{} ({})", name.to_string_lossy(), told[side]));
        }
        Ok(Some(Part {
            paths,
            descriptions,
            temp,
        }))
    }

    pub fn copy(&mut self, ctx: &egui::Context) {
        let Some(at) = self.cursor else { return };
        let source = &self.sources[self.pane];
        let text = match self.text() {
            Some(diff) => diff.index[self.pane]
                .read(source, at..at + 1, PART_BYTES as usize)
                .map(|lines| lines.into_iter().map(|(text, _)| text).collect::<String>()),
            None => {
                let run = self
                    .cur
                    .and_then(|cur| self.binary()?.runs.get(cur).cloned());
                let run = run.filter(|r| r.contains(&at)).unwrap_or(at..at + 1);
                let end = run.end.min(run.start + (1 << 20)).min(source.len());
                cache::read(source, run.start.min(end)..end).map(|bytes| {
                    let pairs: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
                    pairs.join(" ")
                })
            }
        };
        match text {
            Ok(text) => ctx.copy_text(text),
            Err(e) => self.status = format!("{e:#}"),
        }
    }

    // ---------- keeping up ----------

    fn fail(&mut self, e: &anyhow::Error) {
        self.state = match e.downcast_ref::<Changed>() {
            Some(changed) => State::Changed(changed.0.display().to_string()),
            None => State::Failed(format!("{e:#}")),
        };
        self.moves_job = None;
        self.task = None;
        // They are of the files as they were.
        self.moves = None;
        self.moves_left.clear();
        self.shift = 0;
    }

    fn look_for_changes(&mut self) {
        if matches!(self.state, State::Changed(_) | State::Failed(_)) {
            return;
        }
        let changed = self.sources.iter().find_map(|s| s.check_fresh().err());
        if let Some(e) = changed {
            self.fail(&e);
        }
    }

    /// Takes in what the threads have found.
    pub fn poll(&mut self) {
        let got = match &self.state {
            State::Running(job) => job.poll(),
            _ => None,
        };
        match got {
            Some(Some(Ok(found))) => {
                self.state = State::Ready(found);
                self.result = super::outline_panel::next_serial();
                match self.land.take() {
                    Some(Step::Next) => _ = self.next_diff(),
                    Some(Step::Previous) => _ = self.prev_diff(),
                    Some(Step::First) => self.first_diff(),
                    Some(Step::Last) => self.last_diff(),
                    None => {}
                }
                if self.is_binary && self.moves_wanted {
                    self.find_moves();
                }
            }
            Some(Some(Err(e))) => self.fail(&e),
            Some(None) => self.state = State::Stopped,
            None => {}
        }
        if let Some(got) = self.moves_job.as_ref().and_then(Job::poll) {
            self.moves_job = None;
            match got {
                Some(Ok(moves)) => {
                    let mut order: Vec<usize> = (0..moves.blocks.len()).collect();
                    order.sort_by_key(|i| moves.blocks[*i].left.start);
                    self.moves_left = order;
                    self.moves = Some(moves);
                }
                Some(Err(e)) => self.fail(&e),
                None => {}
            }
        }
        if let Some(got) = self.task.as_ref().and_then(Job::poll) {
            self.task = None;
            match got {
                Some(Ok(Done::Hit(side, Some(at)))) => {
                    self.pane = side;
                    let len = match self.is_binary {
                        true => Pattern::parse(&self.find.query).map_or(1, |p| p.len() as u64),
                        false => 1,
                    };
                    self.go_to(at);
                    self.hit = Some((side, at..at + len));
                }
                Some(Ok(Done::Hit(_, None))) => {
                    self.status = trf("msg.not_found", &[("text", self.find.query.clone())]);
                }
                Some(Err(e)) if e.is::<Changed>() => self.fail(&e),
                Some(Err(e)) => self.status = format!("{e:#}"),
                None => {}
            }
        }
        if let Some(got) = self.writing.as_ref().and_then(|(job, _)| job.poll()) {
            let Some((_, to)) = self.writing.take() else {
                return;
            };
            let file = to.display().to_string();
            self.status = match got {
                Some(Ok(())) => trf("msg.saved", &[("file", file)]),
                // It may be of the comparison before this one, which is not told of this.
                Some(Err(e)) => format!("{file}: {e:#}"),
                None => trf("large.not_written", &[("file", file)]),
            };
        }
    }

    /// The byte of the right side that is shown beside one of the left side.
    #[cfg(test)]
    pub fn side_by_side(&self, at: u64) -> Option<u64> {
        self.byte_at(1, at)
    }

    // ---------- drawing ----------

    pub fn ui(&mut self, ui: &mut Ui, cfg: &Config, c: &Colors) {
        self.set_options(&with_rules(cfg, &self.rules, self.rule_set.as_ref()));
        let bpl = cfg.binary_bytes_per_line.clamp(4, 64) as u64;
        if self.bpl != bpl {
            // The same bytes stay at the top.
            self.top = (self.top * self.bpl as f64 / bpl as f64).floor();
            self.bpl = bpl;
        }
        self.poll();
        let now = ui.input(|i| i.time);
        if now - self.checked > FRESH_EVERY {
            self.checked = now;
            self.look_for_changes();
        }
        if self.is_running() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.handle_keys(ui);
        if !self.preview {
            self.toolbar(ui);
        }
        if self.find.open {
            self.find_bar(ui);
        }
        self.notes(ui);
        // The bytes can be shown while they are compared, the lines are not known before.
        // Those of a file that changed cannot be read any more.
        let gone = matches!(self.state, State::Failed(_) | State::Changed(_));
        let shows = self.is_binary && !gone;
        if self.is_ready() || shows {
            if let Err(e) = self.body(ui, cfg, c) {
                self.fail(&e);
                ui.ctx().request_repaint();
            }
        } else {
            self.state_panel(ui);
        }
        self.goto_dialog(ui);
        self.range_dialog(ui);
    }

    fn handle_keys(&mut self, ui: &Ui) {
        let covered = widgets::modal_open(ui.ctx()) || egui::Popup::is_any_open(ui.ctx());
        if covered || widgets::typing(ui.ctx()) || self.goto.is_some() || self.range.is_some() {
            return;
        }
        let page = (self.visible - 1.0).max(1.0);
        let (by, copy) = ui.input(|i| {
            let mut by = 0.0;
            for (key, rows) in [
                (Key::ArrowDown, 1.0),
                (Key::ArrowUp, -1.0),
                (Key::PageDown, page),
                (Key::PageUp, -page),
                (Key::Home, f64::NEG_INFINITY),
                (Key::End, f64::INFINITY),
            ] {
                if i.key_pressed(key) && !i.modifiers.alt {
                    by = rows;
                }
            }
            (by, i.events.iter().any(|e| matches!(e, egui::Event::Copy)))
        });
        if by != 0.0 {
            self.top = (self.top + by).clamp(0.0, self.rows() as f64);
        }
        if copy {
            self.copy(ui.ctx());
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let ready = self.is_ready();
        widgets::toolbar(ui, |ui| {
            let pal = widgets::pal(ui);
            let wide = ui.available_width() > 1250.0;
            let caption = |k: &'static str| wide.then(|| tr(k));
            widgets::tool_group(ui, caption("toolbar.differences"), |ui| {
                if widgets::icon_button_enabled(ui, ready, Icon::First, &Cmd::FirstDiff.tip())
                    .clicked()
                {
                    self.first_diff();
                }
                if widgets::icon_button_enabled(ui, ready, Icon::Prev, &Cmd::PrevDiff.tip())
                    .clicked()
                    && !self.prev_diff()
                {
                    self.step_file = Some(false);
                }
                let at = self.position().map_or("–".into(), |n| n.to_string());
                let all = if ready {
                    self.count().to_string()
                } else {
                    "–".into()
                };
                widgets::chip(ui, &format!("{at} / {all}"), pal.text, pal.control);
                if widgets::icon_button_enabled(ui, ready, Icon::Next, &Cmd::NextDiff.tip())
                    .clicked()
                    && !self.next_diff()
                {
                    self.step_file = Some(true);
                }
                if widgets::icon_button_enabled(ui, ready, Icon::Last, &Cmd::LastDiff.tip())
                    .clicked()
                {
                    self.last_diff();
                }
            });
            widgets::tool_group(ui, caption("menu.view"), |ui| {
                if widgets::icon_button(ui, Icon::Search, &Cmd::Find.tip()).clicked() {
                    self.open_find();
                }
                let tip = widgets::with_key(self.goto_title(), Cmd::GotoLine.key());
                if widgets::icon_button(ui, Icon::Method, &tip).clicked() {
                    self.goto = Some(String::new());
                }
                if widgets::icon_button(ui, Icon::Refresh, &Cmd::Refresh.tip()).clicked() {
                    self.refresh();
                }
            });
            widgets::tool_group(ui, caption("large.export"), |ui| {
                if widgets::bar_button(ui, ready, None, tr("large.report"), false).clicked() {
                    self.export_report();
                }
                if self.is_binary {
                    if widgets::bar_button(ui, true, None, tr("large.save_range"), false).clicked()
                    {
                        self.range = Some(self.new_range());
                    }
                } else if widgets::bar_button(ui, ready, None, tr("menu.patch"), false).clicked() {
                    self.export_patch();
                }
            });
            widgets::tool_group(ui, caption("menu.edit"), |ui| {
                if widgets::bar_button(ui, ready, None, tr("large.open_part"), false)
                    .on_hover_text(tr("large.open_part_tip"))
                    .clicked()
                {
                    self.open_as_part();
                }
                let size = self.sources.iter().map(Source::len).sum();
                let room = crate::core::large_file::estimated_memory(size, self.is_binary);
                if widgets::bar_button(ui, true, None, tr("large.open_whole"), false)
                    .on_hover_text(trf(
                        "large.open_whole_tip",
                        &[("size", fmt_size(Some(room)))],
                    ))
                    .clicked()
                {
                    self.open_whole = true;
                }
            });
        });
        if self.is_binary {
            self.moves_bar(ui);
        }
    }

    fn moves_bar(&mut self, ui: &mut Ui) {
        widgets::toolbar(ui, |ui| {
            let pal = widgets::pal(ui);
            if widgets::checkbox(ui, &mut self.moves_wanted, tr("binary.moved_blocks"))
                .on_hover_text(tr("large.moved_tip"))
                .changed()
            {
                self.moves_job = None;
                self.moves = None;
                self.moves_left.clear();
                self.shift = 0;
                if self.moves_wanted {
                    self.find_moves();
                }
            }
            if let Some(moves) = &self.moves {
                let n = moves.blocks.len().to_string();
                widgets::chip(ui, &n, pal.text, pal.control)
                    .on_hover_text(trf("binary.moved_count", &[("n", n.clone())]));
                if moves.ambiguous > 0 {
                    let n = moves.ambiguous.to_string();
                    ui.label(trf("large.ambiguous", &[("n", n)]));
                }
            }
            let partner = self.partner();
            let label = tr("binary.moved_partner");
            if widgets::bar_button(ui, partner.is_some(), None, label, false).clicked() {
                self.go_to_partner();
            }
            if let Some((side, at)) = partner {
                ui.label(trf(
                    "binary.moved_at",
                    &[
                        ("side", side_name(side, 2).into()),
                        ("offset", format!("{at:08X}")),
                    ],
                ));
            }
            if self.shift != 0 {
                let by = format!(
                    "{}0x{:X}",
                    if self.shift < 0 { "−" } else { "+" },
                    self.shift.unsigned_abs()
                );
                if widgets::bar_button(ui, true, None, tr("large.same_offsets"), false)
                    .on_hover_text(trf("large.shifted", &[("offset", by)]))
                    .clicked()
                {
                    self.shift = 0;
                    if let Some(at) = self.cursor {
                        self.go_to(at);
                    }
                }
            }
        });
    }

    /// What the result does not say, and whether it is one.
    fn notes(&mut self, ui: &mut Ui) {
        let pal = widgets::pal(ui);
        let mut again = false;
        match &self.state {
            State::Ready(_) if self.outcome() == Some(Outcome::Identical) => {
                widgets::info_bar(ui, Icon::Check, &self.state_text(), pal.success);
            }
            State::Running(job) if self.is_binary => {
                let text = progress_text(&job.progress);
                widgets::toolbar(ui, |ui| {
                    ui.spinner();
                    ui.label(text);
                    again = widgets::bar_button(ui, true, None, tr("btn.cancel"), false).clicked();
                });
                if again {
                    self.cancel();
                }
                return;
            }
            State::Stopped if self.is_binary => {
                let text = self.state_text();
                widgets::toolbar(ui, |ui| {
                    widgets::inline_icon(ui, Icon::Warning, pal.warning);
                    ui.label(text);
                    again = widgets::bar_button(ui, true, None, tr("large.again"), false).clicked();
                });
            }
            _ => {}
        }
        if again {
            self.refresh();
            return;
        }
        let mut notes: Vec<String> = Vec::new();
        if self.is_ready() && !self.exact() {
            let key = match self.is_binary {
                true => "large.coarse_binary_note",
                false => "large.coarse_note",
            };
            notes.push(tr(key).into());
        }
        if let Some(diff) = self.text() {
            notes.extend(diff.formats.iter().map(|format| match format {
                text::Format::Encoding => tr("large.format_encoding").into(),
                text::Format::EndOfLines => tr("large.format_eol").into(),
            }));
            let skipped: Vec<&str> = diff.skipped.iter().map(|s| tr(skipped_key(*s))).collect();
            if !skipped.is_empty() {
                let list = skipped.join(", ");
                notes.push(trf("large.skipped", &[("options", list)]));
            }
            if diff.long_lines > 0 {
                let n = diff.long_lines.to_string();
                notes.push(trf("large.long_lines", &[("n", n)]));
            }
        }
        for note in notes {
            widgets::info_bar(ui, Icon::Warning, &note, pal.warning);
        }
    }

    /// What there is instead of a result.
    fn state_panel(&mut self, ui: &mut Ui) {
        let (mut again, mut stop) = (false, false);
        let pal = widgets::pal(ui);
        let sizes = [0, 1].map(|s| fmt_size(Some(self.sources[s].len())));
        let sizes = sizes.join(" / ");
        match &self.state {
            State::Running(job) => {
                let title = progress_text(&job.progress);
                let mark = widgets::StateMark::Spinner;
                widgets::empty_state(ui, mark, &title, Some(&sizes), pal.text, |ui| {
                    stop = widgets::secondary_button(ui, tr("btn.cancel")).clicked();
                });
            }
            State::Failed(e) => widgets::error_state(ui, tr("large.failed"), Some(e), |ui| {
                again = widgets::secondary_button(ui, tr("large.again")).clicked();
            }),
            State::Stopped | State::Changed(_) | State::Ready(_) => {
                let detail = match &self.state {
                    State::Changed(path) => path.as_str(),
                    _ => sizes.as_str(),
                };
                let mark = widgets::StateMark::Icon(Icon::Warning);
                let title = self.state_text();
                widgets::empty_state(ui, mark, &title, Some(detail), pal.text, |ui| {
                    again = widgets::secondary_button(ui, tr("large.again")).clicked();
                });
            }
        }
        if stop {
            self.cancel();
        }
        if again {
            self.refresh();
        }
    }

    fn body(&mut self, ui: &mut Ui, cfg: &Config, c: &Colors) -> Result<()> {
        let avail = ui.available_rect_before_wrap();
        let pal = widgets::pal(ui);
        let header_h = 36.0;
        let loc_w = if cfg.show_location_pane {
            cfg.map_width(2)
        } else {
            0.0
        };
        let vbar_w = 12.0;
        let (left, right) = (avail.left(), avail.right() - vbar_w - loc_w);
        let pane_w = (right - left) / 2.0;
        let top = avail.top() + header_h;
        let font = FontId::monospace(cfg.code_px());
        let row_h = ui.fonts_mut(|f| f.row_height(&font)) + 2.0;
        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let bottom = avail.bottom() - 14.0;
        let visible = f64::from((bottom - top) / row_h).max(1.0);
        self.visible = visible;
        let rows = self.rows();

        ui.painter().rect_filled(avail, 0.0, pal.frame_background);
        let track = if loc_w > 0.0 {
            c.overview_background
        } else {
            c.text_background
        };
        let column = Rect::from_min_max(pos2(right, top), avail.max);
        ui.painter().rect_filled(column, 0.0, track);
        for p in 0..2 {
            let at = pos2(left + p as f32 * pane_w, avail.top());
            self.header(ui, Rect::from_min_size(at, vec2(pane_w, header_h)), p);
        }

        let body = Rect::from_min_max(pos2(left, top), pos2(right, bottom));
        let resp = ui.interact(body, self.id.with("body"), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Document, true, tr("large.title"))
        });
        if ui.rect_contains_pointer(body) {
            let by = ui.input(|i| i.smooth_scroll_delta);
            self.top -= f64::from(by.y / row_h);
            self.hscroll -= by.x;
        }
        let most = (rows as f64 - visible + 1.0).max(0.0);
        self.top = self.top.clamp(0.0, most);
        let first = self.top.floor() as u64;
        let last = rows.min(first + visible.ceil() as u64 + 1);
        let y_of = |row: u64, from: f64| top + (row as f64 - from) as f32 * row_h;
        let panes = [0, 1].map(|p| {
            let x = left + p as f32 * pane_w;
            Rect::from_min_max(pos2(x, top), pos2(x + pane_w - 2.0, bottom))
        });
        for rect in panes {
            ui.painter().rect_filled(rect, 0.0, c.text_background);
        }
        let content_w = if self.is_binary {
            8.0 + (13.0 + 4.0 * self.bpl as f32) * char_w
        } else {
            self.read_rows(first..last)?;
            let chars = |r: &ShownRow| r.text[0].len().max(r.text[1].len());
            let longest = self.shown.lines.iter().map(chars).max().unwrap_or(0);
            (longest + 14) as f32 * char_w
        };
        self.hscroll = self.hscroll.clamp(0.0, (content_w - pane_w).max(0.0));
        if resp.clicked() {
            resp.request_focus();
            if let Some(pos) = resp.interact_pointer_pos() {
                let side = usize::from(pos.x >= left + pane_w);
                let row = (self.top + f64::from((pos.y - top) / row_h)).floor() as u64;
                let x = pos.x - panes[side].left() - 4.0 + self.hscroll;
                self.click(side, row, x / char_w);
            }
        }
        for (p, rect) in panes.into_iter().enumerate() {
            let painter = ui.painter_at(rect);
            let bytes = match self.is_binary {
                true => Some([
                    self.row_bytes(0, first..last)?,
                    self.row_bytes(1, first..last)?,
                ]),
                false => None,
            };
            for row in first..last {
                let line = Rect::from_min_size(
                    pos2(rect.left(), y_of(row, self.top)),
                    vec2(rect.width(), row_h),
                );
                let (job, fill) = match &bytes {
                    Some(bytes) => (self.byte_row(p, row, first, bytes, &font, c), None),
                    None => self.text_row(p, row, &font, c),
                };
                if let Some(fill) = fill {
                    painter.rect_filled(line, 0.0, fill);
                }
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let at = pos2(rect.left() + 4.0 - self.hscroll, line.top() + 1.0);
                painter.galley(at, galley, c.text);
            }
        }
        let line = Stroke::new(1.0_f32, pal.border);
        ui.painter()
            .vline(left + pane_w - 1.0, avail.y_range(), line);

        // Scroll bars and marks count in units that a small number can tell apart.
        let unit = rows / 1_000_000 + 1;
        let units = (rows / unit) as usize + 1;
        let (at, seen) = (self.top / unit as f64, visible / unit as f64);
        if cfg.show_location_pane {
            self.make_marks(rows, unit, c);
            let area = Rect::from_min_max(pos2(right, top), pos2(right + loc_w - 2.0, bottom));
            let to = widgets::location_pane(
                ui,
                self.id.with("loc"),
                area,
                units,
                2,
                &self.marks,
                at as f32,
                seen as f32,
                c.overview_background,
                c.overview_viewport,
            );
            if let Some(to) = to {
                self.top = (f64::from(to) * unit as f64 - visible / 2.0).clamp(0.0, most);
            }
        }
        let bar = Rect::from_min_max(pos2(right + loc_w, top), pos2(avail.right(), bottom));
        let mut to = at as f32;
        widgets::vscrollbar(ui, self.id.with("vbar"), bar, &mut to, units, seen as f32);
        if to != at as f32 {
            self.top = (f64::from(to) * unit as f64).clamp(0.0, most);
        }
        for (p, rect) in panes.into_iter().enumerate() {
            let bar = Rect::from_min_max(
                pos2(rect.left(), bottom),
                pos2(rect.right(), avail.bottom()),
            );
            let id = self.id.with(("hbar", p));
            widgets::hscrollbar(ui, id, bar, &mut self.hscroll, content_w, pane_w);
        }
        ui.allocate_rect(avail, Sense::hover());
        Ok(())
    }

    fn header(&self, ui: &mut Ui, rect: Rect, p: usize) {
        let path = self.paths[p].display().to_string();
        let name = self.paths[p]
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let header = widgets::PaneHeader {
            side: p,
            panes: 2,
            label: side_name(p, 2),
            active: self.pane == p,
            name: &name,
            dir: "",
            hover: &path,
        };
        let size = fmt_size(Some(self.sources[p].len()));
        let lines = self.text().map(|d| {
            let n = d.index[p].lines.to_string();
            trf("large.lines", &[("n", n)])
        });
        widgets::pane_header(ui, rect, &header, |ui| {
            let pal = widgets::pal(ui);
            widgets::chip(ui, &size, pal.text_dim, pal.control);
            if let Some(lines) = lines {
                widgets::chip(ui, &lines, pal.text_dim, pal.control);
            }
            let why = Some(tr("large.read_only_tip"));
            widgets::pane_state(ui, "label.read_only", false, why);
        });
    }

    /// Turns to `side`, at the place beside the one of the side before, if it has one there.
    fn turn_to(&mut self, side: usize) {
        if side == self.pane {
            return;
        }
        let from = std::mem::replace(&mut self.pane, side);
        self.cursor = self.cursor.and_then(|at| {
            if self.is_binary {
                let shift = if from == 1 { self.shift } else { 0 };
                return self.byte_at(side, at.checked_add_signed(-shift)?);
            }
            let diff = self.text()?;
            diff.row(diff.row_of_line(from, at)).0[side]
        });
    }

    fn click(&mut self, side: usize, row: u64, column: f32) {
        self.hit = None;
        self.chosen = None;
        if let Some(diff) = self.text() {
            let (lines, hunk) = diff.row(row);
            if row >= diff.rows {
                return;
            }
            // Beside a line that only the other side has, that line is meant.
            let side = if lines[side].is_some() {
                side
            } else {
                1 - side
            };
            if let Some(line) = lines[side] {
                (self.pane, self.cursor) = (side, Some(line));
            }
            if hunk.is_some() {
                self.cur = hunk;
            }
            return;
        }
        let (bpl, hex) = (self.bpl as f32, 12.0);
        let text = hex + 3.0 * bpl + 1.0;
        let at = if (hex..text - 1.0).contains(&column) {
            (column - hex) / 3.0
        } else if (text..text + bpl).contains(&column) {
            column - text
        } else {
            self.turn_to(side);
            return;
        };
        if let Some(at) = self.byte_at(side, row * self.bpl + at as u64) {
            (self.pane, self.cursor) = (side, Some(at));
            let run = self.binary().map(|d| (d.run_at(at), d));
            if let Some((n, _)) =
                run.filter(|(n, d)| d.runs.get(*n).is_some_and(|r| r.contains(&at)))
            {
                self.cur = Some(n);
            }
        }
    }

    /// The bytes of a side in rows, with none for places before or behind the file.
    fn row_bytes(&self, side: usize, rows: Range<u64>) -> Result<Vec<Option<u8>>> {
        let places = rows.start * self.bpl..rows.end * self.bpl;
        let known: Vec<Option<u64>> = places.map(|place| self.byte_at(side, place)).collect();
        let ends = (known.iter().flatten().min(), known.iter().flatten().max());
        let (Some(first), Some(last)) = ends else {
            return Ok(vec![None; known.len()]);
        };
        let bytes = cache::read(&self.sources[side], *first..*last + 1)?;
        let byte = |at: Option<u64>| bytes.get((at? - first) as usize).copied();
        Ok(known.iter().map(|at| byte(*at)).collect())
    }

    fn byte_row(
        &self,
        side: usize,
        row: u64,
        first: u64,
        bytes: &[Vec<Option<u8>>; 2],
        font: &FontId,
        c: &Colors,
    ) -> LayoutJob {
        let places = row * self.bpl..(row + 1) * self.bpl;
        let start = ((row - first) * self.bpl) as usize;
        let mut job = LayoutJob::default();
        let put = |job: &mut LayoutJob, text: &str, color: Color32, background: Color32| {
            let format = TextFormat {
                font_id: font.clone(),
                color,
                background,
                ..Default::default()
            };
            job.append(text, 0.0, format);
        };
        let clear = Color32::TRANSPARENT;
        let label = places.clone().find_map(|place| self.byte_at(side, place));
        let label = label.map_or_else(|| " ".repeat(12), |at| format!("{at:010X}  "));
        put(&mut job, &label, c.gutter_text, clear);
        let current = self
            .cur
            .and_then(|cur| self.binary()?.runs.get(cur).cloned())
            .unwrap_or(0..0);
        let mut text = Vec::new();
        for (n, place) in places.enumerate() {
            let (mine, other) = (bytes[side][start + n], bytes[1 - side][start + n]);
            let at = self.byte_at(side, place);
            let is = |side_at: &Option<(usize, Range<u64>)>| {
                let range = side_at.as_ref().filter(|(s, _)| *s == side).map(|(_, r)| r);
                at.is_some_and(|at| range.is_some_and(|r| r.contains(&at)))
            };
            let cursor = at.is_some() && at == self.cursor && self.pane == side;
            let background = match (mine, at) {
                _ if cursor || is(&self.hit) => c.search_match,
                (None, _) if other.is_some() => c.missing_line,
                (_, Some(at)) if self.moved_at(side, at).is_some() => c.moved_line,
                (Some(_), Some(at)) if mine != other => match current.contains(&at) {
                    true => c.changed_text_current,
                    false => c.changed_text,
                },
                _ => clear,
            };
            let hex = mine.map_or("  ".into(), |b| format!("{b:02X}"));
            put(&mut job, &hex, c.text, background);
            put(&mut job, " ", c.text, clear);
            let shown = match mine {
                Some(b) if (0x20..0x7f).contains(&b) => b as char,
                Some(_) => '.',
                None => ' ',
            };
            text.push((shown, background));
        }
        put(&mut job, " ", c.text, clear);
        for (shown, background) in text {
            put(&mut job, shown.encode_utf8(&mut [0; 4]), c.text, background);
        }
        job
    }

    /// Reads the rows on the screen, unless they are the ones read last.
    fn read_rows(&mut self, rows: Range<u64>) -> Result<()> {
        let Some(diff) = self.text() else {
            return Ok(());
        };
        if self.shown.rows == rows {
            return Ok(());
        }
        let mut lines: Vec<ShownRow> = Vec::new();
        for row in rows.clone() {
            let (numbers, hunk) = diff.row(row);
            lines.push(ShownRow {
                numbers,
                hunk,
                ..ShownRow::default()
            });
        }
        for side in 0..2 {
            let mut numbers = lines.iter().filter_map(|r| r.numbers[side]);
            let Some(first) = numbers.next() else {
                continue;
            };
            let last = numbers.next_back().unwrap_or(first);
            let read = diff.index[side].read(&self.sources[side], first..last + 1, LINE_SHOWN)?;
            for row in &mut lines {
                let at = row.numbers[side].map(|n| (n - first) as usize);
                if let Some((text, cut)) = at.and_then(|at| read.get(at)) {
                    row.text[side] = text.replace(['\r', '\n'], " ");
                    if *cut {
                        row.text[side].push('…');
                    }
                }
            }
        }
        for row in &mut lines {
            if row.hunk.is_some() && row.numbers.iter().all(Option::is_some) {
                row.inline = diff.inline(&row.text[0], &row.text[1], &self.options);
            }
        }
        self.shown = Shown { rows, lines };
        Ok(())
    }

    fn text_row(
        &self,
        side: usize,
        row: u64,
        font: &FontId,
        c: &Colors,
    ) -> (LayoutJob, Option<Color32>) {
        let mut job = LayoutJob::default();
        let at = (row - self.shown.rows.start) as usize;
        let Some(shown) = self.shown.lines.get(at) else {
            return (job, None);
        };
        let format = |color: Color32, background: Color32| TextFormat {
            font_id: font.clone(),
            color,
            background,
            ..Default::default()
        };
        let current = shown.hunk.is_some() && shown.hunk == self.cur;
        let ignored = |at: usize| self.text().is_some_and(|d| d.hunks[at].ignored);
        let both = shown.numbers.iter().all(Option::is_some);
        let pick = |on: Color32, off: Color32| if current { on } else { off };
        let number = shown.numbers[side];
        let on_cursor = number.is_some() && number == self.cursor && self.pane == side;
        let found = self.hit.as_ref().filter(|(s, _)| *s == side);
        let found = number.is_some_and(|n| found.is_some_and(|(_, r)| r.contains(&n)));
        let fill = match shown.hunk {
            _ if found => Some(c.search_match),
            Some(at) if ignored(at) => Some(c.ignored_line),
            Some(_) if both => Some(pick(c.changed_line_current, c.changed_line)),
            Some(_) if number.is_some() => Some(pick(c.added_line_current, c.added_line)),
            Some(_) => Some(pick(c.missing_line_current, c.missing_line)),
            None => on_cursor.then_some(c.current_line),
        };
        let Some(number) = number else {
            return (job, fill);
        };
        let color = if on_cursor { c.text } else { c.gutter_text };
        let label = format!("{:>10}  ", number + 1);
        job.append(&label, 0.0, format(color, Color32::TRANSPARENT));
        let text = &shown.text[side];
        let mark = pick(c.changed_text_current, c.changed_text);
        let mut from = 0;
        for range in &shown.inline[side] {
            let part = text.get(from..range.start).unwrap_or("");
            job.append(part, 0.0, format(c.text, Color32::TRANSPARENT));
            let part = text.get(range.clone()).unwrap_or("");
            job.append(part, 0.0, format(c.text, mark));
            from = range.end;
        }
        let rest = text.get(from..).unwrap_or("");
        job.append(rest, 0.0, format(c.text, Color32::TRANSPARENT));
        (job, fill)
    }

    /// The marks of the location pane, close ones joined.
    fn make_marks(&mut self, rows: u64, unit: u64, c: &Colors) {
        let key = (rows, self.cur);
        if self.marks_of == key && !self.marks.is_empty() {
            return;
        }
        self.marks_of = key;
        self.marks.clear();
        let gap = (rows / MARKS).max(1);
        let mut out: Vec<(Range<u64>, [bool; 2])> = Vec::new();
        let mut add = |range: Range<u64>, sides: [bool; 2]| match out.last_mut() {
            Some((last, has)) if range.start < last.end + gap => {
                last.end = last.end.max(range.end);
                *has = [has[0] || sides[0], has[1] || sides[1]];
            }
            _ => out.push((range, sides)),
        };
        let mut current = None;
        if let Some(diff) = self.text() {
            for (n, hunk) in diff.hunks.iter().enumerate().filter(|(_, h)| !h.ignored) {
                let sides = [!hunk.left.is_empty(), !hunk.right.is_empty()];
                let len = [&hunk.left, &hunk.right].map(|r| r.end - r.start);
                let row = diff.row_of(n);
                let range = row..row + len[0].max(len[1]);
                if self.cur == Some(n) {
                    current = Some(range.clone());
                }
                add(range, sides);
            }
        } else if let Some(diff) = self.binary() {
            let len = [0, 1].map(|s| self.sources[s].len());
            for (n, run) in diff.runs.iter().enumerate() {
                let range = run.start / self.bpl..run.end.div_ceil(self.bpl);
                if self.cur == Some(n) {
                    current = Some(range.clone());
                }
                add(range, len.map(|len| run.start < len));
            }
        }
        let mark = |range: &Range<u64>, sides: [bool; 2], color: Color32| Mark {
            start: (range.start / unit) as usize,
            len: ((range.end - range.start) / unit).max(1) as usize,
            columns: [sides[0].then_some(color), sides[1].then_some(color), None],
        };
        let marks = out
            .iter()
            .map(|(r, sides)| mark(r, *sides, c.change_marker));
        self.marks = marks.collect();
        self.marks
            .extend(current.map(|r| mark(&r, [true, true], c.ui.accent)));
    }

    fn find_bar(&mut self, ui: &mut Ui) {
        widgets::toolbar(ui, |ui| {
            let dim = widgets::pal(ui).text_dim;
            widgets::inline_icon(ui, Icon::Search, dim);
            let hint = match self.is_binary {
                true => tr("large.find_bytes"),
                false => tr("label.find"),
            };
            let field = widgets::bar_field(ui, &mut self.find.query, hint);
            if self.find.focus {
                field.request_focus();
                widgets::select_all(ui.ctx(), field.id, &self.find.query);
                self.find.focus = false;
            }
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                let back = ui.input(|i| i.modifiers.shift);
                self.find_next(!back);
                field.request_focus();
            }
            // Only one side is searched, which may take a while.
            let names = [side_name(0, 2), side_name(1, 2)];
            let mut side = self.pane;
            widgets::segmented(ui, &mut side, &[(0, names[0]), (1, names[1])]);
            self.turn_to(side);
            if !self.is_binary {
                let f = &mut self.find;
                widgets::checkbox(ui, &mut f.match_case, tr("label.match_case"));
                widgets::checkbox(ui, &mut f.whole_word, tr("label.whole_word"));
                widgets::checkbox(ui, &mut f.regex, tr("label.regex"));
            }
            if widgets::icon_button(ui, Icon::Prev, &Cmd::FindPrev.tip()).clicked() {
                self.find_next(false);
            }
            if widgets::icon_button(ui, Icon::Next, &Cmd::FindNext.tip()).clicked() {
                self.find_next(true);
            }
            if self.task.is_some() {
                ui.spinner();
                if widgets::bar_button(ui, true, None, tr("btn.cancel"), false).clicked() {
                    self.task = None;
                }
            }
            let close = widgets::with_key(tr("btn.close"), "Esc");
            let escape = ui.input(|i| i.key_pressed(Key::Escape))
                && self.goto.is_none()
                && self.range.is_none()
                && !widgets::modal_open(ui.ctx());
            if widgets::icon_button(ui, Icon::Close, &close).clicked() || escape {
                self.find.open = false;
                self.hit = None;
            }
        });
    }

    fn goto_title(&self) -> &'static str {
        match self.is_binary {
            true => tr("cmd.goto_offset"),
            false => tr(Cmd::GotoLine.label()),
        }
    }

    fn goto_dialog(&mut self, ui: &mut Ui) {
        let Some(mut text) = self.goto.take() else {
            return;
        };
        let title = self.goto_title();
        let last = match self.text() {
            Some(diff) => diff.index[self.pane].lines.to_string(),
            None => format!("0x{:X}", self.sources[self.pane].len().saturating_sub(1)),
        };
        let hint = match self.is_binary {
            true => format!("0 – {last}"),
            false => format!("1 – {last}"),
        };
        let label = match self.is_binary {
            true => tr("label.offset"),
            false => tr("label.line"),
        };
        let mut fields = [(label, &mut text, hint)];
        match small_dialog(ui, title, None, &mut fields) {
            Some(true) => {
                let at = match self.is_binary {
                    true => offset(&text),
                    false => text.trim().parse::<u64>().ok().map(|n| n.saturating_sub(1)),
                };
                match at {
                    Some(at) => self.go_to(at),
                    None => self.status = trf("msg.not_found", &[("text", text)]),
                }
            }
            Some(false) => {}
            None => self.goto = Some(text),
        }
    }

    /// The range offered to be written: the moved block or the difference the cursor is in.
    fn new_range(&self) -> RangeDialog {
        let block = self.cursor.and_then(|at| self.moved_at(self.pane, at));
        let block = block.and_then(|n| self.moves.as_ref()?.blocks.get(n));
        let run = self
            .cur
            .and_then(|cur| self.binary()?.runs.get(cur).cloned());
        let range = match block {
            Some(m) => [&m.left, &m.right][self.pane].clone(),
            None => run.unwrap_or(0..self.sources[self.pane].len()),
        };
        let end = range.end.min(self.sources[self.pane].len());
        RangeDialog {
            side: self.pane,
            offset: format!("0x{:X}", range.start.min(end)),
            length: format!("0x{:X}", end.saturating_sub(range.start)),
        }
    }

    fn range_dialog(&mut self, ui: &mut Ui) {
        let Some(mut range) = self.range.take() else {
            return;
        };
        let len = self.sources[range.side].len();
        let mut fields = [
            (
                tr("label.offset"),
                &mut range.offset,
                format!("0 – 0x{:X}", len.saturating_sub(1)),
            ),
            (tr("large.length"), &mut range.length, String::new()),
        ];
        let side = Some(&mut range.side);
        match small_dialog(ui, tr("large.save_range"), side, &mut fields) {
            Some(true) => {}
            Some(false) => return,
            None => {
                self.range = Some(range);
                return;
            }
        }
        let len = self.sources[range.side].len();
        let given = offset(&range.offset).zip(offset(&range.length));
        let asked = given.and_then(|(at, n)| Some(at..at.checked_add(n)?));
        let Some(asked) = asked.filter(|r| !r.is_empty() && r.end <= len) else {
            self.status = tr("large.err_range").into();
            return;
        };
        let to = rfd::FileDialog::new()
            .set_title(tr("large.save_range"))
            .set_file_name(format!("range-{:X}.bin", asked.start))
            .ask_save();
        if let Some(to) = to {
            self.write_range(range.side, asked, to);
        }
    }

    /// Whether Escape is for this view and not for its tab.
    pub fn handles_escape(&self) -> bool {
        self.find.open || self.has_dialog()
    }

    pub fn has_dialog(&self) -> bool {
        self.goto.is_some() || self.range.is_some()
    }

    pub fn release_recomputable_caches(&mut self) {
        self.shown = Shown::default();
        self.marks = Vec::new();
        for source in self.sources.iter() {
            cache::forget(source);
        }
    }
}

fn open_both(paths: &[PathBuf]) -> Result<Arc<[Source; 2]>> {
    Ok(Arc::new([
        Source::open(&paths[0])?,
        Source::open(&paths[1])?,
    ]))
}

fn compare(sources: &Arc<[Source; 2]>, is_binary: bool, options: &DiffOptions) -> Job<Found> {
    let (sources, options) = (sources.clone(), options.clone());
    Job::start(move |progress| find_differences(&sources, is_binary, &options, progress))
}

fn find_differences(
    sources: &[Source; 2],
    is_binary: bool,
    options: &DiffOptions,
    progress: &Progress,
) -> Result<Found> {
    let _turn = Turn::wait();
    let both = [&sources[0], &sources[1]];
    Ok(if is_binary {
        Found::Binary(Arc::new(binary::compare(both, progress)?))
    } else {
        let diff = text::compare(both, options, [None, None], progress)?;
        Found::Text(Arc::new(diff))
    })
}

fn progress_text(progress: &Progress) -> String {
    let (phase, part) = progress.now();
    let text = tr(match phase {
        Phase::Waiting => "large.waiting",
        Phase::Reading => "large.reading",
        Phase::Comparing => "large.comparing",
        Phase::Checking => "large.checking",
    });
    match part {
        Some(part) if phase != Phase::Waiting => format!("{text} {:.0}%", part * 100.0),
        _ => text.into(),
    }
}

fn skipped_key(skipped: text::Skipped) -> &'static str {
    match skipped {
        text::Skipped::Comments => "opt.ignore_comments",
        text::Skipped::NumericTolerance => "opt.numeric_tolerance",
        text::Skipped::BlockFilters => "large.block_filters",
        text::Skipped::MovedLines => "opt.detect_moved",
        text::Skipped::Prettify => "opt.prettify",
    }
}

fn offset(text: &str) -> Option<u64> {
    crate::core::binary::parse_offset(text).and_then(|at| u64::try_from(at).ok())
}

/// A dialog with a few fields, and the choice of a side if `side` is given: whether it was
/// answered with OK or left, and `None` while it is open.
fn small_dialog(
    ui: &mut Ui,
    title: &str,
    side: Option<&mut usize>,
    fields: &mut [(&str, &mut String, String)],
) -> Option<bool> {
    let mut answer = ui.input(|i| i.key_pressed(Key::Escape)).then_some(false);
    let width = widgets::dialog_size::COMPACT;
    widgets::fixed_dialog_window(ui.ctx(), title, width).show(ui.ctx(), |ui| {
        let covered = widgets::modal_open(ui.ctx()) || egui::Popup::is_any_open(ui.ctx());
        let keys = (!covered).then(|| widgets::DialogKeys::begin(ui));
        let moved = keys.as_ref().is_some_and(widgets::DialogKeys::moved);
        let close = widgets::dialog_title_close(ui, title);
        if close.clicked() {
            answer = Some(false);
        }
        if let Some(side) = side {
            let names = [side_name(0, 2), side_name(1, 2)];
            widgets::segmented(ui, side, &[(0, names[0]), (1, names[1])]);
        }
        let mut made = Vec::new();
        for (label, text, hint) in fields.iter_mut() {
            ui.horizontal(|ui| {
                let caption = ui.label(*label).id;
                let field = egui::TextEdit::singleline(*text)
                    .hint_text(hint.as_str())
                    .desired_width(f32::INFINITY);
                let field = ui.add(field).labelled_by(caption);
                if !moved && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    answer = Some(true);
                }
                made.push(field);
            });
        }
        widgets::dialog_footer(ui, |ui| {
            let ok = widgets::primary_button(ui, tr("btn.ok"));
            let cancel = widgets::secondary_button(ui, tr("btn.cancel"));
            if ok.clicked() {
                answer = Some(true);
            } else if cancel.clicked() {
                answer = Some(false);
            }
            if let Some(keys) = keys {
                let mut all: Vec<&egui::Response> = made.iter().collect();
                all.extend([&ok, &cancel, &close]);
                keys.end(ui.ctx(), &all);
            }
        });
    });
    answer
}

/// Times this view on two files, for the benchmarks, as `text_view::render_bench` does: until
/// they are compared, the first frame, a frame at another place of the files, and a step to the
/// next difference with the frame it is drawn in.
#[cfg(test)]
pub(crate) fn render_bench(paths: [PathBuf; 2], is_binary: bool) -> String {
    use crate::core::bench::{rss_mib, spread};
    use std::time::{Duration, Instant};
    let cfg = Config::default();
    let colors = crate::ui::theme::colors(false);
    let ctx = egui::Context::default();
    let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 820.0));
    let mut time = 0.0;
    let mut paint = |view: &mut LargeView| {
        time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(time),
            ..Default::default()
        };
        let started = Instant::now();
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| view.ui(ui, &cfg, &colors));
        });
        out.textures_delta.clear();
        std::hint::black_box(out.shapes.len());
        started.elapsed()
    };
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let started = Instant::now();
    let mut view = LargeView::open(paths.to_vec(), is_binary, None, &cfg).unwrap();
    let mut busy = Vec::new();
    while view.is_running() {
        view.poll();
        busy.push(paint(&mut view));
        std::thread::sleep(Duration::from_millis(5));
    }
    let compared = started.elapsed();
    let first = paint(&mut view);
    let rows = view.rows();
    let tell = |what: &str, mut times: Vec<Duration>| format!("{what} {}", spread(&mut times));
    let mut scrolled = Vec::new();
    for i in 0..200 {
        view.top = (rows * (i * 7919 % 200) / 200) as f64;
        scrolled.push(paint(&mut view));
    }
    view.first_diff();
    let mut stepped = Vec::new();
    for _ in 0..200 {
        let started = Instant::now();
        view.next_diff();
        paint(&mut view);
        stepped.push(started.elapsed());
    }
    let parts = [
        format!("{rows} rows"),
        format!("compare {:.0} ms", ms(compared)),
        tell("a frame meanwhile", busy),
        format!("first frame {:.1} ms", ms(first)),
        tell("a scrolled frame", scrolled),
        tell("a step", stepped),
        format!("{:.0} MB held", rss_mib().unwrap_or_default()),
    ];
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(paths: [PathBuf; 2]) -> LargeView {
        let mut view = LargeView::open(paths.to_vec(), false, None, &Config::default()).unwrap();
        settled(&mut view);
        assert!(view.is_ready());
        view
    }

    fn settled(view: &mut LargeView) {
        while matches!(view.state, State::Running(_)) || view.task.is_some() {
            view.poll();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn pair(dir: &Path, left: &str, right: &str) -> [PathBuf; 2] {
        let paths = [dir.join("a.log"), dir.join("b.log")];
        std::fs::write(&paths[0], left).unwrap();
        std::fs::write(&paths[1], right).unwrap();
        paths
    }

    /// What is being written goes on during a search and another comparison. Only one file is
    /// written at a time, and one that is stopped is told of.
    #[test]
    fn a_search_does_not_stop_what_is_being_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = ready(pair(dir.path(), "one\ntwo\n", "one\nzwei\n"));
        let go = view.write_slowly(dir.path().join("p.patch"));
        view.find.query = "one".into();
        view.find_next(true);
        settled(&mut view);
        assert!(view.hit.is_some());
        let second = dir.path().join("second.patch");
        view.write_patch(second.clone());
        assert!(view.status.contains("p.patch"), "{}", view.status);
        view.refresh();
        assert_eq!((view.cursor, view.chosen), (None, None));
        settled(&mut view);
        assert!(view.is_running() && !second.exists());
        go.send(()).unwrap();
        while view.is_running() {
            view.poll();
        }
        assert!(view.status.contains("p.patch"), "{}", view.status);

        let _go = view.write_slowly(dir.path().join("p.patch"));
        view.cancel();
        let told = trf(
            "large.not_written",
            &[("file", dir.path().join("p.patch").display().to_string())],
        );
        assert_eq!(view.status, told);
        assert!(!view.is_running() && view.stop_writing().is_none());
        view.write_patch(second.clone());
        while view.is_running() {
            view.poll();
        }
        assert!(second.exists(), "{}", view.status);
    }

    /// A line that is gone and one that is new may have the same number: a step from the one to
    /// the other is told as such, though the first was chosen in the Outline.
    #[test]
    fn a_step_leaves_what_was_chosen_in_the_outline() {
        use crate::core::outline::Place;
        use crate::ui::outline_panel::Navigable;
        let dir = tempfile::tempdir().unwrap();
        let mut view = ready(pair(dir.path(), "x\na\ngone\nb\nc\n", "a\nb\nnew\nc\n"));
        let hunks = view.text().unwrap().hunks.clone();
        assert_eq!((&hunks[1].left, &hunks[2].right), (&(2..3), &(2..3)));
        view.go_to_place(Place::Difference(1));
        assert_eq!(view.place(), Some(Place::Difference(1)));
        assert!(view.next_diff());
        assert_eq!(view.place(), Some(Place::Difference(2)));
        assert!(view.prev_diff());
        assert_eq!(view.place(), Some(Place::Difference(1)));
        // So does a click.
        view.go_to_place(Place::Difference(1));
        let row = view.text().unwrap().row_of(2);
        view.click(1, row, 0.0);
        assert_eq!(view.place(), Some(Place::Difference(2)));
    }

    /// A step while the files are compared is taken once they are, and does not pass them over.
    #[test]
    fn a_step_waits_for_the_comparison() {
        let dir = tempfile::tempdir().unwrap();
        let paths = pair(dir.path(), "a\nb\nc\n", "A\nb\nC\n");
        let mut view = ready(paths);
        for (forward, at) in [(true, 0), (false, 1)] {
            view.refresh();
            let step = match forward {
                true => view.next_diff(),
                false => view.prev_diff(),
            };
            assert!(step && view.cur.is_none());
            settled(&mut view);
            assert_eq!(view.cur, Some(at));
        }
        assert!(!view.next_diff(), "the next file is next");
        view.refresh();
        settled(&mut view);
        assert_eq!(view.cur, None, "only a step goes anywhere");

        // The bytes are there to be clicked meanwhile, and a step goes on from the one clicked.
        let (left, right) = ("0".repeat(4096), "0".repeat(1000) + "1" + &"0".repeat(2000));
        let right = right + "1" + &"0".repeat(1094);
        let paths = pair(dir.path(), &left, &right).to_vec();
        let mut view = LargeView::open(paths, true, None, &Config::default()).unwrap();
        settled(&mut view);
        type Take = fn(&mut LargeView);
        let steps: [(Take, usize); 4] = [
            (|v| _ = v.next_diff(), 1),
            (|v| _ = v.prev_diff(), 0),
            (LargeView::first_diff, 0),
            (LargeView::last_diff, 1),
        ];
        for (n, (step, at)) in steps.into_iter().enumerate() {
            let go = view.compare_slowly();
            view.go_to(2000);
            step(&mut view);
            go.send(()).unwrap();
            settled(&mut view);
            assert_eq!(view.cur, Some(at), "{n}");
        }
    }

    /// A search goes on from where the user has gone since the last one.
    #[test]
    fn a_search_goes_on_from_the_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let left = "x\na\nx\nb\nx\nc\nx\n";
        let mut view = ready(pair(dir.path(), left, &left.replace('c', "C")));
        view.find.query = "x".into();
        let next = |view: &mut LargeView| {
            view.find_next(true);
            settled(view);
            view.cursor
        };
        view.go_to(1);
        assert_eq!([next(&mut view), next(&mut view)], [Some(2), Some(4)]);
        view.go_to(0);
        assert_eq!(next(&mut view), Some(2));
        assert!(view.next_diff());
        assert_eq!(next(&mut view), Some(6));
    }

    /// The next and the previous difference are those after and before the cursor, as in other
    /// comparisons.
    #[test]
    fn a_step_goes_on_from_the_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let (left, right) = ("a\n1\nb\n2\nc\n3\n", "a\nx\nb\ny\nc\nz\n");
        let mut view = ready(pair(dir.path(), left, right));
        view.go_to(4);
        assert!(view.next_diff());
        assert_eq!(view.cur, Some(2));
        assert!(!view.next_diff(), "it is the last one");
        view.go_to(2);
        assert!(view.prev_diff());
        assert_eq!(view.cur, Some(0));
        assert!(!view.prev_diff(), "it is the first one");
        view.go_to(0);
        assert!(view.next_diff());
        assert_eq!(view.cur, Some(0));
        view.go_to(3);
        assert!(view.prev_diff(), "from inside the second one");
        assert_eq!(view.cur, Some(0));

        let bytes = |changed: &[usize]| {
            let byte = |at: usize| if changed.contains(&at) { '1' } else { '\0' };
            (0..4096).map(byte).collect::<String>()
        };
        let paths = pair(dir.path(), &bytes(&[]), &bytes(&[10, 1000, 3000]));
        let mut view = LargeView::open(paths.to_vec(), true, None, &Config::default()).unwrap();
        settled(&mut view);
        for (at, next, before) in [
            (0, 0, None),
            (10, 1, None),
            (500, 1, Some(0)),
            (3000, 9, Some(1)),
        ] {
            view.go_to(at);
            assert_eq!(view.next_diff(), next < 3, "{at}");
            assert!(next == 9 || view.cur == Some(next), "{at}");
            view.go_to(at);
            assert_eq!(view.prev_diff(), before.is_some(), "{at}");
            assert!(before.is_none() || view.cur == before, "{at}");
        }
    }

    /// The side and the line selected belong together: a click beside a line that only the
    /// other side has selects that line, and turning to the other side goes to the line beside.
    #[test]
    fn the_line_selected_is_one_of_the_side_shown_as_active() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = ready(pair(dir.path(), "a\nonly\nb\nc\n", "a\nb\nc\n"));
        view.click(0, 0, 0.0);
        view.click(1, 1, 0.0);
        assert_eq!((view.pane, view.cursor), (0, Some(1)));
        view.click(0, 3, 0.0);
        view.turn_to(1);
        assert_eq!((view.pane, view.cursor), (1, Some(2)));
        view.click(0, 1, 0.0);
        view.turn_to(1);
        assert_eq!((view.pane, view.cursor), (1, None), "nothing is beside it");
    }

    /// What the inspector tells of a difference is read from the files, wherever they are
    /// scrolled to, and another comparison of the same files is another list.
    #[test]
    fn the_text_of_a_difference_is_told_wherever_the_view_is() {
        use crate::core::outline::Place;
        use crate::ui::outline_panel::Navigable;
        let dir = tempfile::tempdir().unwrap();
        let same = "same\n".repeat(5000);
        let many: String = (0..30).map(|i| format!("line {i}\n")).collect();
        let left = format!("{same}old\r\n{same}");
        let right = format!("{same}new\n{same}{many}");
        let mut view = ready(pair(dir.path(), &left, &right));
        let told = |view: &LargeView, i: usize| view.details(Place::Difference(i)).excerpts;
        assert_eq!(told(&view, 0), [(0, "old".into()), (1, "new".into())]);
        let [(1, text)] = &told(&view, 1)[..] else {
            panic!("only the right side has lines there");
        };
        let more = trf("inspector.more_lines", &[("n", "18".into())]);
        assert!(text.starts_with("line 0\nline 1\n"), "{text}");
        assert!(text.ends_with(&format!("line 11\n{more}")), "{text}");

        let ctx = egui::Context::default();
        let before = view.outline_version(&ctx);
        assert_eq!(view.outline_version(&ctx), before);
        view.refresh();
        assert_eq!(view.outline_version(&ctx), None);
        settled(&mut view);
        assert_ne!(view.outline_version(&ctx), before);
    }

    /// Both sides of a part end at the same row, with whole lines, and the part says which lines
    /// it has.
    #[test]
    fn a_part_that_is_cut_ends_both_sides_at_one_row() {
        let dir = tempfile::tempdir().unwrap();
        let lines = |mark: &str, width: usize| -> String {
            let line = |i: usize| format!("{i} {mark}{}\n", "x".repeat(width));
            (0..24_000).map(line).collect()
        };
        let mut view = ready(pair(dir.path(), &lines("a", 500), &lines("b", 1000)));
        view.cur = Some(0);
        let part = view.part().unwrap().unwrap();
        let texts = [0, 1].map(|side| std::fs::read_to_string(&part.paths[side]).unwrap());
        let count = texts[1].lines().count();
        assert!(texts[1].len() as u64 <= PART_BYTES && count > 16_000);
        assert_eq!(texts[0].lines().count(), count);
        for (text, told) in texts.iter().zip(&part.descriptions) {
            assert!(text.ends_with("x\n"));
            assert!(told.ends_with(&format!("(1–{count})")), "{told}");
        }
    }
}
