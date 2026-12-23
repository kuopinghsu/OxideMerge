//! Every difference of a folder compare in one tab: the changed text files listed beside cards
//! showing their differences side by side, which can be copied across, undone and saved.

mod outline;

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Key, Layout, Margin, Rect, Sense, Stroke, Ui,
    UiBuilder,
};

use crate::config::Config;
use crate::core::change_explorer::{self, ChangeEntry, ChangeKind, ChangeLocation};
use crate::core::comments;
use crate::core::diff::{self, DiffOptions, DiffResult};
use crate::core::folder::{CmpStatus, CompareMethod, DirItem};
use crate::core::folder_statistics::{Basis, Origin};
use crate::core::fsutil;
use crate::core::html_report::{self, FileDiffs};
use crate::core::report::side_name;
use crate::core::rules;
use crate::core::text::{Eol, TextDoc, TextEncoding};
use crate::i18n::{tr, trf};
use crate::ui::commands::Cmd;
use crate::ui::folder_view::FolderAction;
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{self, Colors};
use crate::ui::widgets::{self, pal, Outcome};

/// Characters of a line laid out; the rest is never visible in a column.
const SHOWN_CHARS: usize = 1_000;
/// Characters of a line shown when hovering it.
const TIP_CHARS: usize = 2_000;
/// Text of the files kept in memory; past it, files out of view are read again when needed.
const MEMORY_BUDGET: usize = 256 << 20;
/// Word differences kept for rows already shown.
const CELL_CACHE: usize = 20_000;
/// Files read again at the same time, each on a thread of its own.
const MAX_REFILLS: usize = 4;
/// How often the files in view are checked for changes on disk.
const DISK_CHECK: Duration = Duration::from_secs(1);
/// Heights of the file, hunk and note headers, whose text is in the interface font: they grow
/// with it.
fn file_h() -> f32 {
    34.0 + crate::ui::theme::grow()
}
fn hunk_h() -> f32 {
    28.0 + crate::ui::theme::grow()
}
fn note_h() -> f32 {
    30.0 + crate::ui::theme::grow()
}
/// Space after each card: a rounded bottom cap when the card is open, then air before the next.
const GAP_H: f32 = 20.0;
fn list_row_h() -> f32 {
    26.0 + crate::ui::theme::grow()
}

/// Modification time and size of a file, or `None` without one: how a change on disk is noticed.
type Stamp = Option<(Option<SystemTime>, u64)>;

fn stamp(path: &Path) -> Stamp {
    std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| (m.modified().ok(), m.len()))
}

/// A hash of the bytes of a file: tells apart a change that keeps its size and modification time.
fn digest(path: &Path) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let bytes = std::fs::read(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    Some(h.finish())
}

/// A file read and compared: what is known of it now, its differences and how it was on disk.
struct Loaded {
    item: DirItem,
    found: FileDiffs,
    stamps: Vec<Stamp>,
    digests: Vec<Option<u64>>,
    /// A compact result verified against the original folder scan.
    reused_statistics: bool,
}

/// A file read on another thread, and its index.
type Read = (usize, Loaded);

/// How each side of a row is shown and the byte ranges that differ.
type Cells = Vec<(&'static str, Vec<Range<usize>>)>;

/// Encoding, byte order mark, line ending, final newline and whether line endings were mixed:
/// what a file is written with.
type Format = (TextEncoding, bool, Eol, bool, bool);

fn format_of(d: &TextDoc) -> Format {
    (d.encoding, d.bom, d.eol, d.final_newline, d.mixed_eol)
}

fn set_format(d: &mut TextDoc, f: Format) {
    (d.encoding, d.bom, d.eol, d.final_newline, d.mixed_eol) = f;
}

struct Diffs {
    /// Another number each time they are worked out.
    serial: u64,
    docs: Vec<TextDoc>,
    result: DiffResult,
    /// Each difference shown: its block and its rows, with the unchanged rows around it.
    hunks: Vec<(usize, Range<usize>)>,
    /// Sides with no file: missing when read, or emptied by copying from a missing side (the
    /// file is deleted when saved).
    absent: Vec<bool>,
    stamps: Vec<Stamp>,
    digests: Vec<Option<u64>>,
    /// Why no differences are listed, as a language key, when there are none.
    quiet: Option<&'static str>,
    stats: diff::Stats,
    /// Bytes the text takes in memory; 0 once dropped to save memory.
    size: usize,
}

impl Diffs {
    fn new(docs: Vec<TextDoc>, result: DiffResult, absent: Vec<bool>, loaded: &mut Loaded) -> Self {
        let mut d = Diffs {
            serial: 0,
            docs,
            result,
            hunks: Vec::new(),
            absent,
            stamps: std::mem::take(&mut loaded.stamps),
            digests: std::mem::take(&mut loaded.digests),
            quiet: None,
            stats: diff::Stats::default(),
            size: 0,
        };
        d.settle();
        d
    }

    fn recompute(&mut self, opts: &DiffOptions) {
        let refs: Vec<&[String]> = self.docs.iter().map(|d| d.lines.as_slice()).collect();
        let path = self
            .docs
            .iter()
            .find_map(|d| d.path.clone())
            .unwrap_or_default();
        self.result = diff::compute_with(&refs, opts, comments::for_path(&path));
        self.settle();
    }

    fn settle(&mut self) {
        self.serial = super::outline_panel::next_serial();
        self.hunks = html_report::hunks(&self.result);
        self.quiet = self.hunks.is_empty().then(|| {
            let first = &self.docs[0];
            let same_lines = self.docs.iter().all(|d| d.lines == first.lines);
            let present: Vec<Format> = self
                .docs
                .iter()
                .zip(&self.absent)
                .filter(|(_, &a)| !a)
                .map(|(d, _)| format_of(d))
                .collect();
            let same_files = self.absent.iter().all(|&a| a == self.absent[0])
                && present.windows(2).all(|w| w[0] == w[1]);
            let empty = self.docs.iter().all(|d| d.lines.is_empty());
            let absent_differs = self.absent.iter().any(|&a| a != self.absent[0]);
            if same_lines && same_files {
                "report.no_diffs"
            } else if same_lines && empty && absent_differs {
                "diffs.empty_or_missing"
            } else if same_lines {
                "diffs.format_only"
            } else {
                "diffs.ignored_only"
            }
        });
        self.stats = self.result.stats();
        let rows = self.result.rows.len() * std::mem::size_of::<diff::Row>();
        self.size = self
            .docs
            .iter()
            .flat_map(|d| &d.lines)
            .map(|l| l.len() + std::mem::size_of::<String>())
            .sum::<usize>()
            .saturating_add(rows)
            .max(1);
    }

    fn loaded(&self) -> bool {
        self.size > 0
    }

    /// Nothing differs, not even how the files are written.
    fn same(&self) -> bool {
        self.quiet == Some("report.no_diffs")
    }

    fn modified(&self) -> bool {
        self.docs.iter().any(|d| d.modified)
    }
}

enum Body {
    Loading,
    /// Why no differences are shown, and the stamps of the files when read.
    Note(String, Vec<Stamp>),
    Diffs(Box<Diffs>),
}

struct Card {
    /// Of this card alone: another list of files has other ones.
    serial: u64,
    item: DirItem,
    body: Body,
    open: bool,
    /// Frame the card was last in view.
    seen: u64,
}

impl Card {
    fn diffs(&self) -> Option<&Diffs> {
        match &self.body {
            Body::Diffs(d) => Some(d),
            _ => None,
        }
    }

    fn hunk_count(&self) -> usize {
        self.diffs().map_or(0, |d| d.hunks.len())
    }

    fn modified(&self) -> bool {
        self.diffs().is_some_and(Diffs::modified)
    }

    fn differs(&self) -> bool {
        match &self.body {
            Body::Diffs(d) => !d.same(),
            Body::Note(..) => true,
            Body::Loading => false,
        }
    }

    fn stamps(&self) -> Option<&[Stamp]> {
        match &self.body {
            Body::Diffs(d) => Some(&d.stamps),
            Body::Note(_, s) => Some(s),
            Body::Loading => None,
        }
    }
}

/// Reads and compares the sides of `item` as they are now on disk.
/// `reuse`: under what the statistics measured here are recorded, when the folder list takes
/// them; [`Basis::of_text`] of `opts`.
fn read_card(
    mut item: DirItem,
    roots: &[PathBuf],
    opts: &DiffOptions,
    reuse: Option<Basis>,
) -> Loaded {
    // Taken before reading: a change while reading shows as a change on disk.
    let stamps: Vec<Stamp> = roots.iter().map(|r| stamp(&item.path(r))).collect();
    for (s, st) in stamps.iter().enumerate() {
        item.exists[s] = st.is_some();
        item.size[s] = st.map(|x| x.1);
    }
    let (found, statistics) =
        html_report::file_docs_with_statistics(&item, roots, opts, reuse.is_some());
    // Measured from the sides as just stamped: the folder list keeps it only while its row
    // still lists them, under the same method and options.
    let statistics = statistics.zip(reuse).map(|(stats, basis)| {
        std::sync::Arc::new(basis.measured(stats, &item, Origin::AllDifferences))
    });
    let reused_statistics = statistics.is_some();
    if reused_statistics {
        item.change_stats = statistics;
    }
    // Read after the text: a change in between shows in the stamps.
    let digests = match &found {
        FileDiffs::Diffs(..) => roots.iter().map(|r| digest(&item.path(r))).collect(),
        _ => Vec::new(),
    };
    Loaded {
        item,
        found,
        stamps,
        digests,
        reused_statistics,
    }
}

/// Reads `items` on another thread, sending each when read. It waits while a few files read are
/// not taken yet (the tab is not shown), so they don't pile up in memory.
fn spawn_reader(
    items: Vec<(usize, DirItem)>,
    roots: Vec<PathBuf>,
    dopts: DiffOptions,
    reuse: Option<CompareMethod>,
) -> (Receiver<Read>, std::thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::sync_channel(4);
    let reader = std::thread::spawn(move || {
        let reuse = reuse.map(|method| Basis::of_text(method, &dopts));
        for (f, it) in items {
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                read_card(it.clone(), &roots, &dopts, reuse)
            }));
            let loaded = read.unwrap_or_else(|_| Loaded {
                item: it,
                found: FileDiffs::Note(tr("status.error").into()),
                stamps: Vec::new(),
                digests: Vec::new(),
                reused_statistics: false,
            });
            if tx.send((f, loaded)).is_err() {
                return;
            }
        }
    });
    (rx, reader)
}

fn body_of(mut loaded: Loaded) -> (DirItem, Body) {
    let found = std::mem::replace(&mut loaded.found, FileDiffs::None);
    let body = match found {
        FileDiffs::Diffs(docs, result) => {
            let absent = (0..docs.len()).map(|s| !loaded.item.exists[s]).collect();
            Body::Diffs(Box::new(Diffs::new(docs, result, absent, &mut loaded)))
        }
        FileDiffs::Note(note) => Body::Note(note, loaded.stamps),
        FileDiffs::None => Body::Note(tr("report.no_diffs").into(), loaded.stamps),
    };
    (loaded.item, body)
}

/// A line of the scrolled list of cards.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Line {
    /// Header of file `f`.
    File(usize),
    /// Header of difference `h` of file `f`.
    Hunk(usize, usize),
    /// Row `r` of the compare of file `f`.
    Row(usize, usize),
    /// Why file `f` shows no differences.
    Note(usize),
    /// Space after a card.
    Gap,
}

/// A copy that can be undone: the lines it replaced on a side and what that side was before.
struct Undo {
    file: usize,
    side: usize,
    at: usize,
    old: Vec<String>,
    new_len: usize,
    modified: bool,
    absent: bool,
    format: Format,
}

/// What a frame paints rows with.
struct Look<'a> {
    mono: &'a FontId,
    char_w: f32,
    colors: &'a Colors,
    tab: usize,
}

pub struct DiffsView {
    roots: Vec<PathBuf>,
    display_roots: Vec<String>,
    read_only: Vec<bool>,
    dopts: DiffOptions,
    /// The listing's comparison method, when files read here hand it their statistics.
    reuse_statistics: Option<CompareMethod>,
    pending_statistics: Vec<DirItem>,
    rules: String,
    /// Names of the compared folders, for the title.
    names: String,
    cards: Vec<Card>,
    loading: Option<Receiver<Read>>,
    /// Files whose text, dropped to save memory, is being read again; one reader each.
    refills: Vec<(usize, Receiver<Read>, std::thread::JoinHandle<()>)>,
    lines: Vec<Line>,
    /// Top of every line, and the height of all of them.
    tops: Vec<f32>,
    height: f32,
    /// Height of a row of text `tops` was measured with.
    row_h: f32,
    /// [`crate::ui::theme::grow`] when `tops` was laid out, for the headers' heights.
    grow: f32,
    stale: bool,
    cells: HashMap<(usize, usize), Cells>,
    frame: u64,
    disk_checked: Instant,
    search: String,
    focus_search: bool,
    /// Kind filter for the sidebar (None = all listed files).
    kind_filter: Option<ChangeKind>,
    /// The selected difference: a file and the index of one of its differences.
    current: Option<(usize, usize)>,
    /// A file stepped to while it was still being read, which opens once read.
    pending: Option<Pending>,
    /// The file last selected, as the folder compare was told.
    synced: Option<String>,
    /// The selected file last brought into view in the sidebar.
    listed_selection: Option<usize>,
    scroll_to: Option<Line>,
    /// First line in view, where moving to the next difference starts without a selection.
    top_line: usize,
    undo: Vec<Undo>,
    pub status: String,
    /// Id of the folder compare tab this was opened from.
    pub folder: u64,
    /// A file to open in its own tab, until the app takes it.
    pub open_request: Option<FolderAction>,
    /// Files were saved, so the folder compare should compare again; until the app takes it.
    pub saved: bool,
    /// The folder compare was stopped, so files it didn't compare are missing.
    stopped: bool,
    /// An error to show, until the app takes it.
    pub error: Option<String>,
    snapshot_options: Option<DiffOptions>,
    temps: Vec<std::sync::Arc<tempfile::TempDir>>,
    goto_location: Option<String>,
    id: egui::Id,
}

impl DiffsView {
    /// True when any side is locked against edits.
    pub fn any_read_only(&self) -> bool {
        self.read_only.iter().any(|&r| r)
    }
}

pub struct Source {
    pub roots: Vec<PathBuf>,
    pub display_roots: Vec<String>,
    pub read_only: Vec<bool>,
    pub dopts: DiffOptions,
    /// The listing's comparison method, when the folder list takes statistics from the files
    /// read here. They are recorded under the options this tab reads with, which can change.
    pub reuse_statistics: Option<CompareMethod>,
    pub snapshot_options: Option<DiffOptions>,
    pub rules: String,
    pub title: String,
    /// The files with differences, in the order to list them.
    pub items: Vec<DirItem>,
    /// The folder compare was stopped before comparing every file.
    pub stopped: bool,
    /// Folders holding extracted archives, kept while their files are shown.
    pub temps: Vec<std::sync::Arc<tempfile::TempDir>>,
}

/// A file to show once read: at its first, last or `Nth` difference, then moved on by the next
/// (+1) and previous (-1) steps asked for meanwhile; `forward` is the way to move on when it has
/// no differences to show.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pending {
    file: usize,
    at: At,
    forward: bool,
    steps: isize,
    /// Shareable text-hunk block index to remap once the card finishes loading.
    block: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    First,
    Last,
    Nth(usize),
}

/// Whether `it` is a file whose differences are shown.
fn listed(it: &DirItem) -> bool {
    !it.is_dir && !it.binary && matches!(it.status, CmpStatus::Different | CmpStatus::Unique)
}

fn cards_of(items: Vec<DirItem>) -> Vec<Card> {
    items
        .into_iter()
        .filter(listed)
        .map(|item| Card {
            serial: super::outline_panel::next_serial(),
            item,
            body: Body::Loading,
            open: true,
            seen: 0,
        })
        .collect()
}

impl DiffsView {
    pub fn new(src: Source, folder: u64) -> Self {
        let cards = cards_of(src.items);
        let mut v = DiffsView {
            roots: src.roots,
            display_roots: src.display_roots,
            read_only: src.read_only,
            dopts: src.dopts,
            reuse_statistics: src.reuse_statistics,
            pending_statistics: Vec::new(),
            snapshot_options: src.snapshot_options,
            rules: src.rules,
            names: src.title,
            cards,
            loading: None,
            refills: Vec::new(),
            lines: Vec::new(),
            tops: Vec::new(),
            height: 0.0,
            row_h: 0.0,
            grow: 0.0,
            stale: true,
            cells: HashMap::new(),
            frame: 0,
            disk_checked: Instant::now(),
            search: String::new(),
            focus_search: false,
            kind_filter: None,
            current: None,
            pending: None,
            synced: None,
            listed_selection: None,
            scroll_to: None,
            top_line: 0,
            undo: Vec::new(),
            status: String::new(),
            folder,
            open_request: None,
            saved: false,
            stopped: src.stopped,
            error: None,
            temps: src.temps,
            goto_location: None,
            id: egui::Id::unique(("diffs_view", folder, SystemTime::now())),
        };
        v.load((0..v.cards.len()).collect());
        v
    }

    /// Every file `src` has differences in is listed here already.
    pub fn lists_all(&self, src: &Source) -> bool {
        let have: std::collections::HashSet<String> =
            self.cards.iter().map(|c| c.item.rel_path()).collect();
        src.items
            .iter()
            .filter(|it| listed(it))
            .all(|it| have.contains(&it.rel_path()))
    }

    /// Newer results of the folder compare list no other files: whether they are all of them.
    pub fn set_stopped(&mut self, stopped: bool) {
        self.stopped = stopped;
    }

    /// Extracted archives the files shown come from.
    pub fn temps(&self) -> &[std::sync::Arc<tempfile::TempDir>] {
        &self.temps
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Lists the files of newer results of the folder compare, keeping which are collapsed.
    /// Only without changes or anything to undo here, which would be lost.
    pub fn update_from(&mut self, src: Source) {
        let closed: std::collections::HashSet<String> = self
            .cards
            .iter()
            .filter(|c| !c.open)
            .map(|c| c.item.rel_path())
            .collect();
        self.cards = cards_of(src.items);
        for c in &mut self.cards {
            c.open = !closed.contains(&c.item.rel_path());
        }
        (self.roots, self.display_roots, self.read_only) =
            (src.roots, src.display_roots, src.read_only);
        (self.dopts, self.rules, self.names) = (src.dopts, src.rules, src.title);
        self.snapshot_options = src.snapshot_options;
        self.reuse_statistics = src.reuse_statistics;
        self.pending_statistics.clear();
        self.stopped = src.stopped;
        self.temps = src.temps;
        self.cells.clear();
        self.undo.clear();
        self.current = None;
        self.pending = None;
        self.synced = None;
        self.listed_selection = None;
        self.scroll_to = None;
        self.top_line = 0;
        self.status.clear();
        self.load((0..self.cards.len()).collect());
    }

    /// No file of the folder compare can be shown.
    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    fn n(&self) -> usize {
        self.roots.len()
    }

    fn writable(&self, side: usize) -> bool {
        !self.read_only.get(side).copied().unwrap_or(false)
    }

    /// Reads and compares the files `which` on another thread.
    fn load(&mut self, which: Vec<usize>) {
        let items: Vec<(usize, DirItem)> = which
            .iter()
            .map(|&f| (f, self.cards[f].item.clone()))
            .collect();
        let (rx, _) = spawn_reader(
            items,
            self.roots.clone(),
            self.dopts.clone(),
            self.reuse_statistics,
        );
        for f in which {
            self.cards[f].body = Body::Loading;
            self.forget_cells(f);
        }
        self.loading = Some(rx);
        self.refills.clear();
        self.stale = true;
    }

    /// Deliver only compact, verified original-input statistics, never editable card results.
    pub(crate) fn take_statistics(&mut self) -> Option<(Vec<PathBuf>, Vec<DirItem>)> {
        if self.pending_statistics.is_empty() {
            return None;
        }
        Some((
            self.roots.clone(),
            std::mem::take(&mut self.pending_statistics),
        ))
    }

    /// Continues loading while this tab is not painted (another tab or the start page is in front).
    pub fn poll_background(&mut self, ctx: &egui::Context) {
        self.poll();
        if self.loading.is_some() || !self.refills.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    fn poll(&mut self) {
        let mut land = false;
        if let Some(rx) = &self.loading {
            loop {
                match rx.try_recv() {
                    Ok((f, loaded)) => {
                        if loaded.reused_statistics {
                            self.pending_statistics.push(loaded.item.clone());
                        }
                        let (item, body) = body_of(loaded);
                        self.cards[f].body = body;
                        self.cards[f].item = item;
                        self.stale = true;
                        land |= self.pending.is_some_and(|p| p.file == f);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.loading = None;
                        for c in &mut self.cards {
                            if matches!(c.body, Body::Loading) {
                                c.body = Body::Note(tr("status.error").into(), Vec::new());
                                self.stale = true;
                            }
                        }
                        land = true;
                        break;
                    }
                }
            }
        }
        if land {
            self.land_pending();
        }
        let mut got = Vec::new();
        self.refills.retain(|(_, rx, _)| match rx.try_recv() {
            Ok(read) => {
                got.push(read);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for (f, loaded) in got {
            // Changes made here meanwhile are kept; a read made before them was cancelled.
            if !self.cards[f].modified() {
                self.apply_read(f, loaded);
            }
        }
    }

    /// Reads file `f` again on another thread: its text, dropped to save memory, or what changed
    /// on disk. A few at a time; asked again while still needed.
    fn refill(&mut self, f: usize) {
        if self.refills.len() >= MAX_REFILLS || self.refills.iter().any(|(rf, ..)| *rf == f) {
            return;
        }
        let items = vec![(f, self.cards[f].item.clone())];
        let (rx, reader) = spawn_reader(
            items,
            self.roots.clone(),
            self.dopts.clone(),
            self.reuse_statistics,
        );
        self.refills.push((f, rx, reader));
    }

    /// Shows what reading file `f` again found. Returns whether it was the same on disk.
    fn apply_read(&mut self, f: usize, loaded: Loaded) -> bool {
        self.cancel_refill(f);
        let before = self.cards[f].stamps().map(<[Stamp]>::to_vec);
        let digests = self.cards[f].diffs().map(|d| d.digests.clone());
        let shape = |c: &Card| {
            (
                matches!(c.body, Body::Diffs(_)),
                c.diffs().map(|d| d.hunks.clone()),
            )
        };
        let was = shape(&self.cards[f]);
        let same = before.as_deref() == Some(&loaded.stamps[..])
            && digests.is_none_or(|d| loaded.digests.is_empty() || d == loaded.digests);
        if loaded.reused_statistics {
            self.pending_statistics.push(loaded.item.clone());
        }
        let (item, body) = body_of(loaded);
        self.cards[f].body = body;
        self.cards[f].item = item;
        self.forget_cells(f);
        if !same {
            self.undo.retain(|u| u.file != f);
            self.clamp_current(f);
        }
        if !same || shape(&self.cards[f]) != was {
            self.stale = true;
        }
        same
    }

    /// Forgets a reading of file `f` still on its way: it would be older than what is here now.
    fn cancel_refill(&mut self, f: usize) {
        self.refills.retain(|(rf, ..)| *rf != f);
    }

    /// [`Self::cancel_refill`], waiting for the reading to finish: Windows does not replace a
    /// file another thread has open.
    fn end_refill(&mut self, f: usize) {
        let (ending, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.refills)
            .into_iter()
            .partition(|(rf, ..)| *rf == f);
        self.refills = kept;
        for (_, rx, reader) in ending {
            drop(rx);
            let _ = reader.join();
        }
    }

    /// Reads file `f` again now. Returns whether it was the same on disk as before.
    fn reload_card(&mut self, f: usize) -> bool {
        let loaded = read_card(
            self.cards[f].item.clone(),
            &self.roots,
            &self.dopts,
            self.reuse_statistics
                .map(|method| Basis::of_text(method, &self.dopts)),
        );
        self.apply_read(f, loaded)
    }

    /// File `f` is no longer on disk as it was read.
    fn changed_on_disk(&self, f: usize) -> bool {
        let c = &self.cards[f];
        let stamps = c.stamps().unwrap_or_default();
        self.roots
            .iter()
            .zip(stamps)
            .any(|(r, st)| stamp(&c.item.path(r)) != *st)
    }

    /// Makes sure file `f` is in memory and, without changes here, as it is on disk now. When
    /// it had to be read again because it changed, says so and returns false.
    fn ready(&mut self, f: usize) -> bool {
        let was_loaded = self.cards[f].diffs().is_some_and(|d| d.loaded());
        let fresh = match self.ensure_loaded(f) {
            None => return false,
            Some(same) => same && (self.cards[f].modified() || !self.changed_on_disk(f)),
        };
        if !fresh {
            // Text read just now is as it is on disk already.
            if was_loaded && !self.cards[f].modified() {
                self.reload_card(f);
            }
            self.status = trf("diffs.reread", &[("file", self.cards[f].item.rel_path())]);
        }
        fresh
    }

    /// Keeps the selection on a difference file `f` still has, after its differences changed.
    fn clamp_current(&mut self, f: usize) {
        let left = self.cards[f].hunk_count();
        if let Some((cf, h)) = self.current.filter(|&(cf, _)| cf == f) {
            self.current = (left > 0).then_some((cf, h.min(left - 1)));
        }
        self.clamp_current_to_filter();
    }

    /// Drops the changes to file `f` and reads it again, such as after it changed on disk.
    fn discard(&mut self, f: usize) {
        self.undo.retain(|u| u.file != f);
        self.reload_card(f);
        self.clamp_current(f);
        self.stale = true;
        self.status = trf(
            "diffs.discarded",
            &[("file", self.cards[f].item.rel_path())],
        );
    }

    /// Makes sure the text of file `f` is in memory. `None` when it has no differences to
    /// show, otherwise whether it was the same on disk as when first read.
    fn ensure_loaded(&mut self, f: usize) -> Option<bool> {
        match &self.cards[f].body {
            Body::Diffs(d) if d.loaded() => Some(true),
            Body::Diffs(_) => {
                let same = self.reload_card(f);
                self.cards[f].diffs().map(|_| same)
            }
            _ => None,
        }
    }

    fn forget_cells(&mut self, f: usize) {
        self.cells.retain(|k, _| k.0 != f);
    }

    fn ensure_cells(&mut self, f: usize, r: usize) {
        if self.cells.contains_key(&(f, r)) {
            return;
        }
        let Some(d) = self.cards[f].diffs().filter(|d| d.loaded()) else {
            return;
        };
        if r >= d.result.rows.len() {
            return;
        }
        let refs: Vec<&[String]> = d.docs.iter().map(|d| d.lines.as_slice()).collect();
        let cells = html_report::row_cells(&d.result, &refs, &self.dopts, r);
        self.cells.insert((f, r), cells);
    }

    /// Drops the text of files out of view, without changes, while over [`MEMORY_BUDGET`].
    fn trim_memory(&mut self) {
        let mut total: usize = self
            .cards
            .iter()
            .filter_map(|c| c.diffs())
            .map(|d| d.size)
            .sum();
        if total <= MEMORY_BUDGET {
            return;
        }
        let frame = self.frame;
        let mut idle: Vec<usize> = (0..self.cards.len())
            .filter(|&f| {
                let c = &self.cards[f];
                c.seen + 1 < frame && c.diffs().is_some_and(|d| d.loaded() && !d.modified())
            })
            .collect();
        idle.sort_by_key(|&f| self.cards[f].seen);
        for f in idle {
            if total <= MEMORY_BUDGET / 4 * 3 {
                break;
            }
            if let Body::Diffs(d) = &mut self.cards[f].body {
                for doc in &mut d.docs {
                    doc.lines = Vec::new();
                }
                // The differences and their places stay, for moving between them.
                d.result.rows = Vec::new();
                total -= d.size;
                d.size = 0;
            }
            self.forget_cells(f);
        }
    }

    /// Files in view without changes here: the ones whose changes on disk are picked up.
    fn watched(&self) -> impl Iterator<Item = usize> + '_ {
        let frame = self.frame;
        (0..self.cards.len()).filter(move |&f| {
            let c = &self.cards[f];
            c.seen + 1 >= frame && !c.modified() && c.stamps().is_some_and(|s| !s.is_empty())
        })
    }

    /// Reads again the files in view that changed on disk and have no changes here.
    fn check_disk(&mut self) {
        if self.disk_checked.elapsed() < DISK_CHECK || self.loading.is_some() {
            return;
        }
        self.disk_checked = Instant::now();
        let changed: Vec<usize> = self
            .watched()
            .filter(|&f| self.changed_on_disk(f))
            .collect();
        for f in changed {
            self.refill(f);
        }
    }

    pub fn title(&self) -> String {
        format!("{}: {}", tr("cmd.all_diffs"), self.names)
    }

    pub fn is_modified(&self) -> bool {
        self.cards.iter().any(Card::modified)
    }

    pub fn outcome(&self) -> Outcome {
        if self.loading.is_some() {
            Outcome::Busy
        } else if self.cards.iter().any(Card::differs) {
            Outcome::Different
        } else {
            Outcome::Identical
        }
    }

    pub fn status_line(&self) -> String {
        let diffs: usize = self.cards.iter().map(Card::hunk_count).sum();
        let mut s = trf(
            "diffs.summary",
            &[
                ("files", self.cards.len().to_string()),
                ("n", diffs.to_string()),
            ],
        );
        if self.loading.is_some() {
            let done = self
                .cards
                .iter()
                .filter(|c| !matches!(c.body, Body::Loading))
                .count();
            s = format!(
                "{} {done}/{}  |  {s}",
                tr("msg.comparing"),
                self.cards.len()
            );
        }
        if let Some(position) = self.position_label() {
            s = format!("{position}  |  {s}");
        }
        if !self.status.is_empty() {
            s.push_str("  |  ");
            s.push_str(&self.status);
        }
        s
    }

    /// Reads the compare rules and options again, then the files without changes here.
    pub fn refresh(&mut self, cfg: &Config) {
        self.dopts = self.snapshot_options.clone().unwrap_or_else(|| {
            rules::options_with(&cfg.comparison_options(), rules::find(&self.rules).as_ref())
        });
        self.cells.clear();
        let (kept, reread): (Vec<usize>, Vec<usize>) =
            (0..self.cards.len()).partition(|&f| self.cards[f].modified());
        for &f in &kept {
            if let Body::Diffs(d) = &mut self.cards[f].body {
                d.recompute(&self.dopts);
            }
            self.clamp_current(f);
        }
        self.undo.retain(|u| kept.contains(&u.file));
        if self.current.is_some_and(|(f, _)| !kept.contains(&f)) {
            self.current = None;
        }
        self.status = if kept.is_empty() {
            String::new()
        } else {
            tr("diffs.kept").into()
        };
        self.load(reread);
    }

    /// The compare rules file was renamed (or deleted, `new` = "").
    pub fn rules_renamed(&mut self, new: &str) {
        self.rules = new.to_string();
    }

    pub fn rules(&self) -> &str {
        &self.rules
    }

    pub fn save_modified(&mut self) -> anyhow::Result<()> {
        let mut saved = Vec::new();
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        // Files whose mixed line endings were written as one kind.
        let mut unified = Vec::new();
        let writing: Vec<usize> = (0..self.cards.len())
            .filter(|&f| {
                self.cards[f]
                    .diffs()
                    .is_some_and(|d| d.docs.iter().any(|doc| doc.modified && !doc.read_only))
            })
            .collect();
        for f in writing {
            self.end_refill(f);
        }
        for (f, card) in self.cards.iter_mut().enumerate() {
            let Body::Diffs(d) = &mut card.body else {
                continue;
            };
            for side in 0..d.docs.len() {
                if !d.docs[side].modified || d.docs[side].read_only {
                    continue;
                }
                let Some(path) = d.docs[side].path.clone() else {
                    continue;
                };
                let now = stamp(&path);
                if now != d.stamps[side] || (now.is_some() && digest(&path) != d.digests[side]) {
                    let file = path.display().to_string();
                    errors.push(trf("diffs.changed_on_disk", &[("file", file)]));
                    continue;
                }
                // A file read-only on disk is neither replaced nor removed.
                if let Err(e) = crate::core::text::refuse_read_only(&path) {
                    errors.push(e.to_string());
                    continue;
                }
                let mixed = d.docs[side].mixed_eol && !d.absent[side];
                let done = if !d.absent[side] {
                    d.docs[side].save()
                } else if path.exists() {
                    fsutil::remove(&path).map(|()| {
                        if let Some(dir) = path.parent() {
                            fsutil::remove_empty_dirs(dir, &self.roots[side]);
                        }
                        None
                    })
                } else {
                    Ok(None)
                };
                match done {
                    Ok(warning) => {
                        if let Some(warning) = warning {
                            warnings
                                .push(trf("msg.backup_warning", &[("error", warning.to_string())]));
                        }
                        if mixed {
                            let eol = d.docs[side].eol.label();
                            unified.push(format!("{} ({eol})", card.item.rel_path()));
                        }
                        saved.push((f, side));
                        d.docs[side].modified = false;
                        card.item.exists[side] = !d.absent[side];
                        d.stamps[side] = stamp(&path);
                        d.digests[side] = digest(&path);
                    }
                    Err(e) => errors.push(format!("{}: {e}", path.display())),
                }
            }
        }
        if !saved.is_empty() {
            // Undoing a saved copy changes the file again.
            for u in &mut self.undo {
                if saved.contains(&(u.file, u.side)) {
                    u.modified = true;
                }
            }
            let mut files: Vec<usize> = saved.iter().map(|&(f, _)| f).collect();
            files.dedup();
            for &f in &files {
                self.cancel_refill(f);
            }
            self.saved = true;
            self.status = trf("diffs.saved", &[("n", files.len().to_string())]);
            if !unified.is_empty() {
                let files = unified.join(", ");
                let note = trf("diffs.eol_unified", &[("files", files)]);
                self.status = format!("{} · {note}", self.status);
            }
            if !warnings.is_empty() {
                self.status = format!("{} · {}", self.status, warnings.join(" · "));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            anyhow::bail!(errors.join("\n"))
        }
    }

    pub fn focus_search(&mut self) {
        self.focus_search = true;
    }

    pub fn expand_all(&mut self, open: bool) {
        for c in &mut self.cards {
            c.open = open;
        }
        self.stale = true;
    }

    fn shown(&self, f: usize) -> bool {
        if let Some(want) = self.kind_filter {
            let item = &self.cards[f].item;
            match want {
                // Folder rows never carry these; keep content-differing files so open-card
                // hunks (e.g. 3-way Conflict) can still be listed and filtered.
                ChangeKind::Conflict | ChangeKind::Moved | ChangeKind::Ambiguous => {
                    if item.status != crate::core::folder::CmpStatus::Different {
                        return false;
                    }
                }
                _ => {
                    let Some(kind) = change_explorer::kind_from_folder_item(
                        item.status,
                        &item.exists[..self.n()],
                    ) else {
                        return false;
                    };
                    if kind != want {
                        return false;
                    }
                }
            }
        }
        let q = self.search.trim();
        q.is_empty()
            || self.cards[f]
                .item
                .rel_path()
                .to_lowercase()
                .contains(&q.to_lowercase())
    }

    /// Session-scoped entries for the files currently listed (search + kind filter applied).
    ///
    /// Open cards also contribute hunk-level entries from their loaded compares. Entries are
    /// rebuilt each frame; cross-edit stale/remap uses [`change_explorer::remap_text_hunk_entry`].
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn change_entries(&self) -> Vec<ChangeEntry> {
        let n = self.n();
        let mut out = Vec::new();
        for f in 0..self.cards.len() {
            if !self.shown(f) {
                continue;
            }
            let item = &self.cards[f].item;
            let rel = item.rel_path();
            if let Some(e) =
                change_explorer::folder_file_entry(&rel, item.status, &item.exists[..n], f)
            {
                if self.kind_filter.is_none_or(|want| want == e.kind) {
                    out.push(e);
                }
            }
            let card = &self.cards[f];
            if !card.open {
                continue;
            }
            let Some(d) = card.diffs() else {
                continue;
            };
            for &(block, _) in &d.hunks {
                let kind = change_explorer::kind_from_block(&d.result, block);
                if self.kind_filter.is_some_and(|want| want != kind) {
                    continue;
                }
                let (_, kind_label) = html_report::kind(&d.result, block);
                let ranges = d.result.blocks[block]
                    .ranges
                    .iter()
                    .take(n)
                    .map(html_report::line_range)
                    .collect::<Vec<_>>()
                    .join("  ↔  ");
                let summary = format!("{kind_label} · {ranges}");
                out.push(change_explorer::text_hunk_entry(&rel, block, kind, summary));
            }
        }
        out
    }

    /// Maps a difference block index to its hunk row ordinal (`hunks[i].0 == block`).
    fn block_to_hunk(d: &Diffs, block: usize) -> Option<usize> {
        d.hunks.iter().position(|(b, _)| *b == block)
    }

    pub fn open_goto_location(&mut self) {
        self.goto_location = Some(String::new());
    }

    /// Clears search/kind filters so Goto can reveal a card that was filtered out.
    fn clear_location_filters(&mut self) {
        if !self.search.is_empty() || self.kind_filter.is_some() {
            self.search.clear();
            self.kind_filter = None;
            self.stale = true;
            self.listed_selection = None;
        }
    }

    /// Applies a shareable change location inside this All Differences tab.
    pub fn apply_change_location(&mut self, loc: &ChangeLocation) -> Result<(), &'static str> {
        self.clear_location_filters();
        match loc {
            ChangeLocation::FolderFile { file } => {
                let f = self.find_file(file)?;
                self.reveal(f);
                Ok(())
            }
            ChangeLocation::TextHunk { file, block } => {
                let f = self.find_file(file)?;
                if matches!(self.cards[f].body, Body::Loading) {
                    self.wait_for(f, At::First, true);
                    if let Some(p) = &mut self.pending {
                        p.block = Some(*block);
                    }
                    return Ok(());
                }
                let h = self.resolve_hunk(f, *block)?;
                let rel = self.cards[f].item.rel_path();
                self.show_file(&rel, Some(h));
                Ok(())
            }
            ChangeLocation::BinaryRange { file, .. }
            | ChangeLocation::TableRecord { file, .. }
            | ChangeLocation::StructuredPath { file, .. } => {
                // Reveal the file card; binary/table/tree detail needs the opened viewer.
                let f = self.find_file(file)?;
                self.reveal(f);
                Ok(())
            }
        }
    }

    fn find_file(&self, file: &str) -> Result<usize, &'static str> {
        let want = file.replace('\\', "/");
        let base = std::path::Path::new(&want)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|_| !want.contains('/'));
        let matches: Vec<usize> = self
            .cards
            .iter()
            .enumerate()
            .filter_map(|(f, c)| {
                let rel = c.item.rel_path().replace('\\', "/");
                (rel == want || base.is_some_and(|b| rel == b || rel.ends_with(&format!("/{b}"))))
                    .then_some(f)
            })
            .collect();
        match matches.as_slice() {
            [f] => Ok(*f),
            [] => Err("msg.change_location_not_found"),
            many => many
                .iter()
                .copied()
                .find(|&f| self.cards[f].item.rel_path().replace('\\', "/") == want)
                .ok_or("msg.change_location_not_found"),
        }
    }

    fn resolve_hunk(&self, f: usize, block: usize) -> Result<usize, &'static str> {
        let rel = self.cards[f].item.rel_path();
        let Some(d) = self.cards[f].diffs() else {
            return Err("msg.change_location_not_found");
        };
        let block =
            change_explorer::resolve_text_hunk_block_filtered(&rel, block, &d.result, |b| {
                Self::block_to_hunk(d, b).is_some()
            })?;
        Self::block_to_hunk(d, block).ok_or("msg.change_location_not_found")
    }

    fn goto_location_dialog(&mut self, ui: &Ui) {
        let Some(mut text) = self.goto_location.take() else {
            return;
        };
        let (mut keep, mut run) = (true, false);
        widgets::modal(ui.ctx(), self.id.with("goto_location")).show(ui.ctx(), |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::SMALL);
            let covered = egui::Popup::is_any_open(ui.ctx());
            let keys = (!covered).then(|| widgets::DialogKeys::begin(ui));
            let moved = keys.as_ref().is_some_and(widgets::DialogKeys::moved);
            let close = widgets::dialog_title_close(ui, tr("dlg.goto_location"));
            keep &= !close.clicked();
            widgets::dialog_hint(ui, tr("hint.goto_location"));
            let r = ui
                .add(
                    egui::TextEdit::singleline(&mut text)
                        .hint_text("oxidemerge:v1:file:…")
                        .desired_width(f32::INFINITY),
                )
                .accessible_name(tr("dlg.goto_location"));
            if !moved && r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                run = true;
            }
            widgets::dialog_footer(ui, |ui| {
                let ok = widgets::primary_button(ui, tr("btn.ok"));
                let cancel = widgets::secondary_button(ui, tr("btn.cancel"));
                run |= ok.clicked();
                if cancel.clicked() || (!covered && ui.input(|i| i.key_pressed(Key::Escape))) {
                    keep = false;
                }
                if let Some(keys) = keys {
                    keys.end(ui.ctx(), &[&r, &ok, &cancel, &close]);
                }
            });
        });
        if run {
            match change_explorer::parse_location(text.trim()) {
                Ok(loc) => {
                    if let Err(msg) = self.apply_change_location(&loc) {
                        self.status = tr(msg).to_string();
                        self.goto_location = Some(text);
                    }
                }
                Err(_) => {
                    self.status = tr("msg.change_location_not_found").to_string();
                    self.goto_location = Some(text);
                }
            }
        } else if keep {
            self.goto_location = Some(text);
        }
    }

    /// Drops word-diff cell caches rebuilt when the tab is drawn again.
    pub(crate) fn release_recomputable_caches(&mut self) {
        self.cells.clear();
    }

    /// Whether hunk `h` of file `f` belongs under the current kind filter.
    fn hunk_matches_filter(&self, f: usize, h: usize) -> bool {
        let Some(want) = self.kind_filter else {
            return true;
        };
        match want {
            // File-level filters already applied in `shown`.
            ChangeKind::Modified | ChangeKind::Added | ChangeKind::Removed => true,
            ChangeKind::Conflict | ChangeKind::Moved | ChangeKind::Ambiguous => {
                let Some(d) = self.cards[f].diffs() else {
                    return true;
                };
                let Some(&(block, _)) = d.hunks.get(h) else {
                    return false;
                };
                change_explorer::kind_from_block(&d.result, block) == want
            }
        }
    }

    fn rebuild(&mut self, row_h: f32) {
        if self.stale {
            self.lines.clear();
            for f in 0..self.cards.len() {
                if !self.shown(f) {
                    continue;
                }
                self.lines.push(Line::File(f));
                let card = &self.cards[f];
                if card.open {
                    match card.diffs() {
                        Some(d) if !d.hunks.is_empty() => {
                            let mut any = false;
                            for (h, (_, rows)) in d.hunks.iter().enumerate() {
                                if !self.hunk_matches_filter(f, h) {
                                    continue;
                                }
                                any = true;
                                self.lines.push(Line::Hunk(f, h));
                                self.lines.extend(rows.clone().map(|r| Line::Row(f, r)));
                            }
                            if !any {
                                self.lines.push(Line::Note(f));
                            }
                        }
                        _ => self.lines.push(Line::Note(f)),
                    }
                }
                self.lines.push(Line::Gap);
            }
        } else if self.row_h == row_h && self.grow == crate::ui::theme::grow() {
            return;
        }
        self.stale = false;
        self.row_h = row_h;
        self.grow = crate::ui::theme::grow();
        let (file_h, hunk_h, note_h) = (file_h(), hunk_h(), note_h());
        self.tops.clear();
        let mut y = 0.0;
        for l in &self.lines {
            self.tops.push(y);
            y += match l {
                Line::File(_) => file_h,
                Line::Hunk(..) => hunk_h,
                Line::Row(..) => row_h,
                Line::Note(_) => note_h,
                Line::Gap => GAP_H,
            };
        }
        self.height = y;
    }

    // ---------- moving between differences ----------

    /// Where next and previous stop, in order: every difference of the files listed, and the
    /// files still being read (`None`), which they wait for rather than pass over.
    fn stops(&self) -> Vec<(usize, Option<usize>)> {
        let mut out = Vec::new();
        for f in 0..self.cards.len() {
            if !self.shown(f) {
                continue;
            }
            let card = &self.cards[f];
            if matches!(card.body, Body::Loading) {
                out.push((f, None));
            }
            for h in 0..card.hunk_count() {
                if self.hunk_matches_filter(f, h) {
                    out.push((f, Some(h)));
                }
            }
        }
        out
    }

    fn select(&mut self, target: (usize, usize)) {
        self.current = Some(target);
        self.pending = None;
        self.status.clear();
    }

    fn go(&mut self, target: (usize, usize)) {
        self.select(target);
        if !self.cards[target.0].open {
            self.cards[target.0].open = true;
            self.stale = true;
        }
        self.scroll_to = Some(Line::Hunk(target.0, target.1));
    }

    /// Goes to a stop: a difference, or a file still being read, which opens once read.
    fn go_stop(&mut self, stop: (usize, Option<usize>), forward: bool) {
        match stop {
            (f, Some(h)) => self.go((f, h)),
            (f, None) => self.wait_for(f, if forward { At::First } else { At::Last }, forward),
        }
    }

    fn wait_for(&mut self, file: usize, at: At, forward: bool) {
        self.current = None;
        self.pending = Some(Pending {
            file,
            at,
            forward,
            steps: 0,
            block: None,
        });
        self.scroll_to = Some(Line::File(file));
        let name = self.cards[file].item.rel_path();
        self.status = trf("diffs.waiting", &[("file", name)]);
    }

    /// Shows the file waited for once it is read: at its first (or last) difference, then the
    /// steps asked for meanwhile; or moves on past it when it has none to show.
    fn land_pending(&mut self) {
        let Some(p) = self.pending else {
            return;
        };
        if matches!(self.cards[p.file].body, Body::Loading) && self.loading.is_some() {
            return;
        }
        self.pending = None;
        self.status.clear();
        let n = self.cards[p.file].hunk_count();
        if n == 0 {
            if p.block.is_some() {
                // Goto was waiting for this card; do not step to another file.
                self.status = tr("msg.change_location_not_found").to_string();
                self.reveal(p.file);
            } else {
                self.step_past(p.file, p.forward);
            }
            return;
        }
        let h = if let Some(block) = p.block {
            match self.resolve_hunk(p.file, block) {
                Ok(h) => h,
                Err(msg) => {
                    self.status = tr(msg).to_string();
                    self.reveal(p.file);
                    return;
                }
            }
        } else {
            let picked = match p.at {
                At::First => self.first_matching_hunk(p.file),
                At::Last => self.last_matching_hunk(p.file),
                At::Nth(h) => {
                    let h = h.min(n - 1);
                    self.hunk_matches_filter(p.file, h)
                        .then_some(h)
                        .or_else(|| self.first_matching_hunk(p.file))
                }
            };
            match picked {
                Some(h) => h,
                None => {
                    self.step_past(p.file, p.forward);
                    return;
                }
            }
        };
        self.go((p.file, h));
        for _ in 0..p.steps.unsigned_abs() {
            self.step(p.steps > 0);
        }
    }

    /// Goes to the stop after (or before) every stop of file `f`.
    fn step_past(&mut self, f: usize, forward: bool) {
        let all = self.stops();
        let stop = if forward {
            all.iter().find(|s| s.0 > f)
        } else {
            all.iter().rev().find(|s| s.0 < f)
        };
        match stop {
            Some(&stop) => self.go_stop(stop, forward),
            None => self.status = self.none_left("diffs.no_more"),
        }
    }

    pub fn step(&mut self, forward: bool) {
        if let Some(p) = &mut self.pending {
            p.steps += if forward { 1 } else { -1 };
            return;
        }
        let all = self.stops();
        let current = self.current.map(|(f, h)| (f, Some(h)));
        let k = match current.and_then(|c| all.iter().position(|&x| x == c)) {
            Some(k) if forward => k + 1,
            Some(k) => k.wrapping_sub(1),
            None => {
                // From what is in view: the first difference at or below its top.
                // Where each difference is listed, or its file when collapsed.
                let mut pos = HashMap::new();
                for (i, &l) in self.lines.iter().enumerate() {
                    match l {
                        Line::File(f) => {
                            pos.insert((f, usize::MAX), i);
                        }
                        Line::Hunk(f, h) => {
                            pos.insert((f, h), i);
                        }
                        _ => {}
                    }
                }
                let at = |&(f, h): &(usize, Option<usize>)| {
                    h.and_then(|h| pos.get(&(f, h)))
                        .or_else(|| pos.get(&(f, usize::MAX)))
                        .copied()
                        .unwrap_or(0)
                };
                let i = all.partition_point(|x| at(x) < self.top_line);
                if forward {
                    i
                } else {
                    i.wrapping_sub(1)
                }
            }
        };
        match all.get(k) {
            Some(&t) => self.go_stop(t, forward),
            None => self.status = self.none_left("diffs.no_more"),
        }
    }

    pub fn first(&mut self) {
        self.pending = None;
        match self.stops().first() {
            Some(&t) => self.go_stop(t, true),
            None => self.status = self.none_left("report.no_diffs"),
        }
    }

    pub fn last(&mut self) {
        self.pending = None;
        match self.stops().last() {
            Some(&t) => self.go_stop(t, false),
            None => self.status = self.none_left("report.no_diffs"),
        }
    }

    /// "File 3 / 12 · Difference 2 / 5" for the selected difference, or the file waited for.
    fn position_label(&self) -> Option<String> {
        let f = self.current.map(|c| c.0).or(self.pending.map(|p| p.file))?;
        let shown: Vec<usize> = (0..self.cards.len()).filter(|&f| self.shown(f)).collect();
        let n = shown
            .iter()
            .position(|&x| x == f)
            .map_or("–".to_string(), |p| (p + 1).to_string());
        let mut label = trf(
            "nav.file_of",
            &[("n", n), ("total", shown.len().to_string())],
        );
        if let (Some((_, h)), Some(_)) = (self.current, self.cards.get(f)) {
            let total = self.matching_hunk_count(f);
            let n = self
                .matching_hunk_ordinal(f, h)
                .unwrap_or(h + 1)
                .to_string();
            label.push_str(" · ");
            label.push_str(&trf(
                "nav.diff_of",
                &[("n", n), ("total", total.to_string())],
            ));
        }
        Some(label)
    }

    /// Selected file card and hunk ordinal for shareable change locations.
    pub fn current_change_anchor(&self) -> Option<(usize, usize)> {
        self.current
    }

    pub fn file_rel(&self, f: usize) -> Option<String> {
        self.cards.get(f).map(|c| c.item.rel_path())
    }

    /// Difference block index for hunk ordinal `h` of file card `f` (`hunks[h].0`).
    pub fn block_at(&self, f: usize, h: usize) -> Option<usize> {
        self.cards
            .get(f)?
            .diffs()?
            .hunks
            .get(h)
            .map(|(block, _)| *block)
    }

    /// The file now selected, once each time it changes, for the folder compare to select.
    pub fn take_moved_to(&mut self) -> Option<String> {
        let f = self.current.map(|c| c.0).or(self.pending.map(|p| p.file))?;
        let rel = self.cards.get(f)?.item.rel_path();
        (self.synced.as_ref() != Some(&rel)).then(|| {
            self.synced = Some(rel.clone());
            rel
        })
    }

    /// Selects file `rel` at its difference `at` (or the first), when it is listed; it waits
    /// for the file while it is still being read.
    pub fn show_file(&mut self, rel: &str, at: Option<usize>) {
        let Some(f) = self.cards.iter().position(|c| c.item.rel_path() == rel) else {
            return;
        };
        self.synced = Some(rel.to_string());
        if !self.shown(f) {
            return;
        }
        let n = self.cards[f].hunk_count();
        if matches!(self.cards[f].body, Body::Loading) {
            self.wait_for(f, at.map_or(At::First, At::Nth), true);
        } else if n > 0 {
            let h = at
                .map(|h| h.min(n - 1))
                .filter(|&h| self.hunk_matches_filter(f, h))
                .or_else(|| self.first_matching_hunk(f));
            match h {
                Some(h) => self.go((f, h)),
                None => self.reveal(f),
            }
        } else {
            self.reveal(f);
        }
    }

    /// Why there is no difference to move to: `key`, unless files are still being compared.
    fn none_left(&self, key: &'static str) -> String {
        tr(if self.loading.is_some() {
            "msg.comparing"
        } else {
            key
        })
        .into()
    }

    fn first_matching_hunk(&self, f: usize) -> Option<usize> {
        (0..self.cards[f].hunk_count()).find(|&h| self.hunk_matches_filter(f, h))
    }

    fn last_matching_hunk(&self, f: usize) -> Option<usize> {
        (0..self.cards[f].hunk_count())
            .rev()
            .find(|&h| self.hunk_matches_filter(f, h))
    }

    /// How many hunks of file `f` pass the current kind filter.
    fn matching_hunk_count(&self, f: usize) -> usize {
        (0..self.cards[f].hunk_count())
            .filter(|&h| self.hunk_matches_filter(f, h))
            .count()
    }

    /// 1-based ordinal of hunk `h` among filter-matching hunks of file `f`.
    fn matching_hunk_ordinal(&self, f: usize, h: usize) -> Option<usize> {
        self.hunk_matches_filter(f, h)
            .then(|| (0..=h).filter(|&i| self.hunk_matches_filter(f, i)).count())
    }

    /// Drops or remaps `current` when the kind filter hides the selected hunk.
    fn clamp_current_to_filter(&mut self) {
        let Some((f, h)) = self.current else {
            return;
        };
        if f < self.cards.len() && self.shown(f) && self.hunk_matches_filter(f, h) {
            return;
        }
        self.current = (f < self.cards.len() && self.shown(f))
            .then(|| self.first_matching_hunk(f).map(|h| (f, h)))
            .flatten();
    }

    fn reveal(&mut self, f: usize) {
        if !self.cards[f].open {
            self.cards[f].open = true;
            self.stale = true;
        }
        self.current = self.first_matching_hunk(f).map(|h| (f, h));
        self.pending = None;
        self.status.clear();
        self.scroll_to = Some(Line::File(f));
    }

    // ---------- merging ----------

    /// Copies the selected difference to the right (from the left side), or to the left.
    pub fn copy_current(&mut self, to_right: bool) {
        let Some((f, h)) = self.current else { return };
        let (from, to) = match (self.n(), to_right) {
            (2, true) => (0, 1),
            (2, false) => (1, 0),
            (_, true) => (0, 1),
            (_, false) => (2, 1),
        };
        self.copy_hunk(f, h, from, to);
    }

    fn copy_hunk(&mut self, f: usize, h: usize, from: usize, to: usize) {
        if !self.writable(to) {
            self.status = tr("msg.readonly").into();
            return;
        }
        if !self.ready(f) {
            return;
        }
        let Some(d) = self.cards[f].diffs() else {
            return;
        };
        let Some(&(b, _)) = d.hunks.get(h) else {
            return;
        };
        if !copy_changes(d, b, from, to) {
            return;
        }
        let blk = &d.result.blocks[b];
        let new = d.docs[from].lines[blk.ranges[from].clone()].to_vec();
        let at = blk.ranges[to].clone();
        self.change(f, from, to, at, new, false);
        let left = self.cards[f].hunk_count();
        self.current = (left > 0).then_some((f, h.min(left.saturating_sub(1))));
        self.clamp_current_to_filter();
    }

    /// Makes side `to` of file `f` the same as side `from`, written the same way too.
    fn copy_file(&mut self, f: usize, from: usize, to: usize) {
        if !self.writable(to) {
            self.status = tr("msg.readonly").into();
            return;
        }
        if !self.ready(f) {
            return;
        }
        let Some(d) = self.cards[f].diffs() else {
            return;
        };
        let new = d.docs[from].lines.clone();
        let at = 0..d.docs[to].lines.len();
        self.change(f, from, to, at, new, true);
        if self.current.is_some_and(|(cf, _)| cf == f) {
            self.current = (self.cards[f].hunk_count() > 0).then_some((f, 0));
            self.clamp_current_to_filter();
        }
    }

    /// Replaces lines `at` of side `to` with `new`, copied from side `from`.
    fn change(
        &mut self,
        f: usize,
        from: usize,
        to: usize,
        at: Range<usize>,
        new: Vec<String>,
        whole: bool,
    ) {
        if !self.writable(to)
            || crate::core::unpacker::find(&self.dopts, &self.cards[f].item.path(&self.roots[to]))
                .is_some()
            || self.cards[f].diffs().is_some_and(|d| d.docs[to].read_only)
        {
            self.status = tr("msg.readonly").into();
            return;
        }

        let Body::Diffs(d) = &mut self.cards[f].body else {
            return;
        };
        let new_len = new.len();
        let old: Vec<String> = d.docs[to].lines.splice(at.clone(), new).collect();
        self.undo.push(Undo {
            file: f,
            side: to,
            at: at.start,
            new_len,
            old,
            modified: d.docs[to].modified,
            absent: d.absent[to],
            format: format_of(&d.docs[to]),
        });
        // A new file is written like the one it is copied from.
        if !d.absent[from] && (whole || d.absent[to]) {
            let f = format_of(&d.docs[from]);
            set_format(&mut d.docs[to], f);
        }
        d.absent[to] = d.absent[from] && d.docs[to].lines.is_empty();
        d.docs[to].modified = true;
        d.recompute(&self.dopts);
        self.forget_cells(f);
        self.status.clear();
        self.stale = true;
    }

    pub fn undo(&mut self) {
        let Some(u) = self.undo.pop() else { return };
        if self.ensure_loaded(u.file) != Some(true) {
            let file = self.cards[u.file].item.rel_path();
            self.status = trf("diffs.undo_lost", &[("file", file)]);
            return;
        }
        let Body::Diffs(d) = &mut self.cards[u.file].body else {
            return;
        };
        let doc = &mut d.docs[u.side];
        if u.at + u.new_len > doc.lines.len() {
            let file = self.cards[u.file].item.rel_path();
            self.status = trf("diffs.undo_lost", &[("file", file)]);
            return;
        }
        doc.lines.splice(u.at..u.at + u.new_len, u.old);
        doc.modified = u.modified;
        set_format(doc, u.format);
        d.absent[u.side] = u.absent;
        d.recompute(&self.dopts);
        let n = d.hunks.len();
        self.current = (n > 0).then_some((u.file, 0));
        self.clamp_current_to_filter();
        self.scroll_to = Some(Line::File(u.file));
        self.forget_cells(u.file);
        self.status.clear();
        self.stale = true;
    }

    fn open_file(&mut self, f: usize) {
        if self.cards[f].modified() {
            self.status = tr("diffs.unsaved").into();
            return;
        }
        let it = &self.cards[f].item;
        let n = self.n();
        let rel = it.rel_path();
        let descriptions = (0..n)
            .map(|s| {
                let root = self.display_roots.get(s).filter(|_| self.read_only[s])?;
                Some(format!("{root}/{rel}"))
            })
            .collect();
        self.open_request = Some(FolderAction::OpenFiles {
            paths: self.roots.iter().map(|r| it.path(r)).collect(),
            missing: (0..n).map(|s| !it.exists[s]).collect(),
            read_only: self.read_only.clone(),
            descriptions,
            kind: None,
            rel,
            rules: self.rules.clone(),
            snapshot_options: self.snapshot_options.clone().map(Box::new),
        });
    }

    // ---------- UI ----------

    pub fn ui(&mut self, ui: &mut Ui, cfg: &Config, colors: &Colors) {
        self.frame += 1;
        self.poll();
        self.check_disk();
        self.trim_memory();
        if self.cells.len() >= CELL_CACHE {
            self.cells.clear();
        }
        if self.loading.is_some() || !self.refills.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        } else if ui.ctx().input(|i| i.focused) && self.watched().next().is_some() {
            ui.ctx().request_repaint_after(DISK_CHECK);
        }
        self.toolbar(ui, cfg);
        egui::Panel::left(widgets::remembered("all_differences_files"))
            .resizable(true)
            .default_size(260.0)
            .size_range(160.0..=520.0)
            .frame(
                egui::Frame::new()
                    .fill(pal(ui).frame_background)
                    .inner_margin(egui::Margin::same(theme::space::MD)),
            )
            .show(ui, |ui| {
                self.file_list(ui);
            });
        if self.cards.is_empty() {
            widgets::empty_state(
                ui,
                widgets::StateMark::Icon(Icon::File),
                tr("diffs.empty"),
                None,
                pal(ui).text_dim,
                |_| {},
            );
            return;
        }
        self.cards_ui(ui, cfg, colors);
        self.goto_location_dialog(ui);
    }

    fn toolbar(&mut self, ui: &mut Ui, cfg: &Config) {
        let n = self.n();
        let cur = self.current.is_some();
        let mut refresh = false;
        widgets::toolbar(ui, |ui| {
            // Grouped and captioned as the text view's toolbar is.
            let wide = ui.available_width() > 1250.0;
            let caption = |k: &'static str| wide.then(|| tr(k));
            widgets::tool_group(ui, None, |ui| {
                if widgets::ghost_icon_button(ui, Icon::Refresh, tr("cmd.refresh"))
                    .on_hover_text(Cmd::Refresh.shown_key())
                    .clicked()
                {
                    refresh = true;
                }
                if widgets::icon_button(ui, Icon::ExpandAll, tr("cmd.expand_all")).clicked() {
                    self.expand_all(true);
                }
                if widgets::icon_button(ui, Icon::CollapseAll, tr("cmd.collapse_all")).clicked() {
                    self.expand_all(false);
                }
            });
            widgets::tool_group(ui, caption("toolbar.differences"), |ui| {
                if widgets::icon_button(ui, Icon::First, &Cmd::FirstDiff.tip()).clicked() {
                    self.first();
                }
                if widgets::icon_button_hint(
                    ui,
                    Icon::Prev,
                    &Cmd::PrevDiff.tip(),
                    tr("tip.nav_all_diffs"),
                )
                .clicked()
                {
                    self.step(false);
                }
                if widgets::icon_button_hint(
                    ui,
                    Icon::Next,
                    &Cmd::NextDiff.tip(),
                    tr("tip.nav_all_diffs"),
                )
                .clicked()
                {
                    self.step(true);
                }
                if widgets::icon_button(ui, Icon::Last, &Cmd::LastDiff.tip()).clicked() {
                    self.last();
                }
            });
            widgets::tool_group(ui, caption("toolbar.copy"), |ui| {
                let (right_tip, left_tip) = if n == 2 {
                    (Cmd::CopyRight.tip(), Cmd::CopyLeft.tip())
                } else {
                    (
                        tr("cmd.copy_from_left").to_string(),
                        tr("cmd.copy_from_right").to_string(),
                    )
                };
                let (to_right, to_left) = if n == 2 { (1, 0) } else { (1, 1) };
                if widgets::icon_button_enabled(
                    ui,
                    cur && self.writable(to_right),
                    Icon::CopyRight,
                    &right_tip,
                )
                .clicked()
                {
                    self.copy_current(true);
                }
                if widgets::icon_button_enabled(
                    ui,
                    cur && self.writable(to_left),
                    Icon::CopyLeft,
                    &left_tip,
                )
                .clicked()
                {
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
                    self.is_modified(),
                    Icon::File,
                    &Cmd::Save.tip(),
                )
                .clicked()
                {
                    if let Err(e) = self.save_modified() {
                        self.error = Some(e.to_string());
                    }
                }
            });
        });
        if refresh {
            self.refresh(cfg);
        }
    }

    fn file_list(&mut self, ui: &mut Ui) -> egui::scroll_area::ScrollAreaOutput<()> {
        let p = pal(ui);
        let n = self.n();
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(tr("report.files"))
                    .font(theme::semibold(theme::size::dense()))
                    .color(p.text),
            );
            // Count listed files (search/kind filter), not explorer entries (which include hunks).
            let shown = (0..self.cards.len()).filter(|&f| self.shown(f)).count();
            let total = self.cards.len();
            let count = if shown == total {
                total.to_string()
            } else {
                format!("{shown}/{total}")
            };
            ui.label(egui::RichText::new(count).color(p.text_dim));
        });
        if self.stopped {
            ui.add_space(f32::from(theme::space::XS));
            ui.label(
                egui::RichText::new(tr("diffs.stopped"))
                    .size(theme::size::small())
                    .color(p.warning),
            );
        }
        ui.add_space(f32::from(theme::space::SM));
        let hint = widgets::with_key(tr("report.search"), Cmd::Find.key());
        let search = widgets::search_edit(ui, &mut self.search, &hint, ui.available_width() - 56.0);
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
            widgets::select_all(ui.ctx(), search.id, &self.search);
        }
        if search.changed() {
            self.stale = true;
            self.listed_selection = None;
        }
        ui.add_space(f32::from(theme::space::XS));
        ui.horizontal_wrapped(|ui| {
            let chip = |ui: &mut Ui, label: &str, active: bool| {
                let p = pal(ui);
                let fill = if active {
                    p.accent.gamma_multiply(0.25)
                } else {
                    Color32::TRANSPARENT
                };
                let stroke = if active { p.accent } else { p.border };
                let text = if active { p.accent } else { p.text_dim };
                ui.add(
                    egui::Button::new(
                        egui::RichText::new(label)
                            .color(text)
                            .size(theme::size::small()),
                    )
                    .fill(fill)
                    .stroke(Stroke::new(1.0, stroke)),
                )
                .clicked()
            };
            if chip(
                ui,
                tr("change_explorer.filter_all"),
                self.kind_filter.is_none(),
            ) {
                self.kind_filter = None;
                self.stale = true;
                self.listed_selection = None;
                self.clamp_current_to_filter();
            }
            // Folder adapters produce Modified/Added/Removed; Conflict comes from open-card
            // 3-way hunks. Moved/Ambiguous stay off until a viewer adapter emits them.
            let mut kinds = vec![ChangeKind::Modified, ChangeKind::Added, ChangeKind::Removed];
            if self.n() == 3 {
                kinds.push(ChangeKind::Conflict);
            }
            for kind in kinds {
                if chip(ui, tr(kind.label_key()), self.kind_filter == Some(kind)) {
                    self.kind_filter = Some(kind);
                    self.stale = true;
                    self.listed_selection = None;
                    self.clamp_current_to_filter();
                }
            }
        });
        ui.add_space(f32::from(theme::space::SM));
        let listed: Vec<usize> = (0..self.cards.len()).filter(|&f| self.shown(f)).collect();
        let current_file = self
            .current
            .map(|(f, _)| f)
            .or(self.pending.map(|p| p.file));
        let reveal = if current_file != self.listed_selection {
            self.listed_selection = current_file;
            current_file.and_then(|f| listed.iter().position(|&index| index == f))
        } else {
            None
        };
        let mut clicked = None;
        // Use the same spacing for the virtual row positions and the rows themselves.
        let spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let area = egui::ScrollArea::vertical()
            .id_salt(self.id.with("list"))
            .auto_shrink(false)
            .animated(false)
            .show_rows(ui, list_row_h(), listed.len(), |ui, range| {
                if let Some(row) = reveal {
                    // show_rows positions this child at the first virtual row in range.
                    let top =
                        ui.max_rect().top() + (row as f32 - range.start as f32) * list_row_h();
                    let rect = Rect::from_min_size(
                        pos2(ui.max_rect().left(), top),
                        vec2(1.0, list_row_h()),
                    );
                    ui.scroll_to_rect(rect, None);
                    ui.ctx().request_repaint();
                }
                for &f in &listed[range] {
                    let count = match &self.cards[f].body {
                        Body::Loading => "…".to_string(),
                        Body::Note(..) => "–".to_string(),
                        Body::Diffs(_) => self.matching_hunk_count(f).to_string(),
                    };
                    let card = &self.cards[f];
                    let (rect, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), list_row_h()),
                        Sense::click(),
                    );
                    let painter = ui.painter_at(rect);
                    let selected = current_file == Some(f);
                    let fg = if selected { p.text_selected } else { p.text };
                    if selected {
                        painter.rect_filled(rect, theme::radius::SM, p.item_selected);
                    } else if resp.hovered() {
                        painter.rect_filled(rect, theme::radius::SM, p.item_hover);
                    }
                    let dot = card_color(&p, card, n);
                    painter.circle_filled(pos2(rect.left() + 10.0, rect.center().y), 3.5, dot);
                    let count_g = painter.layout_no_wrap(
                        count,
                        FontId::proportional(theme::size::small()),
                        p.text_dim,
                    );
                    let right = rect.right() - 8.0 - count_g.size().x;
                    painter.galley(
                        pos2(right, rect.center().y - count_g.size().y / 2.0),
                        count_g,
                        p.text_dim,
                    );
                    let mut name = card.item.name.clone();
                    if card.modified() {
                        name.insert_str(0, "● ");
                    }
                    let name_rect = Rect::from_min_max(
                        pos2(rect.left() + 20.0, rect.top()),
                        pos2(right - 6.0, rect.bottom()),
                    );
                    let mut job = LayoutJob::default();
                    job.append(
                        &name,
                        0.0,
                        TextFormat::simple(FontId::proportional(theme::size::dense()), fg),
                    );
                    if !card.item.rel_dir.is_empty() {
                        job.append(
                            &card.item.rel_dir,
                            8.0,
                            TextFormat::simple(
                                FontId::proportional(theme::size::caption()),
                                p.text_dim,
                            ),
                        );
                    }
                    job.wrap = one_line(name_rect.width());
                    let g = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    painter.galley(
                        pos2(name_rect.left(), rect.center().y - g.size().y / 2.0),
                        g,
                        fg,
                    );
                    if resp
                        .on_hover_text(card.item.rel_path())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        clicked = Some(f);
                    }
                }
            });
        ui.spacing_mut().item_spacing.y = spacing;
        if let Some(f) = clicked {
            self.reveal(f);
        }
        area
    }

    fn cards_ui(&mut self, ui: &mut Ui, cfg: &Config, colors: &Colors) {
        let p = pal(ui);
        let mono = FontId::monospace(cfg.code_px());
        let row_h = (ui.fonts_mut(|f| f.row_height(&mono)) + 3.0).round();
        let look = Look {
            mono: &mono,
            char_w: ui.fonts_mut(|f| f.glyph_width(&mono, '0')),
            colors,
            tab: cfg.tab_size.max(1),
        };
        self.rebuild(row_h);
        let n = self.n();

        // Side names and roots above the cards, with padding so the first card is not flush.
        let head = egui::Frame::new()
            .fill(p.frame_background)
            .inner_margin(Margin::symmetric(theme::space::LG, theme::space::SM))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.columns(n, |cols| {
                    for (s, col) in cols.iter_mut().enumerate() {
                        let color = widgets::side_color(col, s, n);
                        let root = self.display_roots.get(s).cloned().unwrap_or_default();
                        col.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            // A short accent mark, not a pill: the side color next to its name.
                            let (mark, _) = ui.allocate_exact_size(vec2(3.0, 14.0), Sense::hover());
                            ui.painter().rect_filled(mark, theme::radius::XS, color);
                            ui.label(
                                egui::RichText::new(side_name(s, n))
                                    .size(theme::size::small())
                                    .color(color)
                                    .strong(),
                            );
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&root)
                                        .size(theme::size::dense())
                                        .color(p.text_dim),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&root);
                        });
                    }
                });
            });
        let head_rect = head.response.rect;
        ui.painter().hline(
            head_rect.x_range(),
            head_rect.bottom() - 0.5,
            Stroke::new(1.0_f32, p.border),
        );
        ui.add_space(theme::space::MD as f32);

        let mut area = egui::ScrollArea::vertical()
            .id_salt(self.id.with("cards"))
            .auto_shrink(false);
        if let Some(target) = self.scroll_to.take() {
            if let Some(i) = self.lines.iter().position(|&l| l == target) {
                area = area.vertical_scroll_offset((self.tops[i] - file_h()).max(0.0));
            }
        }
        let mut act: Option<Act> = None;
        let found = &mut act;
        area.show_viewport(ui, |ui, view| {
            let width = ui.available_width();
            ui.set_min_height(self.height);
            ui.set_min_width(width);
            let origin = ui.max_rect().min;
            let first = self
                .tops
                .partition_point(|&t| t <= view.min.y)
                .saturating_sub(1);
            self.top_line = first;
            let end = first + self.tops[first..].partition_point(|&t| t <= view.max.y);
            // The text and word differences of what is in view, before painting it.
            for i in first..end {
                match self.lines[i] {
                    Line::File(f) | Line::Hunk(f, _) | Line::Note(f) => {
                        self.cards[f].seen = self.frame;
                    }
                    Line::Row(f, r) => {
                        self.cards[f].seen = self.frame;
                        match self.cards[f].diffs() {
                            Some(d) if d.loaded() => self.ensure_cells(f, r),
                            Some(_) => self.refill(f),
                            None => {}
                        }
                    }
                    Line::Gap => {}
                }
            }
            if self.stale {
                // A file changed on disk while being read again; lay it out next frame.
                ui.ctx().request_repaint();
                return;
            }
            for i in first..end {
                let top = self.tops[i];
                let bottom = self.tops.get(i + 1).copied().unwrap_or(self.height);
                let rect = Rect::from_min_max(
                    pos2(origin.x + 12.0, origin.y + top),
                    pos2(origin.x + width - 12.0, origin.y + bottom),
                );
                let a = match self.lines[i] {
                    Line::File(f) => self.file_header(ui, rect, f),
                    Line::Hunk(f, h) => self.hunk_header(ui, rect, f, h),
                    Line::Row(f, r) => self.row(ui, rect, i, (f, r), &look),
                    Line::Note(f) => {
                        self.note(ui, rect, f);
                        None
                    }
                    Line::Gap => {
                        // Close an open card that ended on a row or hunk with the same
                        // rounded bottom a note uses. A collapsed file or a note already
                        // has its own bottom edge.
                        if matches!(
                            i.checked_sub(1).map(|j| self.lines[j]),
                            Some(Line::Row(..) | Line::Hunk(..))
                        ) {
                            paint_card_bottom_cap(ui, rect, &p);
                        }
                        None
                    }
                };
                if found.is_none() {
                    *found = a;
                }
            }
        });
        match act {
            Some(Act::Toggle(f)) => {
                self.cards[f].open ^= true;
                self.stale = true;
            }
            Some(Act::Select(f, h)) => self.select((f, h)),
            Some(Act::Copy(f, h, from, to)) => {
                self.select((f, h));
                self.copy_hunk(f, h, from, to);
            }
            Some(Act::CopyFile(f, from, to)) => self.copy_file(f, from, to),
            Some(Act::Open(f)) => self.open_file(f),
            Some(Act::Discard(f)) => self.discard(f),
            None => {}
        }
    }

    fn file_header(&self, ui: &mut Ui, rect: Rect, f: usize) -> Option<Act> {
        let p = pal(ui);
        let card = &self.cards[f];
        let n = self.n();
        let resp = ui.interact(rect, self.id.with(("file", f)), Sense::click());
        let painter = ui.painter();
        let fill = if resp.hovered() {
            p.frame_background.blend(p.item_hover)
        } else {
            p.frame_background
        };
        let r = theme::radius::MD;
        painter.rect(
            rect,
            egui::CornerRadius {
                nw: r,
                ne: r,
                sw: if card.open { 0 } else { r },
                se: if card.open { 0 } else { r },
            },
            fill,
            Stroke::new(1.0_f32, p.border),
            egui::StrokeKind::Inside,
        );
        let c = pos2(rect.left() + 16.0, rect.center().y);
        let file_icon = theme::icon_px(15.0);
        let tri = if card.open {
            vec![
                c + vec2(-4.5, -2.5),
                c + vec2(4.5, -2.5),
                c + vec2(0.0, 3.5),
            ]
        } else {
            vec![
                c + vec2(-2.5, -4.5),
                c + vec2(3.5, 0.0),
                c + vec2(-2.5, 4.5),
            ]
        };
        painter.add(egui::Shape::convex_polygon(tri, p.text_dim, Stroke::NONE));
        icons::paint(
            painter,
            Rect::from_center_size(
                pos2(rect.left() + 28.5 + file_icon / 2.0, c.y),
                vec2(file_icon, file_icon),
            ),
            Icon::Text,
            card_color(&p, card, n),
        );

        // Buttons on the right, then what is known of the file before them.
        let buttons = Rect::from_min_max(
            pos2(rect.right() - 150.0, rect.top()),
            pos2(rect.right() - 6.0, rect.bottom()),
        );
        let mut act = None;
        let mut bui = ui.new_child(
            UiBuilder::new()
                .id_salt(("file_buttons", f))
                .max_rect(buttons)
                .layout(Layout::right_to_left(Align::Center)),
        );
        bui.spacing_mut().item_spacing.x = 2.0;
        if widgets::icon_button(&mut bui, Icon::Compare, tr("diffs.open")).clicked() {
            act = Some(Act::Open(f));
        }
        if card.modified()
            && widgets::icon_button(&mut bui, Icon::Refresh, tr("diffs.discard")).clicked()
        {
            act = Some(Act::Discard(f));
        }
        if n == 2 && card.diffs().is_some_and(|d| !d.same()) {
            let tip = tr("cmd.copy_all_left");
            if widgets::icon_button_enabled(&mut bui, self.writable(0), Icon::CopyAllLeft, tip)
                .clicked()
            {
                act = Some(Act::CopyFile(f, 1, 0));
            }
            let tip = tr("cmd.copy_all_right");
            if widgets::icon_button_enabled(&mut bui, self.writable(1), Icon::CopyAllRight, tip)
                .clicked()
            {
                act = Some(Act::CopyFile(f, 0, 1));
            }
        }
        let text_right = bui.min_rect().left() - 8.0;

        let mut summary = LayoutJob::default();
        let small = FontId::proportional(theme::size::small());
        match &card.body {
            Body::Loading => summary.append(
                tr("msg.comparing"),
                0.0,
                TextFormat::simple(small.clone(), p.text_dim),
            ),
            Body::Note(..) => {}
            Body::Diffs(d) => {
                let count = html_report::diff_count(d.hunks.len());
                summary.append(&count, 0.0, TextFormat::simple(small.clone(), p.text_dim));
                if n == 2 {
                    let st = d.stats;
                    let colors = crate::ui::theme::colors(ui.visuals().dark_mode);
                    for (v, sign, color) in [
                        (st.added, "+", colors.added_marker),
                        (st.removed, "−", colors.removed_marker),
                        (st.changed, "~", colors.modified),
                    ] {
                        if v > 0 {
                            summary.append(
                                &format!("{sign}{v}"),
                                8.0,
                                TextFormat::simple(theme::semibold(theme::size::small()), color),
                            );
                        }
                    }
                }
            }
        }
        let sg = ui.fonts_mut(|fonts| fonts.layout_job(summary));
        let sx = text_right - sg.size().x;
        let painter = ui.painter();
        painter.galley(pos2(sx, c.y - sg.size().y / 2.0), sg, p.text);

        let mut name = LayoutJob::default();
        if card.modified() {
            name.append(
                "● ",
                0.0,
                TextFormat::simple(theme::semibold(theme::size::control()), p.accent),
            );
        }
        if !card.item.rel_dir.is_empty() {
            name.append(
                &format!("{}/", card.item.rel_dir),
                0.0,
                TextFormat::simple(FontId::proportional(theme::size::control()), p.text_dim),
            );
        }
        name.append(
            &card.item.name,
            0.0,
            TextFormat::simple(theme::semibold(theme::size::control()), p.text),
        );
        let left = rect.left() + 35.0 + file_icon;
        name.wrap = one_line((sx - 12.0 - left).max(20.0));
        let g = ui.fonts_mut(|fonts| fonts.layout_job(name));
        painter.galley(pos2(left, c.y - g.size().y / 2.0), g, p.text);

        if resp
            .on_hover_text(card.item.rel_path())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && act.is_none()
        {
            act = Some(Act::Toggle(f));
        }
        act
    }

    fn hunk_header(&self, ui: &mut Ui, rect: Rect, f: usize, h: usize) -> Option<Act> {
        let p = pal(ui);
        let d = self.cards[f].diffs()?;
        let &(b, _) = d.hunks.get(h)?;
        let n = self.n();
        let current = self.current == Some((f, h));
        let fg = if current { p.text_selected } else { p.text };
        let resp = ui.interact(rect, self.id.with(("hunk", f, h)), Sense::click());
        let painter = ui.painter();
        painter.rect_filled(
            rect,
            0.0,
            if current {
                p.item_selected
            } else {
                p.frame_background
            },
        );
        let border = Stroke::new(1.0_f32, p.border);
        painter.vline(rect.left() + 0.5, rect.y_range(), border);
        painter.vline(rect.right() - 0.5, rect.y_range(), border);
        if current {
            painter.rect_filled(
                Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
                0.0,
                p.accent,
            );
        }
        let (_, kind) = html_report::kind(&d.result, b);
        let ranges = d.result.blocks[b]
            .ranges
            .iter()
            .take(n)
            .map(html_report::line_range)
            .collect::<Vec<_>>()
            .join("  ↔  ");
        let mut job = LayoutJob::default();
        let filtered_n = self.matching_hunk_count(f);
        let filtered_i = self.matching_hunk_ordinal(f, h).unwrap_or(h + 1);
        job.append(
            &trf(
                "report.diff_n",
                &[("i", filtered_i.to_string()), ("n", filtered_n.to_string())],
            ),
            0.0,
            TextFormat::simple(theme::semibold(theme::size::small()), fg),
        );
        job.append(
            kind,
            10.0,
            TextFormat::simple(FontId::proportional(theme::size::small()), p.accent),
        );
        job.append(
            &ranges,
            10.0,
            TextFormat::simple(FontId::proportional(theme::size::small()), p.text_dim),
        );
        job.wrap = one_line((rect.width() - 110.0).max(20.0));
        let g = ui.fonts_mut(|fonts| fonts.layout_job(job));
        painter.galley(
            pos2(rect.left() + 12.0, rect.center().y - g.size().y / 2.0),
            g,
            fg,
        );

        let buttons = Rect::from_min_max(
            pos2(rect.right() - 100.0, rect.top()),
            pos2(rect.right() - 6.0, rect.bottom()),
        );
        let mut bui = ui.new_child(
            UiBuilder::new()
                .id_salt(("hunk_buttons", f, h))
                .max_rect(buttons)
                .layout(Layout::right_to_left(Align::Center)),
        );
        bui.spacing_mut().item_spacing.x = 2.0;
        let mut act = None;
        let copies: [(usize, usize, Icon, &str); 2] = if n == 2 {
            [
                (1, 0, Icon::CopyLeft, tr("cmd.copy_left")),
                (0, 1, Icon::CopyRight, tr("cmd.copy_right")),
            ]
        } else {
            [
                (2, 1, Icon::CopyLeft, tr("cmd.copy_from_right")),
                (0, 1, Icon::CopyRight, tr("cmd.copy_from_left")),
            ]
        };
        for (from, to, icon, tip) in copies {
            let useful = self.writable(to) && copy_changes(d, b, from, to);
            if widgets::icon_button_enabled(&mut bui, useful, icon, tip).clicked() {
                act = Some(Act::Copy(f, h, from, to));
            }
        }
        if resp.clicked() && act.is_none() {
            act = Some(Act::Select(f, h));
        }
        act
    }

    /// Row `r` of file `f`, the `i`th line of the list. A row of context between two close
    /// differences is listed under both, so its id comes from where it is listed.
    fn row(
        &self,
        ui: &mut Ui,
        rect: Rect,
        i: usize,
        (f, r): (usize, usize),
        look: &Look,
    ) -> Option<Act> {
        let p = pal(ui);
        let d = self.cards[f].diffs().filter(|d| d.loaded())?;
        let cells = self.cells.get(&(f, r))?;
        let row = d.result.rows.get(r)?;
        let n = self.n();
        let colors = look.colors;
        let longest = d.docs.iter().map(|d| d.lines.len()).max().unwrap_or(0);
        let gutter = (longest.max(1).to_string().len().max(3) as f32) * look.char_w + 14.0;
        let col_w = rect.width() / n as f32;
        let resp = ui.interact(rect, self.id.with(("row", i)), Sense::click());
        let hover = resp.hover_pos();
        let mut tip = None;
        let painter = ui.painter();
        // Lines only one of two files has are shown as added, as the compare of a single file
        // shows them, and not in the color of changed lines.
        let one_sided = n == 2
            && row
                .block()
                .and_then(|b| d.result.blocks.get(b))
                .is_some_and(|b| b.one_sided());
        for (s, (class, marks)) in cells.iter().enumerate() {
            let col = Rect::from_min_size(
                pos2(rect.left() + s as f32 * col_w, rect.top()),
                vec2(col_w, rect.height()),
            );
            let num = Rect::from_min_size(col.min, vec2(gutter, col.height()));
            let text = Rect::from_min_max(pos2(num.right(), col.top()), col.max);
            let bg = row_fill(class, one_sided, colors);
            painter.rect_filled(num, 0.0, colors.gutter_background);
            painter.rect_filled(text, 0.0, bg);
            if s > 0 {
                painter.vline(col.left(), col.y_range(), Stroke::new(1.0_f32, p.border));
            }
            let Some(line) = row.line(s).and_then(|l| Some((l, d.docs[s].lines.get(l)?))) else {
                continue;
            };
            painter.text(
                pos2(num.right() - 6.0, num.center().y),
                Align2::RIGHT_CENTER,
                (line.0 + 1).to_string(),
                look.mono.clone(),
                colors.gutter_text,
            );
            let job = line_job(
                line.1,
                marks,
                look.mono,
                (colors.text, colors.changed_text),
                text.width() - 10.0,
                look.tab,
            );
            let g = ui.fonts_mut(|fonts| fonts.layout_job(job));
            if g.elided && hover.is_some_and(|h| text.contains(h)) {
                tip = Some(line.1);
            }
            painter.with_clip_rect(text).galley(
                pos2(text.left() + 6.0, text.center().y - g.size().y / 2.0),
                g,
                colors.text,
            );
        }
        let border = Stroke::new(1.0_f32, p.border);
        painter.vline(rect.left() + 0.5, rect.y_range(), border);
        painter.vline(rect.right() - 0.5, rect.y_range(), border);
        let h = d.hunks.partition_point(|(_, rows)| rows.end <= r);
        if !d.hunks.get(h)?.1.contains(&r) {
            return None;
        }
        if self.current == Some((f, h)) && row.block() == Some(d.hunks[h].0) {
            painter.rect_filled(
                Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
                0.0,
                p.accent,
            );
        }
        let resp = match tip {
            Some(t) => resp.on_hover_text(tooltip(t)),
            None => resp,
        };
        resp.clicked().then_some(Act::Select(f, h))
    }

    fn note(&self, ui: &mut Ui, rect: Rect, f: usize) {
        let p = pal(ui);
        let text = match &self.cards[f].body {
            Body::Loading => tr("msg.comparing").to_string(),
            Body::Note(note, _) => note.clone(),
            Body::Diffs(d) => tr(d.quiet.unwrap_or("report.no_diffs")).to_string(),
        };
        let painter = ui.painter();
        painter.rect(
            rect,
            egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: theme::radius::MD,
                se: theme::radius::MD,
            },
            p.frame_background,
            Stroke::new(1.0_f32, p.border),
            egui::StrokeKind::Inside,
        );
        painter.text(
            pos2(rect.left() + 16.0, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(theme::size::dense()),
            p.text_dim,
        );
    }
}

/// Rounded bottom of an open difference card: a short pad under the last line so top and
/// bottom corners match, instead of a flat edge flush with the text.
fn paint_card_bottom_cap(ui: &Ui, gap: Rect, p: &theme::Palette) {
    let r = theme::radius::MD;
    // Keep room under the cap for air between cards; never taller than the gap.
    let foot_h = (r as f32 + 4.0).min((gap.height() - 4.0).max(0.0));
    if foot_h < r as f32 {
        return;
    }
    let foot = Rect::from_min_size(gap.min, vec2(gap.width(), foot_h));
    let painter = ui.painter();
    painter.rect(
        foot,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: r,
            se: r,
        },
        p.frame_background,
        Stroke::new(1.0_f32, p.border),
        egui::StrokeKind::Inside,
    );
    // Drop the top stroke so the pad joins the last line without a seam.
    painter.hline(
        (foot.left() + 1.0)..=(foot.right() - 1.0),
        foot.top() + 0.5,
        Stroke::new(2.0_f32, p.frame_background),
    );
}

/// What was clicked in the list of cards.
enum Act {
    Toggle(usize),
    Select(usize, usize),
    /// Copy difference `h` of file `f` from one side to another.
    Copy(usize, usize, usize, usize),
    CopyFile(usize, usize, usize),
    Open(usize),
    Discard(usize),
}

/// Copying block `b` from side `from` to side `to` changes something: with three sides, a side
/// may already hold the lines of the other. Unknown while the text is dropped to save memory.
fn copy_changes(d: &Diffs, b: usize, from: usize, to: usize) -> bool {
    if d.docs.get(to).is_some_and(|doc| doc.read_only) {
        return false;
    }
    let Some(blk) = d.result.blocks.get(b) else {
        return false;
    };
    if !d.loaded() {
        return true;
    }
    let lines = |s: usize| d.docs[s].lines.get(blk.ranges[s].clone());
    lines(from) != lines(to)
}

/// The background of a line of a file by the class the report gives it. `one_sided` says its
/// difference is lines only one of two files has.
fn row_fill(class: &str, one_sided: bool, colors: &theme::Colors) -> Color32 {
    match class {
        "ctx" => colors.text_background,
        "ign" => colors.ignored_line,
        "gap" => colors.missing_line,
        "conf" => colors.conflict_line,
        _ if one_sided => colors.added_line,
        _ => colors.changed_line,
    }
}

/// Color of a file's marks: the same, missing on a side, or different.
fn card_color(p: &theme::Palette, card: &Card, n: usize) -> Color32 {
    let missing = match card.diffs() {
        Some(d) if d.same() => return p.success,
        Some(d) => d.absent.iter().take(n).any(|&a| a),
        None => !card.item.exists[..n].iter().all(|&e| e),
    };
    if missing {
        p.accent
    } else {
        p.warning
    }
}

fn one_line(width: f32) -> TextWrapping {
    TextWrapping {
        max_width: width.max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    }
}

/// A long line shortened for a tooltip.
fn tooltip(line: &str) -> String {
    match line.char_indices().nth(TIP_CHARS) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_string(),
    }
}

/// Appends `seg` with its tabs turned into spaces up to the next multiple of `tab` columns,
/// counting from `col`.
fn append_expanded(job: &mut LayoutJob, seg: &str, col: &mut usize, tab: usize, f: TextFormat) {
    let mut out = String::with_capacity(seg.len());
    for ch in seg.chars() {
        if ch == '\t' {
            let k = tab - *col % tab;
            out.extend(std::iter::repeat_n(' ', k));
            *col += k;
        } else {
            out.push(ch);
            *col += 1;
        }
    }
    job.append(&out, 0.0, f);
}

/// A line of text on one row, cut with "…" at `width`, with the `marks` (byte ranges) that
/// differ from the other side highlighted; `colors` are of the text and of the marks.
fn line_job(
    line: &str,
    marks: &[Range<usize>],
    font: &FontId,
    colors: (Color32, Color32),
    width: f32,
    tab: usize,
) -> LayoutJob {
    let mut cut = line.len().min(SHOWN_CHARS * 4);
    while !line.is_char_boundary(cut) {
        cut -= 1;
    }
    let text = &line[..cut];
    let plain = TextFormat::simple(font.clone(), colors.0);
    let marked = TextFormat {
        background: colors.1,
        ..plain.clone()
    };
    let mut job = LayoutJob::default();
    let (mut pos, mut col) = (0, 0);
    for m in marks {
        let (start, end) = (m.start.max(pos).min(cut), m.end.min(cut));
        if start >= end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        if start > pos {
            append_expanded(&mut job, &text[pos..start], &mut col, tab, plain.clone());
        }
        append_expanded(&mut job, &text[start..end], &mut col, tab, marked.clone());
        pos = end;
    }
    if pos < text.len() {
        append_expanded(&mut job, &text[pos..], &mut col, tab, plain);
    }
    job.wrap = one_line(width);
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_filter_and_change_entries_match_folder_status() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, _) = view(
            dir.path(),
            &[
                ("changed.txt", &[Some("a\n"), Some("b\n")]),
                ("only_left.txt", &[Some("x\n"), None]),
                ("only_right.txt", &[None, Some("y\n")]),
            ],
            vec![false, false],
        );
        let file_entries = |v: &DiffsView| {
            v.change_entries()
                .into_iter()
                .filter(|e| matches!(e.location, ChangeLocation::FolderFile { .. }))
                .collect::<Vec<_>>()
        };
        assert_eq!(file_entries(&v).len(), 3);
        v.kind_filter = Some(ChangeKind::Modified);
        let modified = file_entries(&v);
        assert_eq!(modified.len(), 1);
        assert_eq!(modified[0].file, "changed.txt");
        assert_eq!(modified[0].kind, ChangeKind::Modified);
        v.kind_filter = Some(ChangeKind::Removed);
        let removed = file_entries(&v);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].file, "only_left.txt");
        assert_eq!(removed[0].kind, ChangeKind::Removed);
        v.kind_filter = Some(ChangeKind::Added);
        let added = file_entries(&v);
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].file, "only_right.txt");
        assert_eq!(added[0].kind, ChangeKind::Added);
        // Conflict is hunk-level: Differents stay listed, but folder entries are not Conflicts.
        v.kind_filter = Some(ChangeKind::Conflict);
        assert!(
            v.shown(0),
            "content-differing file stays visible for Conflict"
        );
        assert!(!v.shown(1), "unique files are not Conflict candidates");
        assert!(file_entries(&v).is_empty());
    }

    #[test]
    fn open_cards_add_text_hunk_entries_and_goto_block() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, _) = view(
            dir.path(),
            &[(
                "a.txt",
                &[Some("one\ntwo\nthree\n"), Some("one\nTWO\nthree\n")],
            )],
            vec![false, false],
        );
        let entries = v.change_entries();
        let hunks: Vec<_> = entries
            .iter()
            .filter(|e| matches!(e.location, ChangeLocation::TextHunk { .. }))
            .collect();
        assert_eq!(hunks.len(), 1);
        let block = match &hunks[0].location {
            ChangeLocation::TextHunk { block, .. } => *block,
            _ => panic!("hunk entry"),
        };
        let d = v.cards[0].diffs().unwrap();
        assert_eq!(DiffsView::block_to_hunk(d, block), Some(0));
        let loc = ChangeLocation::TextHunk {
            file: "a.txt".into(),
            block,
        };
        v.apply_change_location(&loc).unwrap();
        assert_eq!(v.current, Some((0, 0)));
    }

    /// The headers' text is in the interface font: their rows grow with it.
    #[test]
    fn headers_grow_with_the_interface_font() {
        let classic = (file_h(), hunk_h(), note_h());
        crate::ui::theme::set_ui_px(28.0);
        assert!(file_h() >= classic.0 + 14.0);
        assert!(hunk_h() > classic.1 && note_h() > classic.2);
        crate::ui::theme::set_ui_px(0.0);
        assert_eq!((file_h(), hunk_h(), note_h()), classic);
    }

    /// Lines only one file has are in the color of added lines and changed ones in that of
    /// changes, as the compare of a single file colors them.
    #[test]
    fn added_lines_are_not_in_the_color_of_changed_ones() {
        let c = theme::colors(false);
        for class in ["add", "del"] {
            assert_eq!(row_fill(class, true, &c), c.added_line);
            assert_eq!(row_fill(class, false, &c), c.changed_line);
        }
        // The side without the lines, and lines that are not compared, stay as they are.
        assert_eq!(row_fill("gap", true, &c), c.missing_line);
        assert_eq!(row_fill("ign", true, &c), c.ignored_line);
        assert_eq!(row_fill("ctx", false, &c), c.text_background);
    }

    fn item(name: &str, exists: [bool; 3], status: CmpStatus) -> DirItem {
        DirItem {
            rel_dir: String::new(),
            name: name.into(),
            is_dir: false,
            exists,
            size: [None; 3],
            mtime: [None; 3],
            ctime: [None; 3],
            status,
            diff_side: None,
            binary: false,
            error: None,
            depth: 0,
            parent: None,
            children: Vec::new(),
            byte_sha256: [None, None, None],
            change_stats: None,
        }
    }

    /// A view of `files` (name, then the text of each side, `None` = missing) under `n` roots.
    fn view(
        dir: &Path,
        files: &[(&str, &[Option<&str>])],
        read_only: Vec<bool>,
    ) -> (DiffsView, Vec<PathBuf>) {
        let n = read_only.len();
        let roots: Vec<PathBuf> = (0..n).map(|s| dir.join(format!("s{s}"))).collect();
        let mut items = Vec::new();
        for (name, sides) in files {
            let mut exists = [false; 3];
            for (s, text) in sides.iter().enumerate() {
                std::fs::create_dir_all(&roots[s]).unwrap();
                if let Some(t) = text {
                    let path = roots[s].join(name);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, t).unwrap();
                    exists[s] = true;
                }
            }
            let status = if exists[..n].iter().all(|&e| e) {
                CmpStatus::Different
            } else {
                CmpStatus::Unique
            };
            items.push(item(name, exists, status));
        }
        let src = Source {
            roots: roots.clone(),
            display_roots: roots.iter().map(|r| r.display().to_string()).collect(),
            read_only,
            dopts: DiffOptions::default(),
            reuse_statistics: None,
            snapshot_options: None,
            rules: String::new(),
            title: "test".into(),
            items,
            stopped: false,
            temps: Vec::new(),
        };
        let mut v = DiffsView::new(src, 1);
        wait(&mut v);
        (v, roots)
    }

    #[test]
    fn folder_statistics_all_differences_delivers_verified_original_metric() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{FolderOptions, Progress, Scanner};
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("a.txt"), "same\nold\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "same\nnew\n").unwrap();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &dopts,
            progress: &Progress::default(),
        }
        .run();
        let open = |dopts: &DiffOptions| {
            let mut v = DiffsView::new(
                Source {
                    roots: roots.to_vec(),
                    display_roots: vec!["left".into(), "right".into()],
                    read_only: vec![false; 2],
                    dopts: dopts.clone(),
                    reuse_statistics: Some(CompareMethod::FullContents),
                    snapshot_options: None,
                    rules: String::new(),
                    title: "reuse".into(),
                    items: items.clone(),
                    stopped: false,
                    temps: Vec::new(),
                },
                1,
            );
            wait(&mut v);
            v
        };
        let mut v = open(&dopts);
        let (_, items) = v.take_statistics().unwrap();
        assert_eq!(items.len(), 1);
        let measured = items[0].change_stats.as_deref().unwrap();
        assert_eq!(measured.stats.two_way().unwrap().percent(), "50%");
        assert_eq!(measured.provenance.origin, Origin::AllDifferences);
        let basis = Basis::of(&FolderOptions::default(), &dopts);
        assert!(measured.holds_for(&items[0], basis));
        assert!(v.take_statistics().is_none());
        // A tab opened under options it measures nothing with, formatting JSON and XML
        // first, measures once they change and it reads again. It records the options it
        // read with: the listing, compared under the old ones, takes none of it.
        let pretty = DiffOptions {
            prettify: true,
            ..dopts.clone()
        };
        let listing = Basis::of(&FolderOptions::default(), &pretty);
        let mut v = open(&pretty);
        assert!(v.take_statistics().is_none());
        v.refresh(&Config::default());
        wait(&mut v);
        assert!(!v.dopts.prettify);
        let (_, items) = v.take_statistics().unwrap();
        let measured = items[0].change_stats.as_deref().unwrap();
        assert!(!measured.holds_for(&items[0], listing));
        let now = Basis::of_text(CompareMethod::FullContents, &v.dopts);
        assert!(measured.holds_for(&items[0], now));
    }

    fn wait(v: &mut DiffsView) {
        let start = Instant::now();
        while v.loading.is_some() || !v.refills.is_empty() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "files never read"
            );
            v.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        v.rebuild(18.0);
    }

    fn read(p: PathBuf) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn stepping_between_files_scrolls_the_sidebar_in_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<_> = (0..40).map(|i| format!("{i:02}.txt")).collect();
        let contents: &[Option<&str>] = &[Some("old\n"), Some("new\n")];
        let files: Vec<_> = names.iter().map(|name| (name.as_str(), contents)).collect();
        let (mut view, _) = view(dir.path(), &files, vec![false, false]);
        let ctx = egui::Context::default();
        let sidebar_offset = |view: &mut DiffsView| {
            let mut offset = 0.0;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(280.0, 200.0))),
                    ..Default::default()
                },
                |ui| {
                    offset = view.file_list(ui).state.clamped_offset().y;
                },
            );
            out.textures_delta.clear();
            offset
        };

        view.first();
        assert_eq!(sidebar_offset(&mut view), 0.0);
        for _ in 1..30 {
            view.step(true);
        }
        assert_eq!(view.current, Some((29, 0)));
        assert!(sidebar_offset(&mut view) > 20.0 * list_row_h());

        for _ in 1..30 {
            view.step(false);
        }
        assert_eq!(view.current, Some((0, 0)));
        assert_eq!(sidebar_offset(&mut view), 0.0);
    }

    #[test]
    fn copies_a_difference_undoes_it_and_saves_a_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[
                (
                    "a.txt",
                    &[Some("one\ntwo\nthree\n"), Some("one\nTWO\nthree\n")],
                ),
                ("new.txt", &[Some("fresh\n"), None]),
            ],
            vec![false, false],
        );
        assert_eq!(v.stops(), vec![(0, Some(0)), (1, Some(0))]);
        assert!(v.lines.contains(&Line::Hunk(1, 0)));

        v.step(true);
        assert_eq!(v.current, Some((0, 0)));
        v.copy_current(true);
        assert!(v.is_modified());
        assert_eq!(v.cards[0].hunk_count(), 0);
        assert_eq!(v.undo[0].old, ["TWO"]);
        v.undo();
        assert!(!v.is_modified());
        assert_eq!(v.cards[0].hunk_count(), 1);

        v.expand_all(false);
        v.rebuild(18.0);
        assert_eq!(v.lines.len(), 4);
        v.step(true);
        v.step(true);
        assert_eq!(v.current, Some((1, 0)));
        assert!(v.cards[1].open);
        v.copy_current(true);
        v.save_modified().unwrap();
        assert!(v.saved && !v.is_modified());
        assert_eq!(read(roots[1].join("new.txt")), "fresh\n");
        assert_eq!(read(roots[1].join("a.txt")), "one\nTWO\nthree\n");
        assert_eq!(
            card_color(&theme::palette(true), &v.cards[1], 2),
            theme::palette(true).success
        );

        // Undoing the copy that made the file, then saving, removes it again.
        v.undo();
        v.save_modified().unwrap();
        assert!(!roots[1].join("new.txt").exists());
        assert!(!v.cards[1].item.exists[1]);
    }

    #[test]
    fn copying_from_a_missing_side_deletes_the_file_when_saved() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[("sub/deeper/old.txt", &[Some("a\nb\n"), None])],
            vec![false, false],
        );
        v.copy_file(0, 1, 0);
        assert!(v.cards[0].diffs().unwrap().same());
        v.save_modified().unwrap();
        assert!(!roots[0].join("sub").exists());
        assert!(roots[0].exists());
    }

    #[test]
    fn refuses_to_save_over_a_file_read_only_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[("a.txt", &[Some("x\n"), Some("y\n")])],
            vec![false, false],
        );
        let target = roots[1].join("a.txt");
        let mut perms = std::fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&target, perms.clone()).unwrap();
        v.first();
        v.copy_current(true);
        let err = v.save_modified().unwrap_err().to_string();
        assert!(
            err.contains(&trf("msg.read_only_disk", &[("file", "a.txt".into())])),
            "{err}"
        );
        assert_eq!(read(target.clone()), "y\n");
        assert!(v.cards[0].modified());
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&target, perms).unwrap();
        v.save_modified().unwrap();
        assert_eq!(read(target.clone()), "x\n");
    }

    #[test]
    fn refuses_to_save_over_a_file_changed_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[
                ("a.txt", &[Some("x\n"), Some("y\n")]),
                ("b.txt", &[Some("p\n"), Some("q\n")]),
            ],
            vec![false, false],
        );
        v.first();
        v.copy_current(true);
        v.copy_hunk(1, 0, 0, 1);
        std::fs::write(roots[1].join("a.txt"), "edited elsewhere, longer\n").unwrap();
        assert!(v.save_modified().is_err());
        assert_eq!(read(roots[1].join("a.txt")), "edited elsewhere, longer\n");
        assert_eq!(read(roots[1].join("b.txt")), "p\n");
        assert!(v.cards[0].modified());

        // Its changes can be dropped without undoing those made to other files since.
        v.discard(0);
        assert!(!v.cards[0].modified());
        let d = v.cards[0].diffs().unwrap();
        assert_eq!(d.docs[1].lines, ["edited elsewhere, longer"]);
        assert!(v.undo.iter().all(|u| u.file == 1) && v.undo.len() == 1);

        // Without changes here, a file changed on disk is simply read again.
        std::fs::write(roots[1].join("a.txt"), "again\n").unwrap();
        v.frame = 5;
        v.cards[0].seen = 5;
        v.disk_checked = Instant::now() - DISK_CHECK;
        v.check_disk();
        wait(&mut v);
        let d = v.cards[0].diffs().unwrap();
        assert_eq!(d.docs[1].lines, ["again"]);
    }

    #[test]
    fn files_shown_as_a_note_are_checked_on_disk_too() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[("a.txt", &[Some("same\n"), Some("same\n")])],
            vec![false, false],
        );
        v.cards[0].body = Body::Note("old".into(), v.cards[0].stamps().unwrap().to_vec());
        std::fs::write(roots[1].join("a.txt"), "now different\n").unwrap();
        v.frame = 5;
        v.cards[0].seen = 5;
        v.disk_checked = Instant::now() - DISK_CHECK;
        v.check_disk();
        wait(&mut v);
        assert_eq!(v.cards[0].hunk_count(), 1);
    }

    #[test]
    fn steps_wait_for_files_still_being_read_and_pass_over_none() {
        let dir = tempfile::tempdir().unwrap();
        let far = |a: &str, b: &str| format!("{a}\n{}{b}\n", "same\n".repeat(12));
        let (left, right) = (far("x", "y"), far("X", "Y"));
        let (mut v, _) = view(
            dir.path(),
            &[
                ("a.txt", &[Some(&left), Some(&right)]),
                ("same.txt", &[Some("s\n"), Some("s\n")]),
                ("b.txt", &[Some("p\n"), Some("q\n")]),
            ],
            vec![false, false],
        );
        assert_eq!(v.cards[0].hunk_count(), 2);
        assert_eq!(v.cards[1].hunk_count(), 0);

        // Steps asked for while the first file is read are all taken once it is.
        v.load((0..3).collect());
        v.step(true);
        assert!(v.current.is_none());
        assert_eq!(v.status, trf("diffs.waiting", &[("file", "a.txt".into())]));
        v.step(true);
        wait(&mut v);
        assert_eq!(v.current, Some((0, 1)));
        assert_eq!(
            v.position_label().as_deref(),
            Some("File 1 / 3 · Difference 2 / 2")
        );
        assert_eq!(v.take_moved_to().as_deref(), Some("a.txt"));
        assert_eq!(v.take_moved_to(), None);
        // A file without differences to show is passed over.
        v.step(true);
        assert_eq!(v.current, Some((2, 0)));
        v.step(true);
        assert_eq!(v.current, Some((2, 0)));
        assert_eq!(v.status, tr("diffs.no_more"));
        // Back to a file being read again: it opens at its last difference.
        v.load(vec![0]);
        v.step(false);
        assert!(v.current.is_none());
        wait(&mut v);
        assert_eq!(v.current, Some((0, 1)));
        // From the folder compare: the file and difference it showed.
        v.show_file("a.txt", Some(0));
        assert_eq!(v.current, Some((0, 0)));
        v.show_file("b.txt", Some(5));
        assert_eq!(v.current, Some((2, 0)));
    }

    #[test]
    fn files_left_unread_by_a_stopped_reader_tell_so() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, _) = view(
            dir.path(),
            &[("a.txt", &[Some("x\n"), Some("y\n")])],
            vec![false, false],
        );
        let (tx, rx) = mpsc::channel();
        drop(tx);
        v.cards[0].body = Body::Loading;
        v.loading = Some(rx);
        v.poll();
        assert!(v.loading.is_none());
        assert!(matches!(&v.cards[0].body, Body::Note(n, _) if n == tr("status.error")));
    }

    #[test]
    fn newer_folder_results_replace_the_files_keeping_collapsed_ones() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[
                ("a.txt", &[Some("x\n"), Some("y\n")]),
                ("b.txt", &[Some("p\n"), Some("q\n")]),
            ],
            vec![false, false],
        );
        v.cards[1].open = false;
        std::fs::write(roots[0].join("c.txt"), "new\n").unwrap();
        let src = |items: Vec<DirItem>| Source {
            roots: roots.clone(),
            display_roots: roots.iter().map(|r| r.display().to_string()).collect(),
            read_only: vec![false, true],
            dopts: DiffOptions::default(),
            reuse_statistics: None,
            snapshot_options: None,
            rules: String::new(),
            title: "test".into(),
            items,
            stopped: true,
            temps: Vec::new(),
        };
        // Fewer files, such as after saving made some the same, keep the tab as it is.
        let mut same = v.cards[0].item.clone();
        same.status = CmpStatus::Identical;
        assert!(v.lists_all(&src(vec![same, v.cards[1].item.clone()])));
        let items = vec![
            v.cards[1].item.clone(),
            item("c.txt", [true, false, false], CmpStatus::Unique),
        ];
        assert!(!v.lists_all(&src(items.clone())));
        v.update_from(src(items));
        wait(&mut v);
        let names: Vec<String> = v.cards.iter().map(|c| c.item.rel_path()).collect();
        assert_eq!(names, ["b.txt", "c.txt"]);
        assert!(!v.cards[0].open && v.cards[1].open);
        assert!(v.stopped && v.read_only == [false, true]);
        assert_eq!(v.stops(), vec![(0, Some(0)), (1, Some(0))]);

        // A file waited for is forgotten with the list it was in.
        v.wait_for(1, At::First, true);
        v.update_from(src(vec![v.cards[0].item.clone()]));
        assert!(v.pending.is_none());
        wait(&mut v);
        assert_eq!(v.take_moved_to(), None);
        assert_eq!(v.position_label(), None);
    }

    #[test]
    fn three_sides_copy_into_the_middle_and_respect_read_only_sides() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[("m.txt", &[Some("L\n"), Some("base\n"), Some("base\n")])],
            vec![false, true, false],
        );
        v.first();
        v.copy_current(true);
        assert!(!v.is_modified());
        assert_eq!(v.status, tr("msg.readonly"));
        v.read_only = vec![false, false, false];
        v.copy_current(true);
        assert_eq!(v.cards[0].diffs().unwrap().docs[1].lines, ["L"]);
        v.save_modified().unwrap();
        assert_eq!(read(roots[1].join("m.txt")), "L\n");
    }

    #[test]
    fn line_endings_only_are_told_apart_and_can_be_copied() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[("e.txt", &[Some("a\r\nb\r\n"), Some("a\nb\n")])],
            vec![false, false],
        );
        let d = v.cards[0].diffs().unwrap();
        assert_eq!(d.quiet, Some("diffs.format_only"));
        assert!(v.cards[0].differs());
        v.copy_file(0, 0, 1);
        assert!(v.cards[0].diffs().unwrap().same());
        v.save_modified().unwrap();
        assert_eq!(read(roots[1].join("e.txt")), "a\r\nb\r\n");
    }

    #[test]
    fn moving_between_differences_skips_files_filtered_out() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, _) = view(
            dir.path(),
            &[
                ("a.txt", &[Some("1\n"), Some("2\n")]),
                ("b.txt", &[Some("1\n"), Some("2\n")]),
                ("c.txt", &[Some("1\n"), Some("2\n")]),
            ],
            vec![false, false],
        );
        v.search = "B.TXT".into();
        v.stale = true;
        v.rebuild(18.0);
        v.step(true);
        assert_eq!(v.current, Some((1, 0)));
        v.step(true);
        assert_eq!(v.current, Some((1, 0)));
        assert_eq!(v.status, tr("diffs.no_more"));
    }

    #[test]
    fn text_dropped_to_save_memory_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, _) = view(
            dir.path(),
            &[("a.txt", &[Some("1\n"), Some("2\n")])],
            vec![false, false],
        );
        if let Body::Diffs(d) = &mut v.cards[0].body {
            d.docs.iter_mut().for_each(|doc| doc.lines.clear());
            d.size = 0;
        }
        assert_eq!(v.ensure_loaded(0), Some(true));
        assert_eq!(v.cards[0].diffs().unwrap().docs[0].lines, ["1"]);

        // Scrolled into view, it is read again on another thread.
        if let Body::Diffs(d) = &mut v.cards[0].body {
            d.docs.iter_mut().for_each(|doc| doc.lines.clear());
            d.size = 0;
        }
        v.refill(0);
        v.refill(0);
        assert_eq!(v.refills.len(), 1);
        wait(&mut v);
        assert_eq!(v.cards[0].diffs().unwrap().docs[1].lines, ["2"]);
    }

    #[test]
    fn stepping_from_the_view_goes_to_the_next_difference_below_it() {
        let dir = tempfile::tempdir().unwrap();
        let left: String = (0..40).map(|i| format!("{i}\n")).collect();
        let right: String = (0..40)
            .map(|i| match i {
                1 => "one\n".to_string(),
                30 => "thirty\n".to_string(),
                _ => format!("{i}\n"),
            })
            .collect();
        let (mut v, _) = view(
            dir.path(),
            &[
                ("a.txt", &[Some(&left), Some(&right)]),
                ("b.txt", &[Some("p\n"), Some("q\n")]),
            ],
            vec![false, false],
        );
        assert_eq!(v.cards[0].hunk_count(), 2);
        v.top_line = v.lines.iter().position(|&l| l == Line::Hunk(0, 1)).unwrap();
        v.step(true);
        assert_eq!(v.current, Some((0, 1)));
        v.current = None;
        v.step(false);
        assert_eq!(v.current, Some((0, 0)));
    }

    #[test]
    fn only_files_saved_have_their_undo_marked_as_saved() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[
                ("a.txt", &[Some("x\n"), Some("y\n")]),
                ("b.txt", &[Some("p\n"), Some("q\n")]),
            ],
            vec![false, false],
        );
        v.copy_hunk(0, 0, 0, 1);
        v.copy_hunk(1, 0, 0, 1);
        std::fs::write(roots[1].join("a.txt"), "changed elsewhere\n").unwrap();
        assert!(v.save_modified().is_err());
        let marked =
            |v: &DiffsView, f: usize| v.undo.iter().find(|u| u.file == f).unwrap().modified;
        assert!(!marked(&v, 0));
        assert!(marked(&v, 1));
    }

    #[test]
    fn saving_mixed_line_endings_tells_so() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[("m.txt", &[Some("a\nb\n"), Some("a\r\nc\r\nd\n")])],
            vec![false, false],
        );
        v.copy_hunk(0, 0, 0, 1);
        v.save_modified().unwrap();
        let note = trf("diffs.eol_unified", &[("files", "m.txt (CRLF)".into())]);
        assert!(v.status.ends_with(&note), "{}", v.status);
        let saved = std::fs::read_to_string(roots[1].join("m.txt")).unwrap();
        assert_eq!(saved, "a\r\nb\r\n");
    }

    #[test]
    fn whole_copies_carry_line_endings_and_saves_count_files() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[("m.txt", &[Some("a\nb\n"), Some("a\r\nc\r\nd\n")])],
            vec![false, false],
        );
        v.copy_file(0, 0, 1);
        v.save_modified().unwrap();
        assert_eq!(v.status, trf("diffs.saved", &[("n", "1".into())]));
        assert_eq!(read(roots[1].join("m.txt")), "a\nb\n");
        v.undo();
        assert!(v.cards[0].diffs().unwrap().docs[1].mixed_eol);
    }

    #[test]
    fn a_reading_from_before_a_save_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[("a.txt", &[Some("1\n"), Some("2\n")])],
            vec![false, false],
        );
        v.refill(0);
        v.copy_hunk(0, 0, 0, 1);
        v.save_modified().unwrap();
        assert!(v.refills.is_empty());
        wait(&mut v);
        assert_eq!(v.cards[0].diffs().unwrap().docs[1].lines, ["1"]);
        assert_eq!(read(roots[1].join("a.txt")), "1\n");
        assert!(v.can_undo());
    }

    #[test]
    fn a_change_keeping_size_and_time_is_not_saved_over() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, roots) = view(
            dir.path(),
            &[("a.txt", &[Some("x\n"), Some("y\n")])],
            vec![false, false],
        );
        v.copy_hunk(0, 0, 0, 1);
        let path = roots[1].join("a.txt");
        let time = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "z\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(time)
            .unwrap();
        assert!(v.save_modified().is_err());
        assert_eq!(read(path), "z\n");
    }

    #[test]
    fn three_sides_skip_copies_that_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, _) = view(
            dir.path(),
            &[("m.txt", &[Some("L\n"), Some("base\n"), Some("base\n")])],
            vec![false, false, false],
        );
        v.copy_hunk(0, 0, 2, 1);
        assert!(!v.is_modified() && v.undo.is_empty());
        v.copy_hunk(0, 0, 0, 1);
        assert!(v.is_modified());
    }

    #[test]
    fn an_empty_file_against_a_missing_one_is_told_so() {
        let dir = tempfile::tempdir().unwrap();
        let (v, _) = view(
            dir.path(),
            &[("e.txt", &[Some(""), None])],
            vec![false, false],
        );
        assert_eq!(
            v.cards[0].diffs().unwrap().quiet,
            Some("diffs.empty_or_missing")
        );
    }

    #[test]
    fn marks_cut_with_the_line_and_tabs_expand() {
        let font = FontId::monospace(theme::size::small());
        let colors = (Color32::WHITE, Color32::RED);
        let line = "é".repeat(SHOWN_CHARS * 3);
        let job = line_job(&line, &[0..2, 10..line.len()], &font, colors, 100.0, 4);
        assert_eq!(job.sections.len(), 3);
        assert!(job.text.len() <= SHOWN_CHARS * 4);

        let mark = 2..3;
        let job = line_job(
            "a\tb\tc",
            std::slice::from_ref(&mark),
            &font,
            colors,
            100.0,
            4,
        );
        assert_eq!(job.text, "a   b   c");
        let b = &job.sections[1].byte_range;
        assert_eq!(&job.text[b.start.0..b.end.0], "b");
        assert!(tooltip(&"x".repeat(TIP_CHARS * 2)).chars().count() == TIP_CHARS + 1);
    }
}
