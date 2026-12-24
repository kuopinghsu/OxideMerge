//! Folder compare view.

mod outline;

use crate::config::{ChangeFilter, Config, StatisticsPolicy};
use crate::core::archive;
use crate::core::diff::DiffOptions;
use crate::core::filter::{FileFilter, FltFilter};
use crate::core::folder::{self, CmpStatus, DirItem, FolderOptions, Progress, Scanner};
use crate::core::folder_merge::{self, Step};
use crate::core::folder_sync;
use crate::core::patch::{self, PatchStyle};
use crate::core::report::{
    self, fmt_size, fmt_size_compact, fmt_time, side_name, status_text, ReportFormat,
};
use crate::core::rules::{self, RuleDraft};
use crate::core::text::{self, FileKind, TextDoc};
use crate::core::unpacker;
use crate::i18n::{tr, trf};
use crate::ui::binary_view::BinaryView;
use crate::ui::commands::Cmd;
use crate::ui::file_dialog::Ask;
use crate::ui::image_view::ImageView;
use crate::ui::sync_dialog::SyncDialog;
use crate::ui::text_view::TextView;
use crate::ui::theme::{self, Colors};
use crate::ui::widgets::{self, Icon, Outcome};
use egui::{vec2, Align, Color32, FontId, Key, Layout, Margin, Modifiers, Sense, Stroke, Ui};
use egui_extras::{Column, TableBuilder};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

pub enum FolderAction {
    /// Tell in the Change inspector why the item under the cursor differs.
    Explain,
    OpenPair {
        paths: [PathBuf; 2],
        rules: String,
    },
    OpenCaptured {
        comparison: super::baseline_panel::CapturedComparison,
    },
    OpenFiles {
        paths: Vec<PathBuf>,
        missing: Vec<bool>,
        /// Sides that must not be edited, such as a Git revision, and what to call them.
        read_only: Vec<bool>,
        descriptions: Vec<Option<String>>,
        kind: Option<FileKind>,
        /// Relative path of the item, to find the next or previous file from it later.
        rel: String,
        /// Compare rules file of the folder compare.
        rules: String,
        snapshot_options: Option<Box<DiffOptions>>,
    },
    OpenFolders {
        paths: Vec<PathBuf>,
    },
    /// The filter was changed from the folder view; it becomes the default for new compares.
    FilterChanged(String),
    /// The compare method or subfolder option was changed from the folder view.
    OptionsChanged {
        method: folder::CompareMethod,
        recursive: bool,
    },
    /// Show (true) or hide the file compare below the folder list.
    FilePane(bool),
    /// Turn every "Show ... items" view option back on.
    ShowAll,
    /// Add a rule, picked in the docked file compare, to the compare rules file.
    AddRule(RuleDraft),
    /// Use the layout picked in the docked file compare.
    Layout(crate::config::TextLayout),
    /// Moved-block detection picked in the docked binary compare.
    BinaryMoved(bool),
    /// Image view preferences picked in the docked image compare.
    ImagePrefs(crate::config::ImageViewPrefs),
    /// Open the compare rules files in the options.
    EditRules,
    /// Open the compare options (what counts as a difference).
    CompareOptions,
    /// Compare options edited in the docked file compare.
    DiffOptions(DiffOptions),
    /// Open the folder compare options (method, subfolders, hidden files).
    FolderOptions,
    /// Save the HTML report of the folder compare with the differences of every changed file.
    HtmlReport,
    /// Show or hide columns of the list, or write sizes another way.
    Columns(crate::config::FolderColumns),
    /// Show or hide each kind of item.
    Show {
        identical: bool,
        different: bool,
        unique: [bool; 3],
    },
    /// Show the differences of every changed file in one tab.
    AllDiffs,
    /// Open each different file the list shows in a tab of its own (each an `OpenFiles`).
    /// The app opens at most the configured limit and leaves the rest for the next click.
    OpenDiffTabs {
        files: Vec<FolderAction>,
        more: usize,
    },
    SaveReview(bool),
    /// Save the HTML report of the docked file compare: a file name to suggest, and what makes
    /// the report.
    ExportFileReport {
        name: String,
        job: report::ReportJob,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Col {
    Name,
    Folder,
    Result,
    Changes,
    ChangeCount,
    ChangeRight,
    ChangeConflicts,
    /// The newest modification time of the sides.
    Modified,
    /// The modification time of one side.
    SideModified(usize),
    Size(usize),
    Ext,
}

/// Files counted by how they compare: below a folder, or in the whole comparison.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Tally {
    identical: usize,
    different: usize,
    /// Files on one side only, by side.
    only: [usize; 3],
    errors: usize,
    /// Folders left uncompared (not compared recursively): listed, but saying nothing about
    /// whether their files differ, as in the console compare.
    unknown: usize,
}

impl Tally {
    fn add(&mut self, o: &Tally) {
        self.identical += o.identical;
        self.different += o.different;
        for s in 0..3 {
            self.only[s] += o.only[s];
        }
        self.errors += o.errors;
        self.unknown += o.unknown;
    }

    fn all(&self) -> usize {
        self.identical
            + self.different
            + self.errors
            + self.unknown
            + self.only.iter().sum::<usize>()
    }

    /// Each folder's files and, last, every file. Parents come before their children in
    /// `items`, so one pass from the end adds each item into its parent after its own children.
    fn of(items: &[DirItem], n: usize) -> (Vec<Tally>, Tally) {
        let mut tallies = vec![Tally::default(); items.len()];
        let mut total = Tally::default();
        for i in (0..items.len()).rev() {
            let it = &items[i];
            // Counted as listed: files, and folders with nothing listed below them (empty,
            // not scanned, or not compared recursively). See `FolderView::shown`.
            if !it.is_dir || it.children.is_empty() {
                let own = &mut tallies[i];
                match it.status {
                    CmpStatus::Identical => own.identical = 1,
                    CmpStatus::NotCompared if it.is_dir => own.unknown = 1,
                    CmpStatus::Different | CmpStatus::NotCompared => own.different = 1,
                    CmpStatus::Error => own.errors = 1,
                    CmpStatus::Unique => match only_side(it, n) {
                        Some(s) => own.only[s] = 1,
                        None => own.different = 1,
                    },
                    CmpStatus::Pending => {}
                }
                total.add(&tallies[i]);
            }
            if let Some(p) = it.parent.filter(|&p| p < i) {
                let own = tallies[i];
                tallies[p].add(&own);
            }
        }
        (tallies, total)
    }

    /// "3 different · 1 only in Left", or `None` when nothing below differs.
    fn summary(&self, n: usize) -> Option<String> {
        let mut parts = Vec::new();
        if self.different > 0 {
            let key = if self.different == 1 {
                "folder.n_different_one"
            } else {
                "folder.n_different"
            };
            parts.push(trf(key, &[("n", self.different.to_string())]));
        }
        for (s, &only) in self.only.iter().enumerate().take(n) {
            if only > 0 {
                parts.push(trf(
                    "folder.n_only",
                    &[
                        ("n", only.to_string()),
                        ("side", side_name(s, n).to_string()),
                    ],
                ));
            }
        }
        if self.errors > 0 {
            let key = if self.errors == 1 {
                "folder.n_errors_one"
            } else {
                "folder.n_errors"
            };
            parts.push(trf(key, &[("n", self.errors.to_string())]));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// The side an item is on, when it is on one side only. In a 3-way compare an item missing
/// from one side only differs, for the counts and the filters alike.
fn only_side(it: &DirItem, n: usize) -> Option<usize> {
    let mut sides = (0..n).filter(|&s| it.exists[s]);
    match (sides.next(), sides.next()) {
        (Some(s), None) => Some(s),
        _ => None,
    }
}

/// Narrowest the filter drop-down opens: its field takes a few patterns.
const FILTER_MENU_MIN_WIDTH: f32 = 240.0;
/// Narrowest and widest the menus of the method and rules chips open.
const PICK_MENU_MIN_WIDTH: f32 = 200.0;
const PICK_MENU_MAX_WIDTH: f32 = 360.0;

/// The words of a menu command as a caption or a row: without the dots that say it opens a
/// window.
fn plain_label(label: &str) -> String {
    label
        .trim_end_matches("...")
        .trim_end_matches('\u{2026}')
        .trim_end()
        .to_string()
}
/// Widest the filter chip's menu opens: a longer filter is cut short in its list.
const FILTER_MENU_MAX_WIDTH: f32 = 420.0;

/// A popup under the button `r` with the id `id`, opened and closed by clicking the button.
fn popup_below<'a>(
    r: &egui::Response,
    id: egui::Id,
    close: egui::PopupCloseBehavior,
) -> egui::Popup<'a> {
    egui::Popup::from_toggle_button_response(r)
        .id(id)
        .close_behavior(close)
}

/// Short status of a file for the list (the full sentence is its tooltip).
fn short_status(it: &DirItem, n: usize) -> String {
    match it.status {
        CmpStatus::Identical => tr("view.identical").into(),
        CmpStatus::Different if n == 2 || it.diff_side.is_none() => tr("view.different").into(),
        CmpStatus::Error => tr("status.error").into(),
        _ => status_text(it, n),
    }
}

/// The newest modification time of the sides an item is on.
fn newest(it: &DirItem) -> Option<SystemTime> {
    it.mtime.iter().flatten().max().copied()
}

/// The side alone in having the newest modification time, when the sides differ by more than
/// `tolerance` seconds (the time tolerance of the compare options).
fn newer_side(it: &DirItem, n: usize, tolerance: u64) -> Option<usize> {
    let times = || (0..n).filter_map(|s| it.mtime[s].map(|t| (s, t)));
    if times().count() < 2 {
        return None;
    }
    let max = times().map(|(_, t)| t).max()?;
    let tolerance = Duration::from_secs(tolerance);
    let mut newest = times()
        .filter(|&(_, t)| max.duration_since(t).unwrap_or_default() <= tolerance)
        .map(|(s, _)| s);
    match (newest.next(), newest.next()) {
        (Some(s), None) => Some(s),
        _ => None,
    }
}

/// The result shown for an item in the list: a folder's summary of what differs below it, or
/// the short status (`tally` is the folder's, see [`Tally::of`]).
fn shown_status(it: &DirItem, n: usize, tally: Option<&Tally>) -> String {
    let summary = (it.is_dir && it.status == CmpStatus::Different)
        .then(|| tally.and_then(|t| t.summary(n)))
        .flatten();
    match summary {
        Some(summary) => summary,
        None if it.is_dir => status_text(it, n),
        None => short_status(it, n),
    }
}

#[derive(Clone)]
enum OpKind {
    Copy { from: usize, to: usize },
    Delete { side: Option<usize> },
}

struct PendingOp {
    kind: OpKind,
    targets: Vec<usize>,
}

/// What the Changes heading's menu asks of the statistics work.
#[derive(Clone, Copy)]
enum StatisticsCmd {
    CalculateAll,
    Resume,
}

enum MenuCmd {
    Open(usize, Option<FileKind>),
    /// Measure these rows: the one clicked, or the selection it is part of.
    CalculateStatistics(Vec<usize>),
    Pair([String; 2]),
    OpenPair([String; 2]),
    RemovePair([String; 2]),
    Op(OpKind),
    SystemOpen(usize, usize),
    Reveal(usize, usize),
    CopyPath(usize, usize),
    CopyTo(usize),
    SelectPattern,
    Bookmark(usize),
    Comment(usize),
    SaveReview,
    /// Tell in the Change inspector why the item under the cursor differs.
    Explain,
    /// Open Baselines and focus potential-impact findings for this file.
    Investigate(usize),
}

/// How many items a file operation changed, and its errors.
type OpResult = (usize, Vec<String>);

/// How often a running comparison refreshes the list with what it has found so far, at most.
const UPDATE_INTERVAL: Duration = Duration::from_millis(250);

/// Also bound independent folder-tab jobs app-wide. The RAII permit is held until the
/// worker exits, including on cancellation or panic (not merely until a tab closes).
const STATISTICS_WORKERS: usize = 4;
static STATISTICS_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
struct StatisticsPermit<'a>(&'a AtomicUsize);
impl<'a> StatisticsPermit<'a> {
    fn try_acquire(count: &'a AtomicUsize, limit: usize) -> Option<Self> {
        let mut n = count.load(Ordering::Acquire);
        while n < limit {
            match count.compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Self(count)),
                Err(current) => n = current,
            }
        }
        None
    }
}
impl Drop for StatisticsPermit<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// At most one small batch per view. Dropping the view cancels any outstanding work.
type StatisticsResult = (
    usize,
    DirItem,
    Result<Arc<Measured>, folder::StatisticsFailure>,
);
struct StatisticsJob {
    rows: Vec<usize>,
    /// Explicitly requested by the user: shown with its progress and Cancel button.
    manual: bool,
    /// The listing this batch measured. A batch of an older listing is never published.
    generation: u64,
    /// The explicit request it belongs to; see [`StatisticsQueue::request`].
    request: u64,
    ctx: egui::Context,
    abort: Arc<AtomicBool>,
    done: Arc<std::sync::atomic::AtomicUsize>,
    handle: Option<JoinHandle<Vec<StatisticsResult>>>,
}

/// Rows the user asked to measure, run a bounded batch at a time after any automatic batch.
/// A manual request is queued rather than refused while other statistics work is running.
#[derive(Default)]
struct StatisticsQueue {
    rows: std::collections::VecDeque<usize>,
    /// The same rows, for the list to mark queued ones without a walk of the queue per frame.
    queued: HashSet<usize>,
    /// Progress of the whole request, not only of the batch running now.
    done: usize,
    total: usize,
    /// To start the next batch while the tab is in the background.
    ctx: Option<egui::Context>,
    /// Which request this is: a batch of a canceled one never counts toward the next.
    request: u64,
}

impl StatisticsQueue {
    /// Ends the request: what is queued is dropped, and a later one counts afresh.
    fn reset(&mut self) {
        *self = Self {
            request: self.request.wrapping_add(1),
            ..Self::default()
        };
    }
}

/// At most this many rows of one explicit request: a large folder is measured in the
/// background without an unbounded index list.
const STATISTICS_QUEUE_MAX: usize = 100_000;
/// Rows measured per background batch.
const STATISTICS_BATCH: usize = 16;
/// How long a list sorted by the statistics, under the pointer, waits for results to stop
/// coming before it is re-sorted.
const STATISTICS_SETTLE: Duration = Duration::from_secs(1);
/// How often the listing takes in landed results while more are coming. Re-sorting and
/// re-totalling are proportional to the whole listing; the values themselves show at once.
const STATISTICS_PUBLISH_EVERY: Duration = Duration::from_millis(250);

/// What the listing depends on: tree mode, the shown statuses, the Changes column and its
/// folder totals, and its display filter.
type ViewKey = (bool, bool, bool, [bool; 3], [bool; 2], ChangeFilter);

/// What the status bar's account of the cursor row's statistics depends on: the row, the
/// listing, the column's settings and the statistics work under way.
type CursorStatsKey = (
    Option<usize>,
    [u64; 4],
    [bool; 3],
    StatisticsPolicy,
    Option<(u64, Option<usize>, usize)>,
    (u64, usize),
);

impl Drop for StatisticsJob {
    fn drop(&mut self) {
        self.abort.store(true, Ordering::Relaxed);
    }
}

struct Running {
    progress: Arc<Progress>,
    handle: JoinHandle<Vec<DirItem>>,
    started: Instant,
    /// Wall clock when the compare began (for sync `compared_at`).
    started_at: std::time::SystemTime,
    updated: Instant,
}

/// The panels of the side drawer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FolderPanel {
    Review,
    Verification,
    Baselines,
}

/// What the review pane lists: the files that stand one way, or those changed since they were
/// decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReviewFilter {
    Standing(crate::core::review_state::Standing),
    Changed,
}
impl ReviewFilter {
    fn lists(self, decision: &crate::core::review_state::Decision) -> bool {
        match self {
            ReviewFilter::Standing(standing) => decision.standing() == standing,
            ReviewFilter::Changed => decision.stale,
        }
    }
}

pub struct FolderView {
    /// Whether the side drawer is open, and the panel it shows.
    pub drawer_open: bool,
    /// Whether the drawer was open when last drawn, `None` before that: see
    /// [`widgets::remember_open`].
    drawer_seen: Option<bool>,
    pub drawer_tab: FolderPanel,
    /// An item chosen in the Outline, to go to when the list is next laid out.
    reveal_next: Option<usize>,
    merge_verification: Box<super::merge_verification::FolderVerification>,
    pub workspace: crate::core::review_state::Workspace,
    pub baseline_panel: Box<super::baseline_panel::BaselinePanel>,
    /// What the review pane lists, when not every file.
    review_filter: Option<ReviewFilter>,
    review_fingerprints:
        Option<super::analysis::Task<BTreeMap<String, crate::core::review_state::Prints>>>,
    review_checked: bool,
    review_resume: Option<String>,

    pub roots: Vec<PathBuf>,
    pub file_pairs: Vec<[String; 2]>,
    pub notes: BTreeMap<String, String>,
    note_edit: Option<(String, String)>,
    snapshot_options: Option<Box<DiffOptions>>,
    /// The files of a review that hold the text a converter read, whatever their names say.
    review_converted: HashSet<String>,
    pub display_roots: Vec<String>,
    /// Extracted archives, shared with the tabs that show their files.
    temps: Vec<std::sync::Arc<tempfile::TempDir>>,
    pub items: Vec<DirItem>,
    pub filter_spec: String,
    filter: FileFilter,
    /// For a working folder compared with a revision of it: that folder, and the revision the
    /// first root is a copy of. What Git ignores in the folder is left out whatever the filter
    /// says; Git is asked each time the folders are compared, so what it ignores now is left
    /// out, such as output built after the tab was opened. A job saved from the tab takes the
    /// revision again from the repository rather than this temporary copy.
    revision: Option<(PathBuf, String)>,
    /// The only entries the compare shows, when a side is a copy of only some of a server's
    /// folder (see [`crate::core::remote::fetch_selected`]).
    only: Option<Arc<crate::core::filter::Chosen>>,
    /// The filter a side on a server was fetched with: what it left out is not on that side
    /// here, so the comparison shows only what it keeps, whatever filter is chosen after.
    fetched_filter: Option<FileFilter>,
    /// That filter as it was named, said over the list while another filter is chosen.
    fetched_spec: Option<String>,
    /// The sides on a server fetched without their subfolders (see
    /// [`crate::core::remote::FetchScope`]): they are empty there, so the comparison stays
    /// without subfolders, whatever is chosen after.
    shallow_sides: Vec<usize>,
    /// What the last copy or deletion of folders did and why it failed, said again once the
    /// comparison it started is done.
    op_note: Option<String>,
    fopts: FolderOptions,
    collect_statistics: bool,
    statistics_policy: StatisticsPolicy,
    statistics_job: Option<Box<StatisticsJob>>,
    statistics_failures: Vec<Option<folder::StatisticsFailure>>,
    statistics_descendant_exhausted: HashSet<usize>,
    statistics_filter_work: Option<(ChangeFilter, usize)>,
    statistics_paused: bool,
    statistics_queue: Box<StatisticsQueue>,
    /// Bumped whenever the listing is replaced or its rows are invalidated.
    statistics_generation: u64,
    /// The options of the comparison whose rows are listed; see `statistics_options`.
    statistics_scan: Option<Box<(FolderOptions, DiffOptions)>>,
    dopts: DiffOptions,
    running: Option<Running>,
    elapsed: Option<Duration>,
    expanded: HashSet<String>,
    selected: BTreeSet<usize>,
    /// Start of a Shift range selection, as an index into `visible`.
    anchor: Option<usize>,
    /// Keyboard focus row, as an index into `visible`.
    cursor: Option<usize>,
    sort: (Col, bool),
    visible: Vec<usize>,
    /// Each item's files by how they compare, and every file's, as of the last rebuild.
    tallies: Vec<Tally>,
    directory_stats: Vec<Option<ChangeStats>>,
    directory_stats_right: Vec<Option<ChangeStats>>,
    directory_conflicts: Vec<Option<u64>>,
    total: Tally,
    view_key: Option<ViewKey>,
    /// Time spent on the last list refresh; a running comparison refreshes less often when the
    /// list is expensive to rebuild.
    view_cost: Duration,
    pub status: String,
    confirm: Option<PendingOp>,
    scroll_to: Option<usize>,
    /// Text of the filter field in the filter popup, while it is open.
    filter_edit: Option<String>,
    /// Only items whose name contains this (case-insensitive) are listed, with their folders.
    search: String,
    /// Files *Open all in tabs* has already opened or found open, so the next click opens
    /// the ones the limit left out rather than the same first files again. Cleared once every
    /// listed file has been opened, so a later click can open them again after they are closed.
    diff_tabs_seen: HashSet<String>,
    /// Files *Open all in tabs* started that do not have a tab yet.
    diff_tabs_pending: HashSet<String>,
    focus_search: bool,
    /// Quick preview of the item under the cursor (Space).
    peek: bool,
    peek_cache: Option<(usize, Vec<(PeekKind, String)>)>,
    /// Duration of a comparison that just finished, until the app takes it.
    finished: Option<Duration>,
    /// The item shown in the docked file compare, and how far its compare has got.
    dock: Option<(usize, Dock)>,
    /// Where the docked compare of the item it is loading opens.
    dock_land: Option<Land>,
    /// Counts changes of the items or of how they are listed.
    list_gen: u64,
    /// The file and difference under the cursor among those next and previous stop at.
    nav_text: Option<String>,
    /// What the Changes column says of the row under the cursor, and what it depends on.
    cursor_stats: Option<Box<(CursorStatsKey, Option<String>)>>,
    /// When the last statistics results landed that the listing has yet to show in its order.
    statistics_publish: Option<Instant>,
    /// When the listing last took in landed results.
    statistics_published: Option<Instant>,
    /// The last results to land were a full automatic batch: more are likely to follow, from
    /// the rows drawn this frame or the next, whose batch starts after the listing is updated.
    statistics_more: bool,
    /// Counts the statistics results that landed.
    statistics_epoch: u64,
    /// The [`Self::statistics_epoch`] the folder totals were last worked out at.
    totals_epoch: u64,
    /// The pointer was over the list in the last frame.
    list_hovered: bool,
    /// The way the last step went, for skipping a file that cannot be shown.
    dock_forward: bool,
    /// The last step went through open conflicts only.
    dock_conflicts: bool,
    /// The docked file compare takes the whole of the view, the list hidden.
    pub dock_max: bool,
    /// Share of the view height the dock takes (`0.1`–`0.95`), as last drawn or restored.
    pub dock_ratio: f32,
    /// Apply this dock share on the next draw (session recovery), then clear.
    pending_dock_ratio: Option<f32>,
    /// Expanded folder paths from session recovery, applied once the item list is ready.
    pending_expanded_paths: Option<Vec<String>>,
    /// Open the docked file in a tab of its own, asked from the dock's header, until taken.
    dock_open_tab: bool,
    /// Columns picked from the headings' menu, until the app takes them.
    columns_request: Option<crate::config::FolderColumns>,
    /// The files next and previous step through, in order, while the list and the options
    /// it depends on stay the same.
    stops: std::cell::RefCell<Option<(StopsKey, std::rc::Rc<Stops>)>>,
    /// A message for the status bar, until the app takes it.
    notice: Option<&'static str>,
    /// Text of the "select by name" dialog while it is open.
    select_pattern: Option<String>,
    /// Text of the "go to change location" dialog while it is open.
    goto_location: Option<String>,
    /// Folder actions queued by Go to (ShowAll / FilePane) until the app takes them.
    pending_actions: Vec<FolderAction>,
    /// Item to reveal once status chips / the file pane catch up after Go to.
    pending_reveal: Option<usize>,
    /// A 3-way auto merge being planned, then waiting for confirmation.
    merge_job: Option<JoinHandle<folder_merge::Plan>>,
    merge_plan: Option<folder_merge::Plan>,
    /// Copying or merging files on another thread: how many items it changed and the errors,
    /// and whether to compare again afterwards.
    file_job: Option<(JoinHandle<OpResult>, bool)>,
    /// Set to stop the auto merge running as `file_job`, which then undoes what it changed.
    merge_stop: Option<Arc<AtomicBool>>,
    /// The synchronization of the two folders being previewed or applied.
    sync: Option<Box<SyncDialog>>,
    /// Sides nothing may be copied to or deleted from, such as an extracted Git revision.
    pub read_only: Vec<bool>,
    /// For a side that is a genuine archive extracted to compare, its archive file; edits
    /// made to it are repacked back into this file on save. `None` for every other side,
    /// such as a plain folder or an archive shown read-only (a review snapshot, a web tree).
    archive_sources: Vec<Option<PathBuf>>,
    /// Whether each archive side in `archive_sources` has been edited since it was last
    /// repacked (or opened, if never).
    archive_dirty: Vec<bool>,
    /// Whether each side is a folder fetched over SFTP or FTP, written back to its server on
    /// save by the app (which holds the connection), and whether it was edited since.
    remote_sides: Vec<bool>,
    remote_dirty: Vec<bool>,
    /// Archive files written by saving the archive sides, outer archives they are nested in
    /// included, not yet taken by [`Self::take_written`].
    written: Vec<PathBuf>,
    /// Compare rules file used (a name or path, "" = none); read again on every refresh.
    pub rules: String,
    /// Whether `rules` named a file that could be read the last time it was applied.
    rules_found: bool,
    /// Names of the rules files, listed while the rules popup is open.
    rule_names: Vec<String>,
    /// A rule picked in the docked file compare, until the app takes it.
    rule_request: Option<RuleDraft>,
    /// A layout picked in the docked file compare, until the app takes it.
    layout_choice: Option<crate::config::TextLayout>,
    /// Moved-block detection picked in the docked binary compare, until the app takes it.
    moved_choice: Option<bool>,
    /// Image view preferences picked in the docked image compare, until the app takes them.
    image_prefs: Option<crate::config::ImageViewPrefs>,
    /// The HTML report asked for in the docked file compare, until the app takes it.
    file_report: Option<(String, report::ReportJob)>,
    /// Open compare options, asked from the docked file compare, until the app takes it.
    open_compare_options: bool,
    /// Compare options edited in the chip pulldown, until the app takes them.
    pub pending_diff: Option<DiffOptions>,
    /// Folder list must be rescanned after compare options changed this frame.
    rescan_for_diff: bool,
    /// Paths to re-select and re-open after a compare-options rescan finishes.
    rescan_restore: Option<RescanRestore>,
    /// The last comparison was stopped before comparing every file.
    stopped: bool,
    /// The last comparison broke off with an internal error.
    failed: bool,
    /// The last comparison listed every subfolder, also those on one side only.
    whole_tree: bool,
    /// When the last comparison started, for sync plans that trust identical bytes.
    compared_at: Option<std::time::SystemTime>,
    id: egui::Id,
}

#[derive(Clone, Copy)]
enum PeekKind {
    Plain,
    Meta,
    Hunk,
    Add,
    Del,
}

/// Files larger than this are not loaded for the quick preview.
const PEEK_MAX_BYTES: u64 = 4 << 20;
const PEEK_MAX_LINES: usize = 5000;
/// Checks that show or hide the folder list's columns, and one that writes sizes short.
pub fn columns_menu(ui: &mut Ui, c: &mut crate::config::FolderColumns) {
    for (on, key) in [
        (&mut c.result, "col.result"),
        (&mut c.changes, "col.changes"),
        (&mut c.modified, "col.modified"),
        (&mut c.side_modified, "view.col_side_modified"),
        (&mut c.sizes, "view.col_sizes"),
        (&mut c.ext, "col.ext"),
    ] {
        if widgets::menu_check(ui, *on, tr(key), "").clicked() {
            *on = !*on;
        }
    }
    ui.separator();
    // The Changes column's own options, together, and only while it is shown.
    ui.add_enabled_ui(c.changes, |ui| {
        widgets::submenu(ui, tr("folder.stats_options"), |ui| {
            change_statistics_menu(ui, c)
        });
    });
    if widgets::menu_check(ui, c.compact_sizes, tr("view.compact_sizes"), "")
        .on_hover_text(tr("view.compact_sizes_tip"))
        .clicked()
    {
        c.compact_sizes = !c.compact_sizes;
    }
}

/// Keeps the right end of a heading cell for the columns' menu button and returns where it
/// goes: the cell's own heading and sort mark stop short of it.
fn reserve_columns_button(ui: &mut Ui) -> egui::Rect {
    let cell = ui.max_rect();
    let side = theme::icon_px(16.0);
    let rect = egui::Rect::from_center_size(
        egui::pos2(cell.right() - 0.5 * side - 2.0, cell.center().y),
        egui::Vec2::splat(side),
    );
    let left = (rect.left() - 2.0 - cell.left()).max(0.0);
    ui.set_max_width(left);
    let mut clip = ui.clip_rect();
    clip.max.x = clip.max.x.min(cell.left() + left);
    ui.set_clip_rect(clip);
    rect
}

use crate::core::folder::CompareMethod;
use crate::core::folder_statistics::{
    label_value, Basis, ChangeStats, FileStatistics, Measured, Origin, Provenance, Unit,
};

/// The options of the Changes column: what it draws, when it measures, what it shows.
fn change_statistics_menu(ui: &mut Ui, c: &mut crate::config::FolderColumns) {
    if widgets::menu_check(ui, c.change_counts, tr("folder.change_counts"), "").clicked() {
        c.change_counts = !c.change_counts;
    }
    if widgets::menu_check(ui, c.stacked_changes, tr("folder.stats_stacked"), "")
        .on_hover_text(tr("folder.stats_stacked_tip"))
        .clicked()
    {
        c.stacked_changes = !c.stacked_changes;
    }
    if widgets::menu_check(
        ui,
        c.directory_changes,
        tr("folder.stats_folder_totals"),
        "",
    )
    .on_hover_text(tr("folder.stats_folder_totals_tip"))
    .clicked()
    {
        c.directory_changes = !c.directory_changes;
    }
    ui.separator();
    widgets::submenu(ui, tr("folder.stats_policy"), |ui| {
        for policy in StatisticsPolicy::ALL {
            if widgets::menu_check(ui, c.statistics_policy == policy, tr(policy.key()), "")
                .on_hover_text(tr(policy.tip_key()))
                .clicked()
            {
                c.statistics_policy = policy;
            }
        }
    });
    widgets::submenu(ui, tr("folder.stats_filter"), |ui| {
        for filter in ChangeFilter::ALL {
            if widgets::menu_check(ui, c.change_filter == filter, &filter.label(), "").clicked() {
                c.change_filter = filter;
            }
        }
        ui.separator();
        let custom = matches!(c.change_filter, ChangeFilter::Range { .. });
        let (mut min, mut max) = match c.change_filter {
            ChangeFilter::Range { min, max } => (min.min(max).min(100), max.max(min).min(100)),
            _ => (0, 100),
        };
        if widgets::menu_check(ui, custom, tr("folder.stats_filter_range"), "").clicked() {
            c.change_filter = ChangeFilter::Range { min, max };
        }
        // Editing a bound applies the range at once; the menu stays open to adjust both.
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.add_space(MENU_INDENT);
            let caption = ui.label(tr("folder.stats_filter_min")).id;
            changed |= ui
                .add(egui::DragValue::new(&mut min).range(0..=max).suffix("%"))
                .labelled_by(caption)
                .changed();
            let caption = ui.label(tr("folder.stats_filter_max")).id;
            changed |= ui
                .add(egui::DragValue::new(&mut max).range(min..=100).suffix("%"))
                .labelled_by(caption)
                .changed();
        });
        if changed {
            c.change_filter = ChangeFilter::Range { min, max };
        }
    });
}

/// How far the custom range's fields are indented, to line up with the labels above.
const MENU_INDENT: f32 = 20.0;

/// Aggregate measured changes, not the number of different file identities. Unlike
/// units (or files without an exact denominator) use file-size-weighted magnitudes.
#[derive(Clone, Copy, Default)]
struct DirectoryMagnitude {
    unit: Option<Unit>,
    changed: u64,
    total: u64,
    weight: f64,
    weighted_changes: f64,
    estimated: bool,
    incomplete: bool,
}

impl DirectoryMagnitude {
    fn add(&mut self, metric: Option<ChangeStats>, fraction: f64, weight: u64) {
        let weight = weight.max(1) as f64;
        self.weight += weight;
        self.weighted_changes += weight * fraction;
        if let Some(m) = metric.filter(|m| m.unit != Unit::VerifiedEqual) {
            self.merge(Self {
                unit: Some(m.unit),
                changed: m.changed,
                total: m.total,
                ..Self::default()
            });
        } else {
            self.estimated = true;
        }
    }

    fn merge(&mut self, other: Self) {
        self.incomplete |= other.incomplete;
        self.estimated |= other.estimated;
        self.weight += other.weight;
        self.weighted_changes += other.weighted_changes;
        if let Some(unit) = other.unit {
            self.estimated |= self.unit.is_some_and(|u| u != unit);
            self.unit = Some(unit);
            match (
                self.changed.checked_add(other.changed),
                self.total.checked_add(other.total),
            ) {
                (Some(changed), Some(total)) => {
                    self.changed = changed;
                    self.total = total;
                }
                _ => self.estimated = true,
            }
        }
    }

    fn metric(self) -> Option<ChangeStats> {
        if self.incomplete || self.weight == 0.0 {
            return None;
        }
        if let Some(unit) = self.unit.filter(|_| !self.estimated) {
            return Some(ChangeStats {
                unit,
                changed: self.changed,
                total: self.total,
                blocks: None,
                breakdown: None,
            });
        }
        // Normalized ratio only: these integers are not actual byte or line counts.
        let total = 1_000_000;
        let ratio = (self.weighted_changes / self.weight).clamp(0.0, 1.0);
        let mut changed = (ratio * total as f64).round() as u64;
        if ratio > 0.0 && ratio < 1.0 {
            changed = changed.clamp(1, total - 1);
        }
        Some(ChangeStats {
            unit: Unit::FolderMagnitude,
            changed,
            total,
            blocks: None,
            breakdown: None,
        })
    }
}

/// In a three-way comparison, each base-to-side pair has its own denominator and
/// completeness. A missing right-side measurement must not erase a known left ratio.
fn directory_statistics(
    items: &[DirItem],
    complete: bool,
    method: CompareMethod,
    panes: usize,
    right: bool,
) -> Vec<Option<ChangeStats>> {
    let mut result = vec![None; items.len()];
    if !complete
        || !matches!(
            method,
            CompareMethod::FullContents
                | CompareMethod::QuickContents
                | CompareMethod::BinaryContents
        )
    {
        return result;
    }
    let (a, b) = if panes == 2 {
        (0, 1)
    } else if right {
        (1, 2)
    } else {
        (1, 0)
    };
    let mut counts = vec![DirectoryMagnitude::default(); items.len()];
    for (i, it) in items.iter().enumerate().rev() {
        let mut aggregate = counts[i];
        let unfinished = matches!(
            it.status,
            CmpStatus::Error | CmpStatus::Pending | CmpStatus::NotCompared
        );
        // A file outside this pair (an unreadable Right-only file, say) does not make the
        // Base-to-Left total incomplete; a folder that could not be listed does.
        aggregate.incomplete |= unfinished && (it.is_dir || it.exists[a] || it.exists[b]);
        if !it.is_dir && !aggregate.incomplete {
            match (it.exists[a], it.exists[b]) {
                (false, false) => {}
                (true, false) | (false, true) => {
                    let weight = it.size[a].or(it.size[b]);
                    if let Some(weight) = weight {
                        aggregate.add(None, 1.0, weight);
                    } else {
                        aggregate.incomplete = true;
                    }
                }
                (true, true) => {
                    let metric = if panes == 2 {
                        match it.statistics() {
                            Some(FileStatistics::TwoWay(m)) => Some(*m),
                            _ => (it.status == CmpStatus::Identical)
                                .then(ChangeStats::verified_equal),
                        }
                    } else {
                        let (left, r, _) = three_way_metrics(it, method);
                        if right {
                            r
                        } else {
                            left
                        }
                    };
                    if let (Some(metric), Some(a), Some(b)) = (metric, it.size[a], it.size[b]) {
                        aggregate.add(Some(metric), metric.fraction(), a.max(b));
                    } else {
                        aggregate.incomplete = true;
                    }
                }
            }
        }
        if it.is_dir {
            result[i] = aggregate.metric();
        }
        if let Some(p) = it.parent.filter(|&p| p < i) {
            counts[p].merge(aggregate);
        }
    }
    result
}

fn displayed_metric(
    it: &DirItem,
    directory: Option<ChangeStats>,
    method: CompareMethod,
    panes: usize,
) -> Option<ChangeStats> {
    if it.is_dir {
        return directory;
    }
    if panes != 2 || !it.exists[..panes].iter().all(|&e| e) {
        return None;
    }
    if it.status == CmpStatus::Identical
        && matches!(
            method,
            CompareMethod::FullContents
                | CompareMethod::QuickContents
                | CompareMethod::BinaryContents
        )
    {
        return it
            .statistics()
            .and_then(FileStatistics::two_way)
            .or(Some(ChangeStats::verified_equal()));
    }
    if it.status == CmpStatus::Different {
        return it.statistics().and_then(FileStatistics::two_way);
    }
    None
}

fn three_way_metrics(
    it: &DirItem,
    method: CompareMethod,
) -> (Option<ChangeStats>, Option<ChangeStats>, Option<u64>) {
    if it.is_dir || !content_method(method) {
        return (None, None, None);
    }
    let all = it.exists.iter().all(|&e| e);
    let measured = match it.statistics() {
        Some(FileStatistics::ThreeWay(t)) => (t.left, t.right, t.conflicts),
        _ => (None, None, None),
    };
    match it.status {
        CmpStatus::Identical if all => (
            Some(ChangeStats::verified_equal()),
            Some(ChangeStats::verified_equal()),
            Some(0),
        ),
        CmpStatus::Different if all => {
            // The scan's pairwise verdicts prove which side, if any, still equals Base.
            let equal = |side| (it.diff_side == Some(side)).then(ChangeStats::verified_equal);
            (
                measured.0.or_else(|| equal(2)),
                measured.1.or_else(|| equal(0)),
                measured.2,
            )
        }
        // Base and one side: that pair was measured on request; the other is a deletion.
        CmpStatus::Unique if it.exists[1] => (measured.0, measured.1, None),
        _ => (None, None, None),
    }
}

fn metric_description(metric: Option<ChangeStats>) -> String {
    metric.map_or_else(|| "—".into(), ChangeStats::description)
}

/// Whether a comparison method read the contents, so that equality is a content result.
fn content_method(method: CompareMethod) -> bool {
    matches!(
        method,
        CompareMethod::FullContents | CompareMethod::QuickContents | CompareMethod::BinaryContents
    )
}

/// Why a folder shows no aggregate. Walks its subtree, so it is asked only on hover.
fn directory_reason(
    items: &[DirItem],
    idx: usize,
    panes: usize,
    method: CompareMethod,
    complete: bool,
) -> String {
    if !content_method(method) {
        return trf(
            "folder.stats_method",
            &[("method", tr(method.key()).into())],
        );
    }
    if !complete {
        return tr("folder.stats_dir_incomplete").into();
    }
    let (mut files, mut changed, mut measured, mut failed) = (0usize, 0usize, 0usize, 0usize);
    let mut pending = items[idx].children.clone();
    while let Some(i) = pending.pop() {
        let it = &items[i];
        if it.is_dir {
            pending.extend(it.children.iter().copied());
            continue;
        }
        files += 1;
        match it.status {
            CmpStatus::Error | CmpStatus::Pending | CmpStatus::NotCompared => failed += 1,
            CmpStatus::Different | CmpStatus::Unique
                if it.exists[..panes].iter().all(|&e| e)
                    || folder::three_way_partial(it, panes) =>
            {
                changed += 1;
                measured += usize::from(it.change_stats.is_some());
            }
            _ => {}
        }
    }
    if files == 0 {
        return tr("folder.stats_no_files").into();
    }
    if changed == 0 && failed == 0 {
        return tr("folder.stats_unavailable").into();
    }
    let mut text = trf(
        "folder.stats_partial",
        &[
            ("done", measured.to_string()),
            ("total", changed.to_string()),
        ],
    );
    if failed > 0 {
        text.push('\n');
        text.push_str(&trf(
            "folder.stats_partial_failed",
            &[("n", failed.to_string())],
        ));
    }
    text
}

/// Conflict blocks of a folder's three-way files: unknown unless every file's is known.
/// A file added on one side only cannot conflict; any other partial presence is unknown.
fn directory_conflicts(items: &[DirItem], complete: bool) -> Vec<Option<u64>> {
    let mut sums: Vec<Option<u64>> = vec![Some(0); items.len()];
    let mut result = vec![None; items.len()];
    if !complete {
        return result;
    }
    for (i, it) in items.iter().enumerate().rev() {
        let mut sum = sums[i];
        if !it.is_dir {
            let own = match (it.status, it.exists) {
                (CmpStatus::Identical, [true, true, true]) => Some(0),
                (CmpStatus::Different, [true, true, true]) => match it.statistics() {
                    Some(FileStatistics::ThreeWay(t)) => t.conflicts,
                    _ => None,
                },
                (
                    CmpStatus::Different | CmpStatus::Unique,
                    [true, false, false] | [false, false, true],
                ) => Some(0),
                _ => None,
            };
            sum = sum.zip(own).and_then(|(a, b)| a.checked_add(b));
        } else {
            result[i] = sum;
        }
        if let Some(p) = it.parent.filter(|&p| p < i) {
            sums[p] = sums[p].zip(sum).and_then(|(a, b)| a.checked_add(b));
        }
    }
    result
}

/// The bar widths of a measured change, at least one point for each nonzero part so a
/// tiny change stays visible; the label and tooltip carry the exact value.
fn bar_widths(parts: &[u64], total: u64, width: f32) -> Vec<f32> {
    let mut widths: Vec<f32> = parts
        .iter()
        .map(|&count| {
            if count == 0 || total == 0 {
                0.0
            } else {
                (width * (count as f64 / total as f64) as f32).max(1.0)
            }
        })
        .collect();
    // The minimums can overflow the track: take the excess from the largest parts first,
    // never below their own minimum, so the order and the smallest marks stay.
    let mut excess = widths.iter().sum::<f32>() - width;
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by(|&a, &b| widths[b].total_cmp(&widths[a]));
    for i in order {
        if excess <= 0.0 {
            break;
        }
        let cut = (widths[i] - 1.0).clamp(0.0, excess);
        widths[i] -= cut;
        excess -= cut;
    }
    widths
}

/// How the folder list draws the Changes cells.
#[derive(Clone, Copy)]
struct StatsStyle<'a> {
    method: CompareMethod,
    show_counts: bool,
    stacked: bool,
    colors: &'a Colors,
    selected: bool,
}

impl StatsStyle<'_> {
    fn text_color(&self, ui: &Ui) -> Color32 {
        let pal = widgets::pal(ui);
        if self.selected {
            pal.text_selected
        } else {
            pal.text
        }
    }
}

/// The marker of a cell without a measurement: pending work, a failure, or nothing known.
fn unmeasured_marker(it: &DirItem) -> &'static str {
    match it.status {
        CmpStatus::Pending => "…",
        CmpStatus::Error => "!",
        _ => "—",
    }
}

/// An unmeasured cell: a short marker, never a number, and why on hover.
fn draw_unmeasured(ui: &mut Ui, marker: &str, style: &StatsStyle, reason: impl FnOnce() -> String) {
    let color = style.text_color(ui);
    // Right-aligned where a percentage would be, so the column reads as one.
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add(
            egui::Label::new(egui::RichText::new(marker).color(color.gamma_multiply(0.7)))
                .selectable(false),
        )
        .on_hover_ui(|ui| {
            ui.label(reason());
        });
    });
}

fn draw_three_way_stats(
    ui: &mut Ui,
    (left, right, conflicts): (Option<ChangeStats>, Option<ChangeStats>, Option<u64>),
    provenance: Option<Provenance>,
    style: &StatsStyle,
    reason: impl FnOnce() -> String,
) {
    let percent = |m: Option<ChangeStats>| m.map_or_else(|| "—".into(), ChangeStats::percent);
    let (l, r) = (percent(left), percent(right));
    let mut labels = Vec::with_capacity(3);
    if let Some(n) = conflicts.filter(|&n| n > 0) {
        labels.push(format!("{l} / {r} · !{n}"));
    }
    labels.push(format!("{l} / {r}"));
    labels.push(format!("{l}/{r}"));
    let pal = widgets::pal(ui);
    let color = style.text_color(ui);
    let width = ui.available_width();
    let unknown = left.is_none() || right.is_none();
    // The widest form that fits, at the normal size and then the small one; the tooltip
    // keeps everything a narrow column leaves out.
    let font = |small: bool| {
        let mut font = egui::TextStyle::Body.resolve(ui.style());
        if small {
            font.size = theme::size::small();
        }
        font
    };
    let (label, small) = fit_label(&labels, |text, small| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font(small), Color32::PLACEHOLDER)
            .size()
            .x
            <= width - 2.0
    });
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let mut text = egui::RichText::new(label).color(color);
        if small {
            text = text.size(theme::size::small());
        }
        ui.add(egui::Label::new(text).truncate().selectable(false));
        let remaining = ui.available_width();
        let bar_width = remaining.min(64.0 * theme::ui_scale());
        if bar_width >= 12.0 && (left.is_some() || right.is_some()) {
            // Independent magnitudes, sharing the same left edge and full track width.
            // Unknown is not a zero-length measurement: leave its track absent.
            let (space, _) = ui.allocate_exact_size(vec2(remaining, 12.0), Sense::hover());
            for (index, (metric, side)) in [(left, 0), (right, 2)].into_iter().enumerate() {
                let Some(metric) = metric else {
                    continue;
                };
                let start = space.min + vec2(0.0, index as f32 * 7.0);
                let track = egui::Rect::from_min_size(start, vec2(bar_width, 5.0));
                ui.painter().rect_filled(track, 2.0, pal.border);
                let fill = bar_widths(&[metric.changed], metric.total, bar_width)[0];
                if fill > 0.0 {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(start, vec2(fill, track.height())),
                        2.0,
                        widgets::side_color(ui, side, 3),
                    );
                }
            }
        }
    })
    .response
    .on_hover_ui(|ui| {
        let side = |to: usize, metric: Option<ChangeStats>| {
            label_value(
                &format!("{} → {}", side_name(1, 3), side_name(to, 3)),
                &metric_description(metric),
            )
        };
        ui.label(
            [
                side(0, left),
                side(2, right),
                label_value(
                    tr("folder.stats_conflicts"),
                    &conflicts.map_or_else(|| "—".into(), |n| n.to_string()),
                ),
                provenance_line(provenance, style.method),
            ]
            .join("\n"),
        );
        if unknown {
            ui.label(egui::RichText::new(reason()).small());
        }
    });
}

/// The first of `labels`, widest first, that `fits` at the normal size, else the first that
/// fits small; the last, small and truncated, when none does.
fn fit_label(labels: &[String], fits: impl Fn(&str, bool) -> bool) -> (String, bool) {
    for small in [false, true] {
        if let Some(label) = labels.iter().find(|l| fits(l, small)) {
            return (label.clone(), small);
        }
    }
    (labels.last().cloned().unwrap_or_default(), true)
}

/// The tooltip of a measured cell: what was compared, the exact ratio and its breakdown.
fn change_tooltip(it: &DirItem, stats: ChangeStats, method: CompareMethod) -> String {
    let mut lines = Vec::new();
    if !it.is_dir {
        lines.push(format!(
            "{} — {} → {}",
            it.name,
            side_name(0, 2),
            side_name(1, 2)
        ));
    }
    lines.extend(change_details(stats));
    lines.push(provenance_line(
        it.change_stats.as_deref().map(|m| m.provenance),
        method,
    ));
    lines.join("\n")
}

/// The method a value was measured with and, for a file's own value, what measured it. A
/// folder's total, or the zero of a file the comparison found equal, has only the method.
fn provenance_line(provenance: Option<Provenance>, method: CompareMethod) -> String {
    match provenance {
        Some(p) => format!("{} · {}", tr(p.method.key()), tr(p.origin.label_key())),
        None => tr(method.key()).into(),
    }
}

/// A measured value in words: its unit and ratio, then its blocks and breakdown where known.
fn change_details(stats: ChangeStats) -> Vec<String> {
    let unit = stats.unit_label();
    let mut lines = Vec::new();
    match stats.unit {
        Unit::VerifiedEqual => lines.push(unit.into()),
        Unit::FolderMagnitude => lines.push(label_value(unit, &stats.percent())),
        _ => {
            lines.push(label_value(
                unit,
                &format!("{} ({}/{})", stats.percent(), stats.changed, stats.total),
            ));
            if let Some(blocks) = stats.blocks {
                lines.push(trf("folder.stats_blocks", &[("n", blocks.to_string())]));
            }
            if let Some(b) = stats.breakdown {
                lines.push(trf(
                    "folder.stats_breakdown",
                    &[
                        ("u", b.unchanged.to_string()),
                        ("m", b.modified.to_string()),
                        ("a", b.added.to_string()),
                        ("d", b.removed.to_string()),
                        ("i", b.ignored.to_string()),
                    ],
                ));
                if let Some(n) = b.moved {
                    lines.push(trf("folder.stats_moved", &[("n", n.to_string())]));
                }
            }
        }
    }
    lines
}

fn draw_change_stats(ui: &mut Ui, it: &DirItem, stats: ChangeStats, style: &StatsStyle) {
    let pal = widgets::pal(ui);
    let color = style.text_color(ui);
    let colors = style.colors;
    let width = ui.available_width();
    let response = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add(
            egui::Label::new(egui::RichText::new(stats.percent()).color(color)).selectable(false),
        );
        if style.show_counts && width >= 135.0 * theme::ui_scale() {
            let text = if it.is_dir && stats.unit != Unit::FolderMagnitude {
                Some(format!("{}/{}", stats.changed, stats.total))
            } else {
                stats
                    .blocks
                    .filter(|&n| n > 0)
                    .map(|n| trf("folder.stats_short_count", &[("n", n.to_string())]))
            };
            if let Some(text) = text {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(text)
                            .size(theme::size::small())
                            .color(color),
                    )
                    .truncate()
                    .selectable(false),
                );
            }
        }
        let remaining = ui.available_width();
        let bar_width = remaining.min(64.0 * theme::ui_scale());
        if bar_width >= 12.0 {
            // Reserve the entire remaining cell so the bar begins at the left edge,
            // regardless of the width of the right-aligned percentage or count.
            let (space, _) = ui.allocate_exact_size(vec2(remaining, 7.0), Sense::hover());
            let rect = egui::Rect::from_min_size(space.min, vec2(bar_width, space.height()));
            ui.painter().rect_filled(rect, 2.0, pal.border);
            if let Some(b) = stats.breakdown.filter(|_| style.stacked && stats.total > 0) {
                let parts = [
                    (b.added, colors.added_marker),
                    (b.modified, colors.change_marker),
                    (b.removed, colors.removed_marker),
                ];
                let widths = bar_widths(&parts.map(|(n, _)| n), stats.total, bar_width);
                let mut x = rect.min.x;
                for ((_, color), w) in parts.into_iter().zip(widths) {
                    if w > 0.0 {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(x, rect.top()),
                                egui::pos2((x + w).min(rect.right()), rect.bottom()),
                            ),
                            0.0,
                            color,
                        );
                    }
                    x += w;
                }
            } else {
                let fill = bar_widths(&[stats.changed], stats.total, bar_width)[0];
                if fill > 0.0 {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(rect.min, vec2(fill, rect.height())),
                        2.0,
                        colors.change_marker,
                    );
                }
            }
        }
    });
    response.response.on_hover_ui(|ui| {
        ui.label(change_tooltip(it, stats, style.method));
    });
}

/// The starting widths of the folder list's columns at the step the fit chose (`at_step`),
/// with the headings that would be cut widened to what they need (`needs`, zero for one not
/// measured) while `budget` holds: the Changes column's first (`changes`), then the others
/// from the left. The room is what the last column, which takes the rest, would otherwise
/// have had, so the step stays as chosen and a heading never costs another column its width.
/// Returns which columns were widened, one bit each, with the widths.
fn whole_headings(
    at_step: &[f32],
    needs: &[f32],
    changes: &[bool],
    budget: f32,
) -> (u64, Vec<f32>) {
    let mut widths = at_step.to_vec();
    let mut room = budget - widths.iter().sum::<f32>();
    let mut widened = 0_u64;
    let first = changes.iter().position(|&c| c);
    for i in first
        .into_iter()
        .chain((0..widths.len()).filter(|&i| Some(i) != first))
    {
        let more = needs[i] - widths[i];
        if more > 0.0 && more <= room {
            widths[i] += more;
            room -= more;
            widened |= 1 << i.min(63);
        }
    }
    (widened, widths)
}

/// The heading of a column of the folder list.
fn column_heading(col: Col, n: usize) -> String {
    match col {
        Col::Name => tr("col.name").into(),
        Col::Folder => tr("col.folder").into(),
        Col::Result => tr("col.result").into(),
        Col::Changes | Col::ChangeCount | Col::ChangeRight | Col::ChangeConflicts => {
            tr("col.changes").into()
        }
        Col::Modified => tr("col.modified").into(),
        Col::SideModified(s) => trf("col.side_date", &[("side", side_name(s, n).to_string())]),
        Col::Size(s) => trf("col.side_size", &[("side", side_name(s, n).to_string())]),
        Col::Ext => tr("col.ext").into(),
    }
}

/// The share of the folder view the docked file compare takes until it is resized.
pub(crate) const DOCK_RATIO: f32 = 0.45;

/// Out-params of [`dock_header`]: which strip actions the caller should take after the frame.
struct DockHeaderOut<'a> {
    open_tab: &'a mut bool,
    toggle_max: &'a mut bool,
    prev: &'a mut bool,
    next: &'a mut bool,
}

/// Scan strip above the docked preview: relative path, difference counter, previous / next, and
/// open in a full tab. Editing and deeper views stay in that tab so the list stays high-density.
fn dock_header(
    ui: &mut Ui,
    path: Option<&str>,
    diff: Option<(Option<usize>, usize)>,
    can_open: bool,
    maximized: bool,
    out: DockHeaderOut<'_>,
) {
    let p = widgets::pal(ui);
    let strip = egui::Frame::new()
        .fill(p.background)
        .inner_margin(egui::Margin::symmetric(theme::space::MD, theme::space::XXS))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // RTL so trailing controls take their natural width first; the path is last and
            // truncates into whatever width remains (deep trees must not clip Prev/Next/Open).
            widgets::button_row(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::ghost_icon_button_enabled(
                        ui,
                        can_open,
                        Icon::OpenTab,
                        tr("dock.open_tab"),
                    )
                    .clicked()
                    {
                        *out.open_tab = true;
                    }
                    // Only while maximized: the scan layout keeps the list visible otherwise.
                    if maximized
                        && widgets::icon_button(ui, Icon::Restore, tr("dock.restore")).clicked()
                    {
                        *out.toggle_max = true;
                    }
                    if let Some((pos, total)) = diff {
                        let can_step = total > 0;
                        if widgets::icon_button_enabled(
                            ui,
                            can_step,
                            Icon::Next,
                            &Cmd::NextDiff.tip(),
                        )
                        .clicked()
                        {
                            *out.next = true;
                        }
                        if widgets::icon_button_enabled(
                            ui,
                            can_step,
                            Icon::Prev,
                            &Cmd::PrevDiff.tip(),
                        )
                        .clicked()
                        {
                            *out.prev = true;
                        }
                        let counter = match pos {
                            Some(n) => format!("{} / {total}", n + 1),
                            None => format!("– / {total}"),
                        };
                        let spoken = match pos {
                            Some(n) => trf(
                                "msg.diff_of",
                                &[("n", (n + 1).to_string()), ("total", total.to_string())],
                            ),
                            None => trf("msg.diff_count", &[("total", total.to_string())]),
                        };
                        let chip = widgets::chip(ui, &counter, p.text, p.control);
                        widgets::announce_as(ui, &chip, &spoken, false);
                        chip.on_hover_text(&spoken);
                    }
                    // Named for tests and screen readers; the old "Preview" title is omitted so
                    // the path stays the primary signal.
                    let label = path.unwrap_or(tr("dock.title"));
                    let path_resp = ui.add(
                        egui::Label::new(
                            egui::RichText::new(label)
                                .font(theme::semibold(theme::size::control()))
                                .color(p.text),
                        )
                        .truncate()
                        .sense(Sense::click()),
                    );
                    // Double-click the path to give the preview the whole view (or the list back).
                    if path_resp.double_clicked() {
                        *out.toggle_max = true;
                    }
                    path_resp.on_hover_text(if maximized {
                        tr("dock.restore")
                    } else {
                        tr("dock.maximize")
                    });
                });
            });
        });
    let rect = strip.response.rect;
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        egui::Stroke::new(1.0_f32, p.border),
    );
}

/// Files larger than this are not loaded into the docked file compare.
const DOCK_MAX_BYTES: u64 = 8 << 20;
/// The docked file compare loads once the selection has stayed this long on an item, so
/// moving through the list with the arrow keys does not load every file on the way.
const DOCK_DELAY: Duration = Duration::from_millis(150);

/// The docked file compare of one kind OxideMerge opens in a tab.
enum DockView {
    Text(Box<TextView>),
    Binary(Box<BinaryView>),
    Image(Box<ImageView>),
}

impl DockView {
    fn diff_position(&self) -> (Option<usize>, usize) {
        match self {
            DockView::Text(v) => v.diff_position(),
            DockView::Binary(v) => v.diff_position(),
            DockView::Image(v) => v.diff_position(),
        }
    }

    fn go_to_diff(&mut self, n: usize) {
        match self {
            DockView::Text(v) => v.go_to_diff(n),
            DockView::Binary(v) => v.go_to_diff(n),
            DockView::Image(v) => v.go_to_diff(n),
        }
    }

    fn select_block(&mut self, block: usize) -> bool {
        match self {
            DockView::Text(v) if block < v.diff.blocks.len() => {
                v.select_block(block);
                true
            }
            _ => false,
        }
    }

    fn first_diff(&mut self) {
        match self {
            DockView::Text(v) => v.first_diff(),
            DockView::Binary(v) => v.first_diff(),
            DockView::Image(v) => v.first_diff(),
        }
    }

    fn last_diff(&mut self) {
        match self {
            DockView::Text(v) => v.last_diff(),
            DockView::Binary(v) => v.last_diff(),
            DockView::Image(v) => v.last_diff(),
        }
    }

    fn next_diff(&mut self, conflicts: bool) -> bool {
        match self {
            DockView::Text(v) => v.next_diff(conflicts),
            DockView::Binary(v) if !conflicts => v.next_diff(),
            DockView::Image(v) if !conflicts => v.next_diff(),
            DockView::Binary(_) | DockView::Image(_) => false,
        }
    }

    fn prev_diff(&mut self, conflicts: bool) -> bool {
        match self {
            DockView::Text(v) => v.prev_diff(conflicts),
            DockView::Binary(v) if !conflicts => v.prev_diff(),
            DockView::Image(v) if !conflicts => v.prev_diff(),
            DockView::Binary(_) | DockView::Image(_) => false,
        }
    }

    /// Open conflicts only exist in a text merge; binary and image have none.
    fn edge_conflict(&mut self, first: bool) -> bool {
        match self {
            DockView::Text(v) => v.edge_conflict(first),
            DockView::Binary(_) | DockView::Image(_) => false,
        }
    }

    /// Keeps every side read-only for the preview: unlocking would only edit a temporary view.
    fn lock_preview(&mut self) {
        match self {
            DockView::Text(_) => {}
            DockView::Binary(v) => {
                v.preview = true;
                v.read_only.fill(true);
            }
            DockView::Image(v) => {
                v.preview = true;
                v.read_only.fill(true);
            }
        }
    }

    fn release_recomputable_caches(&mut self) {
        match self {
            DockView::Text(v) => v.release_recomputable_caches(),
            DockView::Binary(v) => v.release_recomputable_caches(),
            DockView::Image(v) => v.release_recomputable_caches(),
        }
    }
}

enum Dock {
    Waiting(Instant),
    Loading(std::sync::mpsc::Receiver<DockLoad>),
    /// The compare, or `None` when the item cannot be previewed, with the files' modification
    /// times and when they were last checked, to load it again when a file is saved.
    Ready(Option<DockView>, Vec<Option<SystemTime>>, Instant),
    /// The files could not be read.
    Failed(String),
}

/// The docked compare of a file, `None` when it cannot be previewed, or why it failed.
type DockLoad = Result<(Option<DockView>, Option<Arc<Measured>>), String>;

/// Where the docked compare of the item it is loading opens: at its first or last difference,
/// or the difference it showed before it was loaded again, then moved on by the next (+1) and
/// previous (-1) steps asked for while it loaded.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Land {
    item: usize,
    at: LandAt,
    steps: isize,
    /// Open conflicts only: a file without one is passed over.
    conflicts: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum LandAt {
    First,
    Last,
    /// Significant (non-ignored) difference index, as used when reloading a dock.
    Nth(usize),
    /// Raw `DiffResult` block index from a shareable `oxidemerge:v1:hunk:…` location.
    Block(usize),
}

/// Selection and dock target kept across a compare-options rescan (paths, not indices).
#[derive(Clone, Debug)]
struct RescanRestore {
    selected: Vec<String>,
    /// Cursor / focus path; falls back to the docked file or first selection.
    focus: Option<String>,
}

impl Land {
    fn new(item: usize, first: bool) -> Self {
        Land {
            item,
            at: if first { LandAt::First } else { LandAt::Last },
            steps: 0,
            conflicts: false,
        }
    }

    fn conflict(item: usize, first: bool) -> Self {
        Land {
            conflicts: true,
            ..Land::new(item, first)
        }
    }
}

/// What the files stepped through depend on besides the list: tree mode and the status chips.
type StopsKey = (u64, bool, bool, bool, [bool; 3]);

/// The order next and previous go through items in, and the files they stop at.
struct Stops {
    /// The files stopped at, in order.
    files: Vec<usize>,
    /// The place of each item in the order, by item; `None` for an item not in it.
    rank: Vec<Option<usize>>,
    /// The item of each path in the order.
    item: HashMap<String, usize>,
}

/// How often the docked file compare checks whether its files changed.
const DOCK_RECHECK: Duration = Duration::from_secs(1);

fn mtimes(it: &DirItem, roots: &[PathBuf]) -> Vec<Option<SystemTime>> {
    roots
        .iter()
        .map(|r| {
            std::fs::metadata(it.path(r))
                .and_then(|m| m.modified())
                .ok()
        })
        .collect()
}

/// Whether the docked file compare may show `it`, before reading it. A file missing on a side
/// is not compared there. Any format OxideMerge opens in a tab (text, binary, image) is allowed
/// when every side is present and small enough.
fn may_dock(it: &DirItem, n: usize) -> bool {
    !it.is_dir
        && it.exists[..n].iter().all(|&e| e)
        && it.size[..n]
            .iter()
            .all(|s| s.unwrap_or(0) <= DOCK_MAX_BYTES)
}

/// How the docked compare should open `it`: the same kinds a tab would use. Files that a
/// converter reads stay text; image only when every side is an image (a mixed pair falls back
/// to binary so `ImageView::load` does not fail on a non-image side).
fn dock_kind(it: &DirItem, roots: &[PathBuf], opts: &DiffOptions) -> FileKind {
    let paths: Vec<PathBuf> = roots.iter().map(|r| it.path(r)).collect();
    if unpacker::are_images(opts, &paths) {
        return FileKind::Image;
    }
    if paths.iter().any(|p| unpacker::find(opts, p).is_some()) {
        return FileKind::Text;
    }
    let is_text = |p| matches!(text::detect_kind(p), FileKind::Text | FileKind::Web);
    if it.binary || !paths.iter().all(|p| is_text(p)) {
        FileKind::Binary
    } else {
        FileKind::Text
    }
}

/// The files of `it` for a docked text compare.
fn load_dock_docs(
    it: &DirItem,
    roots: &[PathBuf],
    opts: &DiffOptions,
) -> Result<Vec<TextDoc>, String> {
    let n = roots.len();
    let mut docs = Vec::with_capacity(n);
    for (s, root) in roots.iter().enumerate() {
        // A missing side is not an empty document: there is nothing to compare it with.
        if !it.exists[s] {
            return Err(tr("dock.load_failed").to_string());
        }
        let p = it.path(root);
        let mut d =
            unpacker::load_doc(&p, opts, None).map_err(|e| format!("{}: {e}", p.display()))?;
        d.read_only = true;
        docs.push(d);
    }
    Ok(docs)
}

/// The read-only compare of `it` for the docked file compare. It reads and diffs the files, so
/// it runs on another thread.
fn load_dock_view(
    it: &DirItem,
    roots: &[PathBuf],
    cfg: &Config,
    dopts: &DiffOptions,
    reuse_statistics: Option<CompareMethod>,
    kind: Option<FileKind>,
) -> DockLoad {
    let n = roots.len();
    if !may_dock(it, n) {
        return Ok((None, None));
    }
    let paths: Vec<PathBuf> = roots.iter().map(|r| it.path(r)).collect();
    let cfg = Config {
        diff: dopts.clone(),
        ..cfg.clone()
    };
    let mut statistics = None;
    let mut view = match kind.unwrap_or_else(|| dock_kind(it, roots, dopts)) {
        FileKind::Image => {
            let v = ImageView::load(paths, &cfg).map_err(|e| e.to_string())?;
            DockView::Image(Box::new(v))
        }
        FileKind::Binary => {
            let v = BinaryView::load(paths).map_err(|e| e.to_string())?;
            DockView::Binary(Box::new(v))
        }
        // Local HTML and other text stay a text preview; web URL compares are opened in a tab.
        FileKind::Text | FileKind::Web => {
            let verified = (reuse_statistics.is_some() && cfg.comparison_options() == *dopts)
                .then(|| crate::core::folder_statistics::verified_plain_docs(it, roots, dopts))
                .flatten();
            let reuse = verified.is_some();
            let docs = if let Some(mut docs) = verified {
                for doc in &mut docs {
                    doc.read_only = true;
                }
                docs
            } else {
                load_dock_docs(it, roots, dopts)?
            };
            let mut v = TextView::new(docs, &cfg);
            if let Some(method) = reuse_statistics.filter(|_| reuse) {
                // Under the options this preview compared with, which the listing checks.
                let basis = Basis::of_text(method, dopts);
                statistics = crate::core::folder_statistics::reused_plain_metric(&v.diff)
                    .map(|stats| Arc::new(basis.measured(stats, it, Origin::Preview)));
            }
            v.keys_enabled = false;
            v.preview = true;
            // Its drawer, in a shorter pane, is remembered apart from the text tabs'.
            v.drawer_memory = "docked_text_drawer";
            DockView::Text(Box::new(v))
        }
    };
    view.lock_preview();
    Ok((Some(view), statistics))
}

/// Case-insensitive ordering without allocating lowercase copies.
/// Compares `a` and `b` with runs of digits as numbers: "2 different" before "10 different".
fn cmp_numeric(mut a: &str, mut b: &str) -> std::cmp::Ordering {
    let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    loop {
        let (da, db) = (digits(a), digits(b));
        if da > 0 && db > 0 {
            let (na, nb) = (
                a[..da].trim_start_matches('0'),
                b[..db].trim_start_matches('0'),
            );
            let o = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if o.is_ne() {
                return o;
            }
            (a, b) = (&a[da..], &b[db..]);
            continue;
        }
        let (Some(ca), Some(cb)) = (a.chars().next(), b.chars().next()) else {
            return a.len().cmp(&b.len());
        };
        if ca != cb {
            return ca.cmp(&cb);
        }
        (a, b) = (&a[ca.len_utf8()..], &b[cb.len_utf8()..]);
    }
}

fn cmp_ci(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        let (a, b) = (a.bytes(), b.bytes());
        return a
            .map(|c| c.to_ascii_lowercase())
            .cmp(b.map(|c| c.to_ascii_lowercase()));
    }
    let (a, b) = (a.chars(), b.chars());
    a.flat_map(char::to_lowercase)
        .cmp(b.flat_map(char::to_lowercase))
}

/// File extension for sorting; folders have none.
fn sort_ext(it: &DirItem) -> &str {
    if it.is_dir {
        return "";
    }
    std::path::Path::new(&it.name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
}

/// Starts `cmd` without waiting for it; an error names the file it was started for.
fn launch(mut cmd: std::process::Command, path: &std::path::Path) -> Result<(), String> {
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens `path` (a file or folder) with the program the system uses for it.
#[cfg(windows)]
pub(crate) fn system_open(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    // The shell gets the path as a file to open, never inside a command line it parses.
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `file` is NUL-terminated and outlives the call; every other pointer is null,
    // which the call allows for each of them.
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Values above 32 mean success.
    if code as isize > 32 {
        Ok(())
    } else {
        Err(format!(
            "{}: {}",
            path.display(),
            std::io::Error::last_os_error()
        ))
    }
}

/// Opens `path` (a file or folder) with the program the system uses for it.
#[cfg(not(windows))]
pub(crate) fn system_open(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(path);
    launch(cmd, path)
}

fn reveal(path: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer reads `/select,"path"` itself and not as quoting of the whole argument
        // would have it; Windows paths can't contain quotes.
        let mut cmd = std::process::Command::new("explorer");
        cmd.raw_arg(format!("/select,\"{}\"", path.display()));
        launch(cmd, path)
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        cmd.arg("-R").arg(path);
        launch(cmd, path)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        system_open(path.parent().unwrap_or(path))
    }
}

impl FolderView {
    pub fn new(
        roots: Vec<PathBuf>,
        display_roots: Vec<String>,
        temps: Vec<tempfile::TempDir>,
        filter_spec: &str,
        named: &[FltFilter],
        cfg: &Config,
    ) -> Self {
        Self::with_snapshot(roots, display_roots, temps, filter_spec, named, cfg, None)
    }

    /// A revision's copy of a folder (the first root) compared with the working folder `work`
    /// (the second), leaving out what Git ignores in `work` from the first scan on. `rev` is the
    /// revision the copy is of. The compare is not started, so other settings can be made
    /// first: call [`FolderView::start_compare`].
    pub fn against_revision(
        roots: Vec<PathBuf>,
        display_roots: Vec<String>,
        filter_spec: &str,
        named: &[FltFilter],
        cfg: &Config,
        work: PathBuf,
        rev: &str,
    ) -> Self {
        let mut v = Self::with_options(roots, display_roots, Vec::new(), filter_spec, named, cfg);
        v.revision = Some((work, rev.to_string()));
        v.read_only[0] = true;
        v
    }

    /// Like [`FolderView::new`], without starting the compare.
    fn with_options(
        roots: Vec<PathBuf>,
        display_roots: Vec<String>,
        temps: Vec<tempfile::TempDir>,
        filter_spec: &str,
        named: &[FltFilter],
        cfg: &Config,
    ) -> Self {
        Self::unstarted(roots, display_roots, temps, filter_spec, named, cfg, None)
    }

    fn with_snapshot(
        roots: Vec<PathBuf>,
        display_roots: Vec<String>,
        temps: Vec<tempfile::TempDir>,
        filter_spec: &str,
        named: &[FltFilter],
        cfg: &Config,
        snapshot_options: Option<DiffOptions>,
    ) -> Self {
        let mut v = Self::unstarted(
            roots,
            display_roots,
            temps,
            filter_spec,
            named,
            cfg,
            snapshot_options,
        );
        v.start_compare();
        v
    }

    #[allow(clippy::too_many_arguments)]
    fn unstarted(
        roots: Vec<PathBuf>,
        display_roots: Vec<String>,
        temps: Vec<tempfile::TempDir>,
        filter_spec: &str,
        named: &[FltFilter],
        cfg: &Config,
        snapshot_options: Option<DiffOptions>,
    ) -> Self {
        // A side extracted from a real archive to compare it can be edited and repacked;
        // any other extracted copy (a review snapshot, a web page tree, ...) is read-only,
        // as changes to it would otherwise be lost. So is an archive that can't be written
        // back, or is nested in an extracted archive that can't (see `archive::editable`).
        let temp_backed: Vec<bool> = roots
            .iter()
            .map(|r| temps.iter().any(|t| r.starts_with(t.path())))
            .collect();
        let archive_sources: Vec<Option<PathBuf>> = temp_backed
            .iter()
            .zip(&display_roots)
            .map(|(&backed, disp)| {
                if !backed {
                    return None;
                }
                let p = PathBuf::from(disp);
                let editable = archive::is_archive(&p) && archive::editable(&p);
                editable.then_some(p)
            })
            .collect();
        let read_only: Vec<bool> = temp_backed
            .iter()
            .zip(&archive_sources)
            .map(|(&backed, src)| backed && src.is_none())
            .collect();
        let archive_dirty = vec![false; archive_sources.len()];
        let mut v = FolderView {
            drawer_open: false,
            drawer_seen: None,
            drawer_tab: FolderPanel::Review,
            reveal_next: None,
            merge_verification: Default::default(),
            workspace: Default::default(),
            baseline_panel: Box::new(super::baseline_panel::BaselinePanel::with_review_links()),
            review_filter: None,
            review_fingerprints: None,
            review_checked: false,
            review_resume: None,

            roots,
            notes: BTreeMap::new(),
            note_edit: None,
            snapshot_options: snapshot_options.map(Box::new),
            review_converted: HashSet::new(),
            display_roots,
            temps: temps.into_iter().map(std::sync::Arc::new).collect(),
            items: Vec::new(),
            filter_spec: filter_spec.to_string(),
            file_pairs: Vec::new(),
            filter: FileFilter::resolve(filter_spec, named),
            revision: None,
            only: None,
            fetched_filter: None,
            fetched_spec: None,
            shallow_sides: Vec::new(),
            op_note: None,
            fopts: cfg.folder.clone(),
            collect_statistics: cfg.folder_columns.changes,
            statistics_policy: cfg.folder_columns.statistics_policy,
            statistics_job: None,
            statistics_failures: Vec::new(),
            statistics_descendant_exhausted: HashSet::new(),
            statistics_filter_work: None,
            statistics_paused: false,
            statistics_queue: Box::default(),
            statistics_generation: 0,
            statistics_scan: None,
            dopts: cfg.comparison_options(),
            running: None,
            elapsed: None,
            expanded: HashSet::new(),
            selected: BTreeSet::new(),
            anchor: None,
            cursor: None,
            sort: (Col::Name, true),
            visible: Vec::new(),
            tallies: Vec::new(),
            directory_stats: Vec::new(),
            directory_stats_right: Vec::new(),
            directory_conflicts: Vec::new(),
            total: Tally::default(),
            view_key: None,
            view_cost: Duration::ZERO,
            status: String::new(),
            confirm: None,
            scroll_to: None,
            filter_edit: None,
            search: String::new(),
            diff_tabs_seen: HashSet::new(),
            diff_tabs_pending: HashSet::new(),
            focus_search: false,
            peek: false,
            peek_cache: None,
            finished: None,
            dock: None,
            dock_land: None,
            dock_forward: true,
            dock_conflicts: false,
            dock_max: false,
            dock_ratio: DOCK_RATIO,
            pending_dock_ratio: None,
            pending_expanded_paths: None,
            dock_open_tab: false,
            columns_request: None,
            list_gen: 0,
            nav_text: None,
            cursor_stats: None,
            statistics_publish: None,
            statistics_published: None,
            statistics_more: false,
            statistics_epoch: 0,
            totals_epoch: 0,
            list_hovered: false,
            stops: Default::default(),
            notice: None,
            select_pattern: None,
            goto_location: None,
            pending_actions: Vec::new(),
            pending_reveal: None,
            merge_job: None,
            merge_plan: None,
            file_job: None,
            merge_stop: None,
            sync: None,
            read_only: Vec::new(),
            archive_sources: Vec::new(),
            archive_dirty: Vec::new(),
            remote_sides: Vec::new(),
            remote_dirty: Vec::new(),
            written: Vec::new(),
            rules: cfg.rules.clone(),
            rules_found: false,
            rule_names: Vec::new(),
            rule_request: None,
            layout_choice: None,
            moved_choice: None,
            image_prefs: None,
            file_report: None,
            open_compare_options: false,
            pending_diff: None,
            rescan_for_diff: false,
            rescan_restore: None,
            stopped: false,
            failed: false,
            whole_tree: false,
            compared_at: None,
            id: egui::Id::unique(("folderview", std::time::Instant::now())),
        };
        v.read_only = read_only;
        v.archive_sources = archive_sources;
        v.archive_dirty = archive_dirty;
        v.set_rules(cfg, cfg.rules.clone());
        v
    }

    pub fn from_review(review: crate::core::review::Review, cfg: &Config) -> Self {
        let manifest = review.manifest;
        let mut local = cfg.clone();
        local.diff = manifest.options.clone();
        local.folder = manifest.folder;
        local.unpackers.clear();
        local.rules.clear();
        // Inputs were already filtered at capture time, including named .flt filters.
        let mut view = Self::with_snapshot(
            review.roots,
            manifest.labels,
            vec![review.temp],
            "*",
            &[],
            &local,
            Some(manifest.options),
        );
        view.filter_spec = manifest.filter;
        let converted = manifest.entries.into_iter().filter(|e| e.converted);
        view.review_converted = converted.map(|e| e.path).collect();
        view.notes = manifest.notes;
        view.review_resume = manifest.workspace.current.clone();
        view.workspace = manifest.workspace;
        view.peek = false;
        view.read_only = vec![true; view.n()];
        // A review is a frozen snapshot: never write edits back into an archive from here,
        // even if its labels happen to match one (`archive_sources` is normally derived
        // from a real extraction's display labels, see `with_snapshot`).
        view.archive_sources = vec![None; view.n()];
        view.archive_dirty = vec![false; view.n()];
        view
    }

    pub fn accept_review_update(
        &mut self,
        path: String,
        mut decision: crate::core::review_state::Decision,
    ) {
        match crate::core::review_state::prints(&path, &self.roots, &self.dopts) {
            Ok(p) => {
                if decision.fingerprint.is_empty() {
                    decision.fingerprint = p.fingerprint;
                    decision.content = p.content;
                } else if decision.fingerprint != p.fingerprint {
                    decision.stale = true;
                } else if decision.content.is_empty() {
                    decision.content = p.content;
                }
            }
            Err(_) => decision.stale = true,
        }
        self.workspace.current = Some(path.clone());
        self.workspace.entries.insert(path, decision);
        self.view_key = None;
        self.list_gen += 1;
    }

    fn review_capture_items(&self, selected_only: bool) -> anyhow::Result<Vec<&DirItem>> {
        let selected_paths: Vec<String> = self
            .selected
            .iter()
            .map(|&i| self.items[i].rel_path())
            .collect();
        if selected_only && selected_paths.is_empty() {
            anyhow::bail!(tr("review.select_first"));
        }
        Ok(self
            .items
            .iter()
            .filter(|item| {
                if !selected_only {
                    return true;
                }
                let path = item.rel_path();
                selected_paths
                    .iter()
                    .any(|p| path == *p || path.starts_with(&format!("{p}/")))
            })
            .collect())
    }

    fn review_ready_to_save(&self) -> bool {
        !(self.running.is_some()
            || self.file_job.is_some()
            || self.review_fingerprints.is_some()
            || (!self.review_checked && !self.workspace.entries.is_empty())
            || self.stopped
            || self.failed)
    }

    /// Lower-bound uncompressed payload for a pending review export, when the comparison is ready.
    pub fn review_export_size_hint(&self, selected_only: bool) -> Option<u64> {
        if !self.review_ready_to_save() {
            return None;
        }
        let items = self.review_capture_items(selected_only).ok()?;
        crate::core::review::estimate_capture_bytes(&crate::core::review::Capture {
            roots: &self.roots,
            labels: &self.display_roots,
            items: &items,
            options: &self.dopts,
            folder: &self.fopts,
            filter: &self.filter_spec,
            notes: &self.notes,
        })
        .ok()
    }

    pub fn save_review(
        &self,
        path: &Path,
        selected_only: bool,
    ) -> anyhow::Result<Option<std::io::Error>> {
        if !self.review_ready_to_save() {
            anyhow::bail!(tr("review.finish_first"));
        }
        let items = self.review_capture_items(selected_only)?;
        crate::core::review::save_with_workspace(
            path,
            crate::core::review::Capture {
                roots: &self.roots,
                labels: &self.display_roots,
                items: &items,
                options: &self.dopts,
                folder: &self.fopts,
                filter: &self.filter_spec,
                notes: &self.notes,
            },
            &self.workspace,
        )
    }

    fn note_window(&mut self, ui: &Ui) {
        let Some((path, mut note)) = self.note_edit.take() else {
            return;
        };
        let mut open = !ui.input(|i| i.key_pressed(Key::Escape));
        let mut done = false;
        let mut cancel = false;
        widgets::modal(ui.ctx(), self.id.with("folder_note")).show(ui.ctx(), |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::COMPACT);
            if widgets::dialog_title(ui, tr("dlg.bookmark_comment")) {
                open = false;
            }
            widgets::dialog_hint(ui, &path);
            ui.add(
                egui::TextEdit::multiline(&mut note)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            )
            .accessible_name(tr("dlg.bookmark_comment"));
            widgets::dialog_footer(ui, |ui| {
                done = widgets::primary_button(ui, tr("btn.ok")).clicked();
                cancel = widgets::secondary_button(ui, tr("btn.cancel")).clicked();
            });
        });
        if done {
            self.notes.insert(path, note);
        } else if open && !cancel {
            self.note_edit = Some((path, note));
        }
    }

    fn report_notes(&self, content: String, format: ReportFormat, cfg: &Config) -> String {
        let notes = self.report_review_notes(cfg);
        let content = crate::core::review::annotate_report(content, format, &notes);
        if matches!(
            format,
            ReportFormat::Xml | ReportFormat::Text | ReportFormat::Html | ReportFormat::Slideshow
        ) {
            if let Some(summary) = self.report_review_summary(cfg, self.items.iter()) {
                return crate::core::review_state::annotate_report(content, format, &summary);
            }
        }
        content
    }

    fn report_redact(&self, cfg: &Config) -> crate::core::html_report::Redact {
        let display: Vec<PathBuf> = self.display_roots.iter().map(PathBuf::from).collect();
        crate::core::html_report::Redact::new(cfg.report_hide_paths, &self.roots, &display)
    }

    fn report_review_notes(&self, cfg: &Config) -> BTreeMap<String, String> {
        let redact = self.report_redact(cfg);
        self.notes
            .iter()
            .map(|(path, note)| (redact.apply(path), redact.apply(note)))
            .collect()
    }

    fn report_review_summary<'a>(
        &self,
        cfg: &Config,
        items: impl Iterator<Item = &'a DirItem>,
    ) -> Option<crate::core::review_state::Summary> {
        if self.workspace.entries.is_empty() {
            return None;
        }
        let summary = self
            .workspace
            .summary(items.filter(|i| !i.is_dir).map(|i| i.rel_path()));
        if !cfg.report_hide_paths {
            return Some(summary);
        }
        // A summary whose paths cannot be hidden is left out rather than shown with them.
        let mut value = serde_json::to_value(&summary).ok()?;
        redact_strings(&mut value, &self.report_redact(cfg));
        serde_json::from_value(value).ok()
    }

    pub fn set_recursive(&mut self, recursive: bool) {
        self.fopts.recursive = recursive;
    }

    pub fn set_method(&mut self, method: folder::CompareMethod) {
        self.fopts.method = method;
    }

    /// Whether a job saved from this tab would name a folder under one of `temps`, the
    /// temporary copies the tab compares, which a job run later would not find: an archive's
    /// contents, a server's files or a revision. The copy of the revision a working folder is
    /// compared with is not named: the job reads that revision again (see [`Self::as_job`]).
    pub fn job_needs_copies(&self, temps: &[&Path]) -> bool {
        let named = if self.revision.is_some() {
            &self.roots[1..]
        } else {
            &self.roots[..]
        };
        named.iter().any(|r| temps.iter().any(|t| r.starts_with(t)))
    }

    /// This comparison as a compare job: its folders, filter, method, rules and the comparison
    /// options that are on, so the job compares as this tab does. A compare with a revision
    /// names the working folder and the revision, which the job takes from the repository each
    /// time it runs, leaving out what Git ignores, as this tab does.
    pub fn as_job(&self, cfg: &Config) -> crate::core::job::Job {
        use crate::core::diff::WhitespaceMode;
        use crate::core::folder::CompareMethod;
        let path = |i: usize| self.roots[i].display().to_string();
        let n = self.roots.len();
        let d = cfg.comparison_options();
        let method = match self.fopts.method {
            CompareMethod::FullContents => "full",
            CompareMethod::QuickContents => "quick",
            CompareMethod::BinaryContents => "binary",
            CompareMethod::Date => "date",
            CompareMethod::DateSize => "datesize",
            CompareMethod::Size => "size",
        };
        let (left, rev) = match &self.revision {
            Some((_, rev)) => (None, Some(rev.clone())),
            None => (Some(path(0)), None),
        };
        crate::core::job::Job {
            left,
            base: (n == 3).then(|| path(1)),
            right: Some(path(n.saturating_sub(1))),
            rev,
            recursive: self.fopts.recursive,
            filter: Some(self.filter_spec.trim().to_string()).filter(|f| !f.is_empty()),
            method: Some(method.into()),
            structured: self.fopts.structured,
            // "" compares without rules, as this tab does, rather than with those selected later.
            rules: Some(self.used_rules().to_string()),
            whitespace: match d.whitespace {
                WhitespaceMode::Compare => None,
                WhitespaceMode::IgnoreChange => Some("change".into()),
                WhitespaceMode::IgnoreAll => Some("all".into()),
            },
            ignore_case: d.ignore_case,
            ignore_blank: d.ignore_blank_lines,
            ignore_eol: d.ignore_eol,
            ignore_numbers: d.ignore_numbers,
            ignore_comments: d.ignore_comments,
            prettify: d.prettify,
            numeric_tolerance: d.numeric_tolerance_enabled.then_some(d.numeric_tolerance),
            ..Default::default()
        }
    }

    /// Uses the compare rules file `rules` ("" = none) from the next comparison on.
    pub fn set_rules(&mut self, cfg: &Config, rules: String) {
        if let Some(options) = &self.snapshot_options {
            self.dopts = (**options).clone();
            return;
        }
        self.rules = rules;
        let set = rules::find(&self.rules);
        self.rules_found = set.is_some();
        self.dopts = rules::options_with(&cfg.comparison_options(), set.as_ref());
    }

    /// The compare rules file as reports name it: none when it could not be read, as the
    /// files were then compared without it.
    fn used_rules(&self) -> &str {
        if self.rules_found {
            &self.rules
        } else {
            ""
        }
    }

    /// Whether subfolders are compared, and how files are compared.
    pub fn scan_settings(&self) -> (bool, folder::CompareMethod) {
        (self.fopts.recursive, self.fopts.method)
    }

    pub fn n(&self) -> usize {
        self.roots.len()
    }

    pub fn title(&self) -> String {
        self.display_roots
            .iter()
            .map(|r| {
                std::path::Path::new(r)
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_else(|| r.clone())
            })
            .collect::<Vec<_>>()
            .join(" ↔ ")
    }

    /// Capture the current selection / dock paths, then rescan with the new compare options.
    fn begin_diff_rescan(&mut self) {
        let selected: Vec<String> = self
            .selected
            .iter()
            .filter_map(|&i| self.items.get(i).map(|it| it.rel_path()))
            .collect();
        let focus = self
            .cursor_item()
            .or_else(|| self.dock.as_ref().map(|(i, _)| *i))
            .map(|i| self.items[i].rel_path())
            .or_else(|| selected.first().cloned());
        // A re-toggle while the previous rescan is still running finds an empty selection
        // (start_compare cleared it); keep the paths captured on the first toggle.
        match &self.rescan_restore {
            Some(_) if selected.is_empty() && focus.is_none() => {}
            _ => self.rescan_restore = Some(RescanRestore { selected, focus }),
        }
        self.start_compare();
    }

    /// Pull shared compare options from `cfg` and rescan, keeping selection when possible.
    /// Snapshot reviews are left alone.
    pub fn apply_menu_diff_from_cfg(&mut self, cfg: &Config) {
        if self.snapshot_options.is_some() {
            return;
        }
        self.set_rules(cfg, self.rules.clone());
        self.begin_diff_rescan();
    }

    /// Re-select and re-open the file that was open before a compare-options rescan.
    fn apply_rescan_restore(&mut self, restore: RescanRestore, cfg: &Config) {
        let mut indices = BTreeSet::new();
        for path in &restore.selected {
            if let Some(i) = self.items.iter().position(|it| it.rel_path() == *path) {
                let mut p = self.items[i].parent;
                while let Some(pi) = p {
                    self.expanded.insert(self.items[pi].rel_path());
                    p = self.items[pi].parent;
                }
                indices.insert(i);
            }
        }
        // Always keep the selection, even when the focused file is filtered out of the list
        // (e.g. became Identical while identicals are hidden).
        self.selected = indices.clone();
        let preferred = restore
            .focus
            .as_ref()
            .and_then(|path| self.items.iter().position(|it| it.rel_path() == *path))
            .or_else(|| indices.iter().next().copied());
        if let Some(i) = preferred {
            if self.reveal(i, cfg) {
                if indices.len() > 1 {
                    self.selected = indices;
                }
                return;
            }
        }
        // Focus hidden: leave selection as captured; put the cursor on a still-visible row.
        self.rebuild_visible(cfg);
        if let Some(v) = self
            .selected
            .iter()
            .find_map(|&i| self.visible.iter().position(|&x| x == i))
        {
            self.anchor = Some(v);
            self.cursor = Some(v);
            self.scroll_to = Some(v);
        }
    }

    pub fn start_compare(&mut self) {
        self.invalidate_statistics();
        self.statistics_paused = false;
        self.baseline_panel.invalidate();
        self.merge_verification.clear_validation();
        self.review_checked = false;
        self.review_fingerprints = None;
        if let Some(r) = &self.running {
            r.progress.abort.store(true, Ordering::Relaxed);
        }
        let mut progress = Progress::live();
        progress.statistics =
            self.collect_statistics && self.statistics_policy != StatisticsPolicy::Manual;
        progress.statistics_reuse_only = self.statistics_policy == StatisticsPolicy::Visible;
        let progress = Arc::new(progress);
        // A side fetched without subfolders has them empty: they are not compared, and the
        // comparison is not whole, so nothing that needs a whole one (a sync, say) runs on it.
        let recursive = self.fopts.recursive && self.shallow_sides.is_empty();
        self.whole_tree = recursive && self.fopts.include_unique_subfolders;
        let (roots, filter, mut fopts, dopts, pr) = (
            self.roots.clone(),
            self.filter.clone(),
            self.fopts.clone(),
            self.dopts.clone(),
            progress.clone(),
        );
        fopts.recursive = recursive;
        self.statistics_scan = Some(Box::new((fopts.clone(), dopts.clone())));
        let work = self.revision.as_ref().map(|(work, _)| work.clone());
        let only = self.only.clone();
        let fetched_filter = self.fetched_filter.clone();
        // Wall clock before the scan thread starts: sync plans trust mtimes against this.
        // Share-clock probes run only when a sync is requested, so compares stay read-only.
        let started = Instant::now();
        let started_at = std::time::SystemTime::now();
        let handle = std::thread::spawn(move || {
            // Asked here, off the window's thread, each time the folders are compared.
            let filter = match work {
                Some(work) => {
                    crate::core::vcs::without_ignored(filter, &work, &roots[0], &pr.abort)
                }
                None => filter,
            };
            let filter = match only {
                Some(chosen) => FileFilter::Only(Box::new(filter), chosen),
                None => filter,
            };
            let filter = match fetched_filter {
                Some(fetched) => FileFilter::Both(Box::new(filter), Box::new(fetched)),
                None => filter,
            };
            Scanner {
                roots: &roots,
                filter: &filter,
                fopts: &fopts,
                dopts: &dopts,
                progress: &pr,
            }
            .run()
        });
        self.running = Some(Running {
            progress,
            handle,
            started,
            started_at,
            updated: Instant::now(),
        });
        self.items.clear();
        self.visible.clear();
        self.dock = None;
        self.dock_land = None;
        // They refer to items by index.
        self.confirm = None;
        self.merge_job = None;
        self.merge_plan = None;
        self.pending_reveal = None;
        self.pending_actions.clear();
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.view_key = None;
        self.list_gen += 1;
        self.status.clear();
        // A note of an operation is the caller's to give again (see `execute`).
        self.op_note = None;
    }

    /// What says which entries of the archives compared were left out when they were
    /// extracted (names this system turns down, links it cannot make), so that a file missing
    /// on both sides is not taken for one the same; `None` when none was.
    fn archive_entries_skipped(&self) -> Option<String> {
        /// The most names listed for one archive.
        const SHOWN: usize = 5;
        let parts: Vec<String> = self
            .roots
            .iter()
            .zip(&self.display_roots)
            .filter(|(root, _)| self.temps.iter().any(|t| root.starts_with(t.path())))
            .filter_map(|(root, shown)| {
                let skipped = archive::skipped(root);
                if skipped.is_empty() {
                    return None;
                }
                let mut names = skipped[..skipped.len().min(SHOWN)].join(", ");
                if skipped.len() > SHOWN {
                    names.push_str(", …");
                }
                let file = Path::new(shown)
                    .file_name()
                    .map_or_else(|| shown.clone(), |n| n.to_string_lossy().into_owned());
                Some(trf(
                    "msg.archive_entries_skipped",
                    &[
                        ("file", file),
                        ("n", skipped.len().to_string()),
                        ("names", names),
                    ],
                ))
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("  "))
    }

    /// Re-runs the comparison with new options (F5 / options changed).
    /// Keeps selection and the docked file when their paths still exist after the scan.
    pub fn refresh(&mut self, cfg: &Config, named: &[FltFilter]) {
        if self.snapshot_options.is_some() {
            self.begin_diff_rescan();
            return;
        }
        let recursive = self.fopts.recursive;
        let method = self.fopts.method;
        self.fopts = cfg.folder.clone();
        self.collect_statistics = cfg.folder_columns.changes;
        self.statistics_policy = cfg.folder_columns.statistics_policy;
        self.fopts.recursive = recursive;
        self.fopts.method = method;
        self.set_rules(cfg, self.rules.clone());
        self.filter = FileFilter::resolve(&self.filter_spec, named);
        self.begin_diff_rescan();
    }

    /// Extracted archives the compared folders are in.
    pub fn temps(&self) -> &[std::sync::Arc<tempfile::TempDir>] {
        &self.temps
    }

    /// Whether a side is an archive extracted to compare, rather than a plain folder.
    pub fn is_archive_side(&self, s: usize) -> bool {
        self.archive_sources.get(s).is_some_and(Option::is_some)
    }

    /// The archive file side `s` is repacked into when saved, if it is an archive side.
    pub fn archive_source(&self, s: usize) -> Option<&Path> {
        self.archive_sources.get(s)?.as_deref()
    }

    /// Marks the archive side `s` as having unpacked edits pending, so a save repacks it.
    /// Does nothing if `s` is not an archive side (see [`Self::is_archive_side`]).
    pub fn mark_archive_dirty(&mut self, s: usize) {
        if let Some(dirty) = self.archive_dirty.get_mut(s) {
            *dirty = true;
        }
    }

    /// Marks every archive side as possibly edited, after a job that may have written into
    /// any of them (an automatic merge, a synchronization): saving then repacks those whose
    /// contents really changed.
    fn mark_archives_dirty(&mut self) {
        for s in 0..self.n() {
            self.mark_written(s);
        }
    }

    /// Marks side `s` as written into, for saving to write it back into its archive file or
    /// to its server (see [`Self::mark_archive_dirty`] and [`Self::mark_remote_dirty`]).
    fn mark_written(&mut self, s: usize) {
        if self.is_archive_side(s) {
            self.mark_archive_dirty(s);
        }
        self.mark_remote_dirty(s);
    }

    /// Whether any archive side has edits not yet written back into its archive file.
    pub fn has_archive_changes(&self) -> bool {
        self.archive_dirty.iter().any(|&d| d)
    }

    /// Makes side `s` a folder fetched from a server, for saving to write back to it.
    pub fn set_remote_side(&mut self, s: usize) {
        let n = self.n();
        self.remote_sides.resize(n, false);
        self.remote_dirty.resize(n, false);
        if let Some(r) = self.remote_sides.get_mut(s) {
            *r = true;
        }
    }

    /// Shows only `chosen` of the folders, and what is inside or on the way to them (see
    /// [`crate::core::filter::Chosen`]), from the next comparison on.
    pub fn show_only(&mut self, chosen: &[String]) {
        let chosen = crate::core::filter::Chosen::new(chosen.iter().cloned());
        self.only = Some(Arc::new(chosen));
    }

    /// Shows only what `filter`, the one a side on a server was fetched with, keeps, from the
    /// next comparison on: the side has nothing of what it left out (see
    /// [`crate::core::remote::fetch_leaving_out`]).
    pub fn limit_to_fetched(&mut self, filter: FileFilter, spec: String) {
        self.fetched_filter = Some(filter);
        self.fetched_spec = Some(spec);
    }

    /// Compares without subfolders from the next comparison on, as side `s`, on a server, has
    /// them empty.
    pub fn limit_to_top_level(&mut self, s: usize) {
        if !self.shallow_sides.contains(&s) {
            self.shallow_sides.push(s);
        }
    }

    pub fn is_remote_side(&self, s: usize) -> bool {
        self.remote_sides.get(s).copied().unwrap_or(false)
    }

    /// Marks the remote side `s` as possibly edited here, so saving writes it back to its
    /// server. Does nothing if `s` is not a remote side (see [`Self::set_remote_side`]).
    pub fn mark_remote_dirty(&mut self, s: usize) {
        if self.is_remote_side(s) {
            self.remote_dirty[s] = true;
        }
    }

    /// Whether the remote side `s` was marked edited, clearing the mark: the app then tracks
    /// the side until its upload is done.
    pub fn take_remote_dirty(&mut self, s: usize) -> bool {
        self.remote_dirty.get_mut(s).is_some_and(std::mem::take)
    }

    /// Whether any remote side has edits not yet written back to its server.
    pub fn has_remote_changes(&self) -> bool {
        self.remote_dirty.iter().any(|&d| d)
    }

    /// Repacks every archive side with pending edits back into its archive file, and each
    /// archive that one is nested in, returning the archive files that were written (an
    /// archive whose contents came out unchanged is left alone) and the errors of those that
    /// could not be. A side that fails keeps its edits pending and does not stop the others.
    /// Sides slow to repack are left pending, for the app to write on another thread (see
    /// [`Self::slow_archives`]).
    pub fn save_archives(&mut self) -> (Vec<PathBuf>, Vec<String>) {
        let mut written = Vec::new();
        let mut errors = Vec::new();
        for s in 0..self.archive_sources.len() {
            if !self.archive_dirty[s] {
                continue;
            }
            let Some(src) = &self.archive_sources[s] else {
                // Not an archive side (or it stopped being one on a later refresh): there is
                // nothing to repack it into, so the flag was a mistake and is cleared here.
                self.archive_dirty[s] = false;
                continue;
            };
            if archive::slow_to_repack(src) {
                continue;
            }
            match archive::repack_all(src, &self.roots[s]) {
                Ok(w) => written.extend(w),
                Err(e) => {
                    errors.push(format!("{e:#}"));
                    continue;
                }
            }
            self.archive_dirty[s] = false;
        }
        self.written.extend(written.iter().cloned());
        (written, errors)
    }

    /// The archive sides with pending edits that [`Self::save_archives`] left, as slow to
    /// repack: each side, its archive file, and the folder it was extracted to.
    pub fn slow_archives(&self) -> Vec<(usize, PathBuf, PathBuf)> {
        (0..self.archive_sources.len())
            .filter(|&s| self.archive_dirty[s])
            .filter_map(|s| {
                let src = self.archive_sources[s].as_ref()?;
                archive::slow_to_repack(src).then(|| (s, src.clone(), self.roots[s].clone()))
            })
            .collect()
    }

    /// Takes in how repacking the archive side `s` on another thread went (see
    /// [`Self::slow_archives`]): the archive files written, its edits no longer pending, or why
    /// not, keeping them pending.
    pub fn archive_repacked(&mut self, s: usize, result: Result<Vec<PathBuf>, String>) {
        if let Ok(written) = result {
            if let Some(dirty) = self.archive_dirty.get_mut(s) {
                *dirty = false;
            }
            self.written.extend(written);
        }
    }

    /// The archive files saving has written since this was last called.
    pub fn take_written(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.written)
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Whether a compare, a merge plan, file operations or the check of review decisions are
    /// still under way.
    #[cfg(test)]
    pub fn busy(&self) -> bool {
        self.running.is_some()
            || self.statistics_job.is_some()
            || self.merge_job.is_some()
            || self.file_job.is_some()
            || self.review_fingerprints.is_some()
            || (!self.review_checked && !self.workspace.entries.is_empty())
    }

    /// How long the comparison took, once, right after it finished without being stopped.
    pub fn take_finished(&mut self) -> Option<Duration> {
        self.finished.take()
    }

    pub fn take_notice(&mut self) -> Option<&'static str> {
        self.notice.take()
    }

    /// Notices a comparison finishing while the tab is in the background.
    pub fn poll_background(&mut self) {
        self.poll_statistics();
        if let Some(ctx) = self.statistics_queue.ctx.clone() {
            self.pump_statistics(&ctx);
        }
        if self
            .running
            .as_ref()
            .is_some_and(|r| r.handle.is_finished())
        {
            self.poll();
        }
    }

    /// Marks the last comparison as stopped before it compared every file, as a window test
    /// cannot stop one at a chosen moment.
    #[cfg(test)]
    pub(crate) fn mark_stopped(&mut self) {
        self.stopped = true;
    }

    pub fn stop(&mut self) {
        self.cancel_statistics_request();
        if let Some(r) = &self.running {
            r.progress.abort.store(true, Ordering::Relaxed);
        }
        if let Some(stop) = &self.merge_stop {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(sync) = &self.sync {
            sync.stop();
        }
    }

    /// Drops peek and docked-compare caches rebuilt when the tab is drawn again. Keeps the
    /// folder items, selection, review state and scroll.
    pub(crate) fn release_recomputable_caches(&mut self) {
        self.peek_cache = None;
        if let Some((_, Dock::Ready(Some(view), ..))) = &mut self.dock {
            view.release_recomputable_caches();
        }
    }

    fn cancel_statistics(&mut self) {
        if let Some(job) = &self.statistics_job {
            job.abort.store(true, Ordering::Relaxed);
        }
    }

    /// Every queued, running or failed measurement of the listing is forgotten: the rows
    /// it refers to by index are replaced or no longer describe the files.
    fn invalidate_statistics(&mut self) {
        self.cancel_statistics();
        self.statistics_generation = self.statistics_generation.wrapping_add(1);
        self.statistics_queue.reset();
        self.statistics_failures.clear();
        self.statistics_descendant_exhausted.clear();
        self.statistics_filter_work = None;
        // A new listing shows its first results at once.
        self.statistics_publish = None;
        self.statistics_published = None;
        self.statistics_more = false;
    }

    /// The user's Cancel: stops the running batch and the rest of any request, keeps what
    /// was already measured, and pauses automatic work until resumed or compared again.
    fn cancel_statistics_request(&mut self) {
        self.cancel_statistics();
        self.statistics_queue.reset();
        self.statistics_paused = true;
    }

    fn resume_statistics(&mut self) {
        self.statistics_paused = false;
        self.statistics_descendant_exhausted.clear();
        self.statistics_filter_work = None;
    }

    /// The options the listed results were compared with. Statistics always describe the
    /// listing, even when the method or rules were changed for the next comparison.
    fn statistics_options(&self) -> (&FolderOptions, &DiffOptions) {
        self.statistics_scan
            .as_ref()
            .map_or((&self.fopts, &self.dopts), |scan| (&scan.0, &scan.1))
    }

    /// The method and options digest of [`Self::statistics_options`]: what a value must
    /// have been measured under to be kept on a row.
    fn statistics_basis(&self) -> Basis {
        let (fopts, dopts) = self.statistics_options();
        Basis::of(fopts, dopts)
    }

    fn statistics_method(&self) -> CompareMethod {
        self.statistics_options().0.method
    }

    /// Folder totals need every descendant listed and compared.
    fn statistics_complete(&self) -> bool {
        self.running.is_none() && !self.stopped && !self.failed && self.whole_tree
    }

    fn statistics_local(&self) -> bool {
        !self.remote_sides.iter().any(|&remote| remote)
    }

    fn can_reuse_statistics(&self) -> bool {
        let (fopts, dopts) = self.statistics_options();
        self.collect_statistics
            && self.statistics_policy != StatisticsPolicy::Manual
            && !self.statistics_paused
            && self.statistics_local()
            && fopts.method == CompareMethod::FullContents
            && !fopts.structured
            && *dopts == self.dopts
            && self.running.is_none()
            && !self.stopped
            && !self.failed
    }

    /// Whether the listing may be measured at all; a batch may still be running.
    fn can_start_statistics(&self) -> bool {
        self.statistics_local()
            && self.running.is_none()
            && !self.stopped
            && !self.failed
            && self.file_job.is_none()
            && self.merge_job.is_none()
            && self.sync.is_none()
    }

    fn statistics_idle(&self) -> bool {
        self.can_start_statistics() && self.statistics_job.is_none()
    }

    /// Why a row shows no measurement, for its tooltip. Only cheap checks: no file reads.
    fn statistics_reason(&self, it: &DirItem, idx: usize, policy: StatisticsPolicy) -> String {
        let n = self.n();
        let method = self.statistics_method();
        if let Some(reason) = self.statistics_failures.get(idx).copied().flatten() {
            return folder::statistics_failure_text(reason, it, n, method);
        }
        if it.is_dir {
            return directory_reason(&self.items, idx, n, method, self.statistics_complete());
        }
        let candidate = folder::statistics_candidate(it, n, method, true);
        let key = match it.status {
            CmpStatus::Pending => "folder.stats_pending",
            CmpStatus::Error => "folder.stats_read_failed",
            // Added on both sides: there is no Base to measure a change from.
            _ if n == 3 && !it.exists[1] && it.exists[0] && it.exists[2] => "folder.stats_no_base",
            // A three-way deletion: its remaining Base pair may be measured, the other not.
            _ if !it.exists[..n].iter().all(|&e| e)
                && (!candidate || it.change_stats.is_some()) =>
            {
                "folder.stats_one_sided"
            }
            _ if !matches!(
                method,
                CompareMethod::FullContents
                    | CompareMethod::QuickContents
                    | CompareMethod::BinaryContents
            ) =>
            {
                return trf(
                    "folder.stats_method",
                    &[("method", tr(method.key()).into())],
                );
            }
            _ if !self.statistics_local() => "folder.stats_remote",
            // Over what statistics read: named, with what to do about it.
            CmpStatus::Different | CmpStatus::Unique
                if !candidate
                    && folder::statistics_limits(it, n, method, true).is_some_and(|limits| {
                        it.size[..n]
                            .iter()
                            .any(|s| s.is_some_and(|s| s > limits.bytes as u64))
                    }) =>
            {
                return folder::statistics_failure_text(
                    folder::StatisticsFailure::Limit,
                    it,
                    n,
                    method,
                );
            }
            CmpStatus::Different if !candidate => "folder.stats_limit",
            CmpStatus::Different | CmpStatus::Unique
                if policy == StatisticsPolicy::Manual
                    || self.statistics_paused
                    || !folder::statistics_candidate(it, n, method, false) =>
            {
                "folder.stats_not_calculated"
            }
            CmpStatus::Different | CmpStatus::Unique => "folder.stats_queued",
            _ => "folder.stats_unavailable",
        };
        tr(key).into()
    }

    /// Queues an explicit request: never refused while other statistics work is running.
    fn request_statistics(&mut self, rows: impl IntoIterator<Item = usize>, ctx: &egui::Context) {
        if !self.can_start_statistics() {
            return;
        }
        let (n, method) = (self.n(), self.statistics_method());
        let mut queued = self.statistics_queue.queued.clone();
        // Rows the running batch of this request measures; a canceled batch's are asked again.
        if let Some(job) = self
            .statistics_job
            .as_ref()
            .filter(|job| self.own_batch(job))
        {
            queued.extend(job.rows.iter().copied());
        }
        for i in rows {
            if self.statistics_queue.rows.len() >= STATISTICS_QUEUE_MAX {
                break;
            }
            if self
                .items
                .get(i)
                .is_some_and(|it| folder::statistics_candidate(it, n, method, true))
                && queued.insert(i)
            {
                self.statistics_queue.rows.push_back(i);
                self.statistics_queue.queued.insert(i);
                self.statistics_queue.total += 1;
            }
        }
        if self.statistics_queue.total > 0 {
            self.statistics_queue.ctx = Some(ctx.clone());
        }
        self.pump_statistics(ctx);
    }

    /// The rows a row's Calculate measures: the selection it is part of, or the row alone,
    /// with every file under a folder. Only rows that may be measured.
    fn statistics_targets(&self, idx: usize) -> Vec<usize> {
        let (n, method) = (self.n(), self.statistics_method());
        let mut roots: Vec<usize> = if self.selected.contains(&idx) {
            self.selected.iter().copied().collect()
        } else {
            vec![idx]
        };
        roots.sort_unstable();
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        while let Some(i) = roots.pop() {
            let Some(it) = self.items.get(i).filter(|_| seen.insert(i)) else {
                continue;
            };
            if it.is_dir {
                roots.extend(it.children.iter().rev().copied());
            } else if folder::statistics_candidate(it, n, method, true) {
                rows.push(i);
            }
        }
        rows
    }

    /// Whether a batch measures rows of the explicit request now queued.
    fn own_batch(&self, job: &StatisticsJob) -> bool {
        job.manual
            && job.request == self.statistics_queue.request
            && !job.abort.load(Ordering::Relaxed)
    }

    /// Every changed file of the listing that may be measured, in list order.
    fn statistics_candidates(&self) -> Vec<usize> {
        let (n, method) = (self.n(), self.statistics_method());
        (0..self.items.len())
            .filter(|&i| folder::statistics_candidate(&self.items[i], n, method, true))
            .collect()
    }

    /// Starts the next batch of an explicit request once no other batch runs.
    fn pump_statistics(&mut self, ctx: &egui::Context) {
        if !self.statistics_idle() || self.statistics_queue.rows.is_empty() {
            if self.statistics_queue.rows.is_empty()
                && self.statistics_queue.total > 0
                && !self
                    .statistics_job
                    .as_ref()
                    .is_some_and(|job| self.own_batch(job))
            {
                self.statistics_queue.reset();
            }
            return;
        }
        let take = self.statistics_queue.rows.len().min(STATISTICS_BATCH);
        let batch: Vec<usize> = self
            .statistics_queue
            .rows
            .iter()
            .take(take)
            .copied()
            .collect();
        if let Some(started) = self.start_statistics(batch, true, ctx) {
            for i in self.statistics_queue.rows.drain(..take) {
                self.statistics_queue.queued.remove(&i);
            }
            // Rows that are no longer eligible (refreshed meanwhile, say) count as done.
            self.statistics_queue.done += take - started;
        }
    }

    /// Starts one bounded batch; returns how many rows it measures, or `None` when no
    /// worker was free. Automatic batches skip rows already measured or failed.
    fn start_statistics(
        &mut self,
        rows: impl IntoIterator<Item = usize>,
        manual: bool,
        ctx: &egui::Context,
    ) -> Option<usize> {
        if !self.statistics_idle() || (!manual && self.statistics_paused) {
            return None;
        }
        let n = self.n();
        let method = self.statistics_method();
        let mut seen = HashSet::new();
        let candidates: Vec<_> = rows
            .into_iter()
            .filter(|&i| {
                seen.insert(i)
                    && self.items.get(i).is_some_and(|it| {
                        folder::statistics_candidate(it, n, method, manual)
                            && (manual
                                || (it.change_stats.is_none()
                                    && self
                                        .statistics_failures
                                        .get(i)
                                        .copied()
                                        .flatten()
                                        .is_none()))
                    })
            })
            .take(STATISTICS_BATCH)
            .map(|i| (i, self.items[i].clone()))
            .collect();
        if candidates.is_empty() {
            return Some(0);
        }
        let Some(permit) = StatisticsPermit::try_acquire(&STATISTICS_IN_FLIGHT, STATISTICS_WORKERS)
        else {
            // Other tabs hold every worker: try again shortly, without a busy loop.
            ctx.request_repaint_after(Duration::from_millis(250));
            return None;
        };
        let count = candidates.len();
        let roots = self.roots.clone();
        let (fopts, dopts) = self.statistics_options();
        let basis = Basis::of(fopts, dopts);
        let (fopts, dopts) = (fopts.clone(), dopts.clone());
        let temps = self.temps.clone();
        let abort = Arc::new(AtomicBool::new(false));
        let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let rows = candidates.iter().map(|(i, _)| *i).collect();
        let (stop, completed, repaint) = (abort.clone(), done.clone(), ctx.clone());
        let handle = std::thread::spawn(move || {
            let _permit = permit;
            let _temps = temps;
            let mut output = Vec::with_capacity(candidates.len());
            for (index, item) in candidates {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let result =
                    folder::calculate_statistics(&roots, &item, &fopts, &dopts, manual, &stop)
                        .map(|stats| Arc::new(basis.measured(stats, &item, Origin::Calculation)));
                output.push((index, item, result));
                completed.fetch_add(1, Ordering::Relaxed);
            }
            repaint.request_repaint();
            output
        });
        self.statistics_job = Some(Box::new(StatisticsJob {
            rows,
            manual,
            generation: self.statistics_generation,
            request: self.statistics_queue.request,
            ctx: ctx.clone(),
            abort,
            done,
            handle: Some(handle),
        }));
        Some(count)
    }

    /// A numeric filter explicitly requests measurements of the rows it may hide.
    fn start_filtered_statistics(&mut self, filter: ChangeFilter, ctx: &egui::Context) {
        if !filter.numeric() {
            self.statistics_filter_work = None;
            return;
        }
        if !self.statistics_idle()
            || self.statistics_paused
            || !self.statistics_queue.rows.is_empty()
        {
            return;
        }
        let mut cursor = self
            .statistics_filter_work
            .filter(|(previous, _)| *previous == filter)
            .map_or(0, |(_, cursor)| cursor);
        let (n, method) = (self.n(), self.statistics_method());
        let mut hidden = Vec::new();
        while cursor < self.items.len() && hidden.len() < STATISTICS_BATCH {
            let i = cursor;
            cursor += 1;
            if self.items[i].change_stats.is_none()
                && self.statistics_failures.get(i).copied().flatten().is_none()
                && folder::statistics_candidate(&self.items[i], n, method, false)
            {
                hidden.push(i);
            }
        }
        let empty = hidden.is_empty();
        let started = self.start_statistics(hidden, false, ctx);
        if empty || started.is_some() {
            self.statistics_filter_work = Some((filter, cursor));
        }
    }

    /// The progress of an explicit request, as (done, total), while it runs.
    fn statistics_request_progress(&self) -> Option<(usize, usize)> {
        let queue = &self.statistics_queue;
        let running = self
            .statistics_job
            .as_ref()
            .filter(|job| self.own_batch(job))
            .map_or(0, |job| job.done.load(Ordering::Relaxed));
        (queue.total > 0).then(|| ((queue.done + running).min(queue.total), queue.total))
    }

    fn poll_statistics(&mut self) {
        if !self
            .statistics_job
            .as_ref()
            .is_some_and(|job| job.handle.as_ref().is_some_and(|h| h.is_finished()))
        {
            return;
        }
        let mut job = self.statistics_job.take().unwrap();
        let ctx = job.ctx.clone();
        let result = job.handle.take().unwrap().join();
        if job.manual && job.request == self.statistics_queue.request {
            self.statistics_queue.done += job.rows.len();
        }
        // A batch of a replaced or invalidated listing describes other rows: dropped whole.
        // One the user canceled keeps what it measured; each result is checked below.
        if job.generation != self.statistics_generation || self.running.is_some() {
            self.pump_statistics(&ctx);
            return;
        }
        let Ok(result) = result else {
            self.statistics_paused = true;
            self.statistics_queue.reset();
            self.status = tr("folder.stats_read_failed").into();
            return;
        };
        self.statistics_failures.resize(self.items.len(), None);
        let basis = self.statistics_basis();
        for (idx, snapshot, result) in result {
            // Canceled is not a property of the file: it stays eligible for a later attempt.
            if result == Err(folder::StatisticsFailure::Canceled) {
                continue;
            }
            let Some(item) = self.items.get_mut(idx) else {
                continue;
            };
            if item.rel_path() != snapshot.rel_path()
                || item.exists != snapshot.exists
                || item.size != snapshot.size
                || item.mtime != snapshot.mtime
                || item.ctime != snapshot.ctime
                || item.status != snapshot.status
                || item.byte_sha256 != snapshot.byte_sha256
            {
                continue;
            }
            // A value measured under other options than the listing's says nothing of it: it is
            // dropped, and whatever the row had stays. The generation check above keeps this
            // from happening; this keeps it from being shown if it ever does.
            if result.as_ref().is_ok_and(|m| !m.holds_for(item, basis)) {
                continue;
            }
            // The worker validated its read, but the file may have changed before publication.
            let paths: Vec<_> = self.roots.iter().map(|root| item.path(root)).collect();
            let result = if folder::statistics_fresh(&paths, item) {
                result
            } else {
                Err(folder::StatisticsFailure::Stale)
            };
            match result {
                Ok(metric) => {
                    item.change_stats = Some(metric);
                    self.statistics_failures[idx] = None;
                }
                Err(folder::StatisticsFailure::Stale) => {
                    item.change_stats = None;
                    self.statistics_failures[idx] = Some(folder::StatisticsFailure::Stale);
                }
                // A value the scan, a preview or an earlier calculation measured of these
                // same, still fresh files stays valid when a recalculation cannot run: a
                // converted document, say, or one over the explicit size limit.
                Err(reason) if item.change_stats.is_none() => {
                    self.statistics_failures[idx] = Some(reason);
                }
                Err(_) => {}
            }
        }
        // One publication per bounded batch, rather than re-sorting on every file; see
        // `update_visible`, which holds a list sorted by them still under the pointer.
        self.statistics_more = !job.manual && job.rows.len() >= STATISTICS_BATCH;
        self.statistics_publish = Some(Instant::now());
        self.statistics_epoch += 1;
        self.pump_statistics(&ctx);
    }

    fn poll(&mut self) {
        let Some(r) = &mut self.running else { return };
        if r.handle.is_finished() {
            let r = self.running.take().unwrap();
            let aborted = r.progress.abort.load(Ordering::Relaxed);
            // Same items in the same order as the streamed ones, so the selection stays valid.
            let joined = r.handle.join();
            self.failed = joined.is_err();
            self.items = joined.unwrap_or_default();
            self.stopped = aborted || self.failed;
            self.compared_at = (!self.stopped).then_some(r.started_at);
            self.elapsed = Some(r.started.elapsed());
            self.selected.retain(|&i| i < self.items.len());
            self.view_key = None;
            self.list_gen += 1;
            self.peek_cache = None;
            self.apply_pending_expanded_paths();
            // What an operation that started this comparison did, said first whatever came of it;
            // the status meanwhile said it already, so it is said once, not twice.
            let note = self.op_note.take();
            if self.failed {
                self.status = tr("status.error").into();
            } else if aborted {
                self.status = tr("msg.aborted").into();
            } else {
                self.finished = self.elapsed;
                if note.is_some() {
                    self.status.clear();
                }
                // Submodules the revision could not be read for are left out on both sides.
                if self.revision.is_some() {
                    let left_out = crate::core::git::unexported(&self.roots[0]);
                    if !left_out.is_empty() {
                        self.status = trf(
                            "msg.submodules_unexported",
                            &[("names", left_out.join(", "))],
                        );
                    }
                    if let Some(n) = crate::core::vcs::unchanged_left_out(&self.roots[0]) {
                        if !self.status.is_empty() {
                            self.status.push_str("  ");
                        }
                        let n = ("n", n.to_string());
                        self.status
                            .push_str(&trf("revisions.unchanged_omitted", &[n]));
                    }
                }
                if let Some(skipped) = self.archive_entries_skipped() {
                    if !self.status.is_empty() {
                        self.status.push_str("  ");
                    }
                    self.status.push_str(&skipped);
                }
            }
            if let Some(note) = note {
                self.status = if self.status.is_empty() {
                    note
                } else {
                    format!("{note}  {}", self.status)
                };
            }
        } else if r.updated.elapsed() >= UPDATE_INTERVAL.max(self.view_cost * 4) {
            r.updated = Instant::now();
            let updates = r.progress.take_updates();
            if !updates.is_empty() {
                let t = Instant::now();
                self.apply_updates(updates);
                self.view_cost = t.elapsed();
            }
        }
    }

    /// Shows what the running comparison has found so far: new items, and the results of
    /// the files compared since the last update.
    fn apply_updates(&mut self, updates: folder::Updates) {
        for it in updates.items {
            if let Some(p) = it.parent {
                let idx = self.items.len();
                self.items[p].children.push(idx);
            }
            self.items.push(it);
        }
        for o in updates.results {
            o.apply(&mut self.items);
        }
        let panes = self.n();
        folder::aggregate(&mut self.items, panes);
        self.view_key = None;
        self.list_gen += 1;
    }

    // ---------- visibility & sorting ----------

    fn shown(&self, it: &DirItem, cfg: &Config) -> bool {
        let n = self.n();
        if !it.exists[..n].iter().any(|&e| e) {
            return false;
        }
        match it.status {
            // Counted in no chip but All, so no chip hides them either (see `Tally::of`).
            CmpStatus::NotCompared if it.is_dir => true,
            CmpStatus::Identical => cfg.show_identical,
            CmpStatus::Different | CmpStatus::Error | CmpStatus::NotCompared => cfg.show_different,
            CmpStatus::Pending => false,
            CmpStatus::Unique => match only_side(it, n) {
                Some(s) if n == 2 && s == 1 => cfg.show_unique[2],
                Some(s) => cfg.show_unique[s],
                None => cfg.show_different,
            },
        }
    }

    /// Sorts `v` into list order after `first`, working out the result shown for each item once
    /// rather than for every comparison.
    fn sort_items(&self, v: &mut [usize], first: impl Fn(usize, usize) -> std::cmp::Ordering) {
        let n = self.n();
        let shown: BTreeMap<usize, String> = if self.sort.0 == Col::Result {
            v.iter()
                .map(|&i| (i, shown_status(&self.items[i], n, self.tallies.get(i))))
                .collect()
        } else {
            BTreeMap::new()
        };
        v.sort_by(|&a, &b| first(a, b).then_with(|| self.cmp_items(a, b, &shown)));
    }

    fn row_three_way_metrics(
        &self,
        index: usize,
    ) -> (Option<ChangeStats>, Option<ChangeStats>, Option<u64>) {
        let it = &self.items[index];
        if it.is_dir {
            (
                self.directory_stats.get(index).copied().flatten(),
                self.directory_stats_right.get(index).copied().flatten(),
                self.directory_conflicts.get(index).copied().flatten(),
            )
        } else {
            three_way_metrics(it, self.statistics_method())
        }
    }

    /// The single metric a two-way row shows, its folder's aggregate for a folder.
    fn row_metric(&self, index: usize) -> Option<ChangeStats> {
        displayed_metric(
            &self.items[index],
            self.directory_stats.get(index).copied().flatten(),
            self.statistics_method(),
            self.n(),
        )
    }

    /// `shown`: the result shown for each item, when sorting by it.
    fn cmp_items(&self, a: usize, b: usize, shown: &BTreeMap<usize, String>) -> std::cmp::Ordering {
        let (ia, ib) = (&self.items[a], &self.items[b]);
        let (col, asc) = self.sort;
        let name = || cmp_ci(&ia.name, &ib.name);
        let o = match col {
            Col::Name => ib.is_dir.cmp(&ia.is_dir).then_with(name),
            Col::Folder => cmp_ci(&ia.rel_dir, &ib.rel_dir).then_with(name),
            Col::Result => {
                let shown = |i: usize| shown.get(&i).map_or("", String::as_str);
                cmp_numeric(shown(a), shown(b)).then_with(name)
            }
            Col::Changes | Col::ChangeCount | Col::ChangeRight | Col::ChangeConflicts => {
                let metric = |_: &DirItem, index: usize| {
                    if self.n() == 3 {
                        let (left, right, _) = self.row_three_way_metrics(index);
                        if col == Col::ChangeRight {
                            right
                        } else {
                            left
                        }
                    } else {
                        self.row_metric(index)
                    }
                };
                let (ma, mb) = (metric(ia, a), metric(ib, b));
                let count_sort = col == Col::ChangeCount || col == Col::ChangeConflicts;
                if count_sort {
                    let count = |index: usize, m: Option<ChangeStats>| {
                        if col == Col::ChangeConflicts {
                            self.row_three_way_metrics(index).2
                        } else {
                            m.and_then(|m| m.blocks)
                        }
                    };
                    let (a, b) = (count(a, ma), count(b, mb));
                    return match (a, b) {
                        (Some(a), Some(b)) => {
                            (if asc { a.cmp(&b) } else { b.cmp(&a) }).then_with(name)
                        }
                        (Some(_), None) => std::cmp::Ordering::Less,
                        (None, Some(_)) => std::cmp::Ordering::Greater,
                        (None, None) => ib.is_dir.cmp(&ia.is_dir).then_with(name),
                    };
                }
                return match (ma, mb) {
                    (Some(a), Some(b)) => {
                        let order = a.cmp_ratio(b);
                        (if asc { order } else { order.reverse() }).then_with(name)
                    }
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    // Folders without a total (Folder totals off) come before unknown files.
                    (None, None) => ib.is_dir.cmp(&ia.is_dir).then_with(name),
                };
            }
            Col::Modified => newest(ia).cmp(&newest(ib)).then_with(name),
            Col::SideModified(s) => ia.mtime[s].cmp(&ib.mtime[s]).then_with(name),
            Col::Size(s) => ia.size[s].cmp(&ib.size[s]).then_with(name),
            Col::Ext => cmp_ci(sort_ext(ia), sort_ext(ib)).then_with(name),
        };
        if asc {
            o
        } else {
            o.reverse()
        }
    }

    fn visibility(&self, cfg: &Config) -> Vec<bool> {
        let query = self.search.trim().to_lowercase();
        let filter = if cfg.folder_columns.changes {
            cfg.folder_columns.change_filter
        } else {
            ChangeFilter::All
        };
        let matches = |it: &DirItem| it.name.to_lowercase().contains(&query);
        let mut vis = vec![false; self.items.len()];
        for i in (0..self.items.len()).rev() {
            let it = &self.items[i];
            let magnitude = if filter == ChangeFilter::All {
                true
            } else if it.is_dir && !cfg.folder_columns.directory_changes {
                // Without folder totals, a folder is shown for the files it holds only.
                false
            } else if self.n() == 3 {
                let (left, right, _) = self.row_three_way_metrics(i);
                filter.matches(left) || filter.matches(right)
            } else {
                filter.matches(self.row_metric(i))
            };
            vis[i] = if it.is_dir && !it.children.is_empty() {
                it.children.iter().any(|&c| vis[c])
                    || if query.is_empty() {
                        self.shown(it, cfg) && magnitude && it.status != CmpStatus::Identical
                    } else {
                        self.shown(it, cfg) && magnitude && matches(it)
                    }
            } else {
                self.shown(it, cfg) && magnitude && (query.is_empty() || matches(it))
            };
        }
        vis
    }

    fn flat_list(&self, cfg: &Config) -> Vec<usize> {
        let vis = self.visibility(cfg);
        let mut v: Vec<usize> = (0..self.items.len())
            .filter(|&i| vis[i] && (!self.items[i].is_dir || self.items[i].children.is_empty()))
            .collect();
        self.sort_items(&mut v, |a, b| {
            if self.sort.0 == Col::Name {
                cmp_ci(&self.items[a].rel_dir, &self.items[b].rel_dir)
            } else {
                std::cmp::Ordering::Equal
            }
        });
        v
    }

    /// Works out the list and its counts again when they may have changed. Then draws once
    /// more, as the chips above the list may have shown the old counts this frame.
    fn update_visible(&mut self, ctx: &egui::Context, cfg: &Config) {
        // The tree has no Folder column to show the sort on.
        // Nor a hidden column.
        let fc = cfg.folder_columns;
        if let Some(landed) = self.statistics_publish {
            // Sorted by the statistics, the rows would move under the pointer as each batch
            // lands: they are re-sorted once it leaves the list, or the results stop coming.
            let by_changes = matches!(
                self.sort.0,
                Col::Changes | Col::ChangeCount | Col::ChangeRight | Col::ChangeConflicts
            );
            let quiet = landed.elapsed();
            // The first results and the last are taken in at once, the rest at most every
            // STATISTICS_PUBLISH_EVERY.
            let working = self.statistics_job.is_some()
                || !self.statistics_queue.rows.is_empty()
                || self.statistics_more;
            let since = self.statistics_published.map(|t| t.elapsed());
            let due = !working || since.is_none_or(|t| t >= STATISTICS_PUBLISH_EVERY);
            // An empty list has no rows to hold still, only ones to show.
            let held = by_changes
                && self.list_hovered
                && !self.visible.is_empty()
                && quiet < STATISTICS_SETTLE;
            if due && !held {
                self.statistics_publish = None;
                self.statistics_published = Some(Instant::now());
                self.view_key = None;
            } else {
                // Folder totals follow the results; only the order waits for the pointer.
                if due && self.totals_epoch != self.statistics_epoch {
                    self.refresh_folder_totals(cfg);
                    self.statistics_published = Some(Instant::now());
                }
                // Back when the hold ends or the next results are due, whichever is first.
                let next = STATISTICS_PUBLISH_EVERY
                    .saturating_sub(since.unwrap_or_default())
                    .max(Duration::from_millis(1));
                let wait = if held {
                    next.min(STATISTICS_SETTLE - quiet)
                } else {
                    next
                };
                ctx.request_repaint_after(wait);
            }
        }
        if self.collect_statistics != fc.changes || self.statistics_policy != fc.statistics_policy {
            self.cancel_statistics();
            // The running batch is dropped unfinished: the request it belongs to ends with it,
            // rather than finishing its progress over rows it never measured.
            self.statistics_queue.reset();
            self.statistics_descendant_exhausted.clear();
            self.statistics_filter_work = None;
            self.statistics_paused = false;
        }
        self.collect_statistics = fc.changes;
        self.statistics_policy = fc.statistics_policy;
        let hidden = match self.sort.0 {
            Col::Name | Col::Folder => false,
            Col::Result => !fc.result,
            Col::Changes | Col::ChangeCount | Col::ChangeRight | Col::ChangeConflicts => {
                !fc.changes
            }
            Col::Modified => !fc.modified,
            Col::SideModified(_) => !fc.side_modified,
            Col::Size(_) => !fc.sizes,
            Col::Ext => !fc.ext,
        };
        if hidden || cfg.tree_mode && self.sort.0 == Col::Folder {
            self.sort = (Col::Name, true);
            self.view_key = None;
            self.list_gen += 1;
        }
        let key = (
            cfg.tree_mode,
            cfg.show_identical,
            cfg.show_different,
            cfg.show_unique,
            [fc.changes, fc.directory_changes],
            if fc.changes {
                fc.change_filter
            } else {
                ChangeFilter::All
            },
        );
        if self.view_key != Some(key) {
            self.view_key = Some(key);
            let t = Instant::now();
            self.rebuild_visible(cfg);
            self.view_cost += t.elapsed();
            ctx.request_repaint();
        }
    }

    fn rebuild_visible(&mut self, cfg: &Config) {
        (self.tallies, self.total) = Tally::of(&self.items, self.n());
        self.refresh_folder_totals(cfg);
        self.reorder_visible(cfg);
    }

    /// Lists the items again, for a change of which folders are expanded alone: the counts and
    /// folder totals depend on the items, not on the expansion, and walk all of them, so
    /// stepping from file to file keeps them.
    fn reorder_visible(&mut self, cfg: &Config) {
        self.list_gen += 1;
        let item = |at: Option<usize>| at.and_then(|v| self.visible.get(v).copied());
        let (cursor, anchor) = (item(self.cursor), item(self.anchor));
        self.visible = if self.review_filtering() {
            self.review_list(cfg)
        } else {
            self.display_order(cfg, false)
        };
        // The cursor stays on its item, or where it was when that is no longer listed.
        let visible = &self.visible;
        let place = |at: Option<usize>, item: Option<usize>| {
            item.and_then(|i| visible.iter().position(|&x| x == i))
                .or_else(|| Some(at?.min(visible.len().checked_sub(1)?)))
        };
        self.cursor = place(self.cursor, cursor);
        self.anchor = place(self.anchor, anchor);
    }

    /// Works out the folders' aggregate statistics again, leaving the listing's order alone.
    fn refresh_folder_totals(&mut self, cfg: &Config) {
        let complete = self.statistics_complete();
        let method = self.statistics_method();
        // Folder totals walk the whole listing: skipped when they are not shown.
        let changes = cfg.folder_columns.changes && cfg.folder_columns.directory_changes;
        let three = changes && self.n() == 3;
        self.directory_stats = if changes {
            directory_statistics(&self.items, complete, method, self.n(), false)
        } else {
            Vec::new()
        };
        self.directory_stats_right = if three {
            directory_statistics(&self.items, complete, method, 3, true)
        } else {
            Vec::new()
        };
        self.directory_conflicts = if three {
            directory_conflicts(
                &self.items,
                complete && method == CompareMethod::FullContents,
            )
        } else {
            Vec::new()
        };
        self.totals_epoch = self.statistics_epoch;
    }

    fn review_filtering(&self) -> bool {
        self.review_filter.is_some()
    }

    /// The files eligible for review under the current folder filters and search.
    fn review_candidates<'a>(&'a self, cfg: &Config) -> impl Iterator<Item = (usize, &'a DirItem)> {
        self.items
            .iter()
            .enumerate()
            .zip(self.visibility(cfg))
            .filter_map(|((i, item), visible)| (visible && !item.is_dir).then_some((i, item)))
    }

    /// Reviewed / total for the tab overview when decisions already exist; never starts a scan.
    pub fn overview_review_progress(&self, cfg: &Config) -> Option<(usize, usize)> {
        if self.workspace.entries.is_empty() {
            return None;
        }
        let progress = self
            .workspace
            .progress(self.review_candidates(cfg).map(|(_, item)| item.rel_path()));
        Some((progress.reviewed(), progress.total))
    }

    /// The files the review filter lists, in display order.
    fn review_list(&self, cfg: &Config) -> Vec<usize> {
        self.flat_list(cfg)
            .into_iter()
            .filter(|&i| {
                !self.items[i].is_dir
                    && self.review_filter.is_none_or(|filter| {
                        filter.lists(&self.workspace.decision(&self.items[i].rel_path()))
                    })
            })
            .collect()
    }

    /// Listed items in display order; with `expand_all`, as if every folder were expanded.
    fn display_order(&self, cfg: &Config, expand_all: bool) -> Vec<usize> {
        if !cfg.tree_mode {
            return self.flat_list(cfg);
        }
        let vis = self.visibility(cfg);
        let searching = expand_all || !self.search.trim().is_empty();
        let mut out = Vec::new();
        let mut roots: Vec<usize> = (0..self.items.len())
            .filter(|&i| self.items[i].parent.is_none() && vis[i])
            .collect();
        self.sort_items(&mut roots, |_, _| std::cmp::Ordering::Equal);
        let mut stack: Vec<usize> = roots.into_iter().rev().collect();
        while let Some(i) = stack.pop() {
            out.push(i);
            let it = &self.items[i];
            if it.is_dir && (searching || self.expanded.contains(&it.rel_path())) {
                let mut ch: Vec<usize> = it.children.iter().copied().filter(|&c| vis[c]).collect();
                self.sort_items(&mut ch, |_, _| std::cmp::Ordering::Equal);
                stack.extend(ch.into_iter().rev());
            }
        }
        out
    }

    /// A file that is not present on every side of this compare. Next and previous pass over
    /// it, including when the file pane would otherwise compare the selection.
    fn missing_a_side(&self, i: usize) -> bool {
        let it = &self.items[i];
        let n = self.n();
        !it.is_dir && !it.exists[..n].iter().all(|&e| e)
    }

    /// A file next and previous stop at. A file missing on a side stays in the list, and
    /// stepping passes over it: there is no file on that side to compare.
    fn is_different_file(&self, i: usize) -> bool {
        let it = &self.items[i];
        !it.is_dir && it.status == CmpStatus::Different && !self.missing_a_side(i)
    }

    /// A text file of a three-way compare that both sides changed, unlike the middle and each
    /// other: the files next and previous conflict look for open conflicts in.
    fn may_conflict(&self, i: usize) -> bool {
        let it = &self.items[i];
        self.n() == 3
            && !it.is_dir
            && !it.binary
            && it.status == CmpStatus::Different
            && it.diff_side.is_none()
            && it.exists.iter().all(|&e| e)
    }

    /// The order next and previous go through items in: as listed with every folder
    /// expanded, or the flat list for the review filter; with the files the review filter
    /// lists, which alone are stopped at.
    fn step_base(&self, cfg: &Config) -> (Vec<usize>, Option<HashSet<usize>>) {
        if self.review_filtering() {
            let listed = self.review_list(cfg).into_iter().collect();
            (self.flat_list(cfg), Some(listed))
        } else {
            (self.display_order(cfg, true), None)
        }
    }

    /// The files next and previous stop at: the changed files that are present on every side,
    /// in display order. A file missing on a side is passed over.
    fn stops(&self, cfg: &Config) -> std::rc::Rc<Stops> {
        let key = (
            self.list_gen,
            cfg.tree_mode,
            cfg.show_identical,
            cfg.show_different,
            cfg.show_unique,
        );
        if let Some((k, stops)) = &*self.stops.borrow() {
            if *k == key {
                return stops.clone();
            }
        }
        let (order, listed) = self.step_base(cfg);
        let mut rank = vec![None; self.items.len()];
        let mut item = HashMap::with_capacity(order.len());
        for (r, &i) in order.iter().enumerate() {
            rank[i] = Some(r);
            item.insert(self.items[i].rel_path(), i);
        }
        let files = order
            .into_iter()
            .filter(|&i| {
                self.is_different_file(i) && listed.as_ref().is_none_or(|l| l.contains(&i))
            })
            .collect();
        let stops = std::rc::Rc::new(Stops { files, rank, item });
        *self.stops.borrow_mut() = Some((key, stops.clone()));
        stops
    }

    /// The file with differences listed after (or before) the item at `rel`, in display order,
    /// also when the review filter leaves that item out.
    pub fn adjacent_different_file(&self, cfg: &Config, rel: &str, forward: bool) -> Option<usize> {
        self.adjacent_stop(cfg, rel, forward, false)
    }

    /// As [`Self::adjacent_different_file`], among the files that may have open conflicts.
    pub fn adjacent_conflict_file(&self, cfg: &Config, rel: &str, forward: bool) -> Option<usize> {
        self.adjacent_stop(cfg, rel, forward, true)
    }

    fn adjacent_stop(
        &self,
        cfg: &Config,
        rel: &str,
        forward: bool,
        conflicts: bool,
    ) -> Option<usize> {
        let s = self.stops(cfg);
        let pos = s.rank[*s.item.get(rel)?]?;
        let wanted = |i: &&usize| !conflicts || self.may_conflict(**i);
        if forward {
            let after = s.files.partition_point(|&i| s.rank[i] <= Some(pos));
            s.files[after..].iter().find(wanted).copied()
        } else {
            let before = s.files.partition_point(|&i| s.rank[i] < Some(pos));
            s.files[..before].iter().rev().find(wanted).copied()
        }
    }

    /// The first (or last) file with differences, in display order.
    fn edge_different_file(&self, cfg: &Config, first: bool) -> Option<usize> {
        let stops = &self.stops(cfg).files;
        if first {
            stops.first().copied()
        } else {
            stops.last().copied()
        }
    }

    /// "File 8 / 42" for item `item` among the files next and previous stop at, or
    /// "File 8 · Scanning…" while the count may still grow.
    fn stop_label(&self, cfg: &Config, item: Option<usize>) -> String {
        let stops = &self.stops(cfg).files;
        let pos = item.and_then(|item| stops.iter().position(|&i| i == item));
        let n = pos.map_or("–".to_string(), |p| (p + 1).to_string());
        if self.running.is_some() {
            format!("{} · {}", trf("nav.file", &[("n", n)]), tr("nav.scanning"))
        } else {
            trf(
                "nav.file_of",
                &[("n", n), ("total", stops.len().to_string())],
            )
        }
    }

    /// The position of file `rel` among the files next and previous stop at, for the status
    /// bar of a tab opened from this compare.
    pub fn file_label(&self, cfg: &Config, rel: &str) -> String {
        let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
        let item = self
            .items
            .iter()
            .position(|it| it.name == name && *it.rel_dir == *dir);
        self.stop_label(cfg, item)
    }

    /// The position shown in the status bar: the file under the cursor among the files next
    /// and previous stop at, and the difference of its docked compare.
    fn nav_label(&self, cfg: &Config) -> Option<String> {
        let cur = self.cursor_item()?;
        if self.items[cur].is_dir {
            return None;
        }
        let mut label = self.stop_label(cfg, Some(cur));
        if let Some((i, Dock::Ready(Some(v), ..))) = &self.dock {
            if *i == cur {
                let (pos, total) = v.diff_position();
                let n = pos.map_or("–".to_string(), |p| (p + 1).to_string());
                label.push_str(" · ");
                label.push_str(&trf(
                    "nav.diff_of",
                    &[("n", n), ("total", total.to_string())],
                ));
            }
        }
        Some(label)
    }

    /// Keeps the status bar's account of the cursor row's change statistics current: the
    /// keyboard's way to what the cell's tooltip tells the pointer. Worked out again only
    /// when the row, the list or the statistics work changes, as a folder's reason walks it.
    fn update_cursor_statistics(&mut self, cfg: &Config) {
        let fc = cfg.folder_columns;
        let key = (
            self.cursor_item(),
            [
                self.list_gen,
                self.statistics_epoch,
                self.totals_epoch,
                crate::i18n::language_id() as u64,
            ],
            [fc.changes, fc.directory_changes, self.statistics_paused],
            fc.statistics_policy,
            self.statistics_job
                .as_ref()
                .map(|job| (job.request, job.rows.first().copied(), job.rows.len())),
            (
                self.statistics_queue.request,
                self.statistics_queue.rows.len(),
            ),
        );
        if self
            .cursor_stats
            .as_ref()
            .is_some_and(|known| known.0 == key)
        {
            return;
        }
        let text = self.cursor_statistics(cfg);
        self.cursor_stats = Some(Box::new((key, text)));
    }

    /// What the Changes column says of the row under the cursor, in words.
    fn cursor_statistics(&self, cfg: &Config) -> Option<String> {
        let fc = cfg.folder_columns;
        let idx = self.cursor_item()?;
        let it = self.items.get(idx)?;
        if !fc.changes || self.running.is_some() || it.is_dir && !fc.directory_changes {
            return None;
        }
        let in_job = self
            .statistics_job
            .as_ref()
            .is_some_and(|job| job.rows.contains(&idx));
        let text = if in_job {
            tr("folder.stats_calculating").to_string()
        } else if self.statistics_queue.queued.contains(&idx) {
            tr("folder.stats_queued").to_string()
        } else if self.n() == 3 {
            match self.row_three_way_metrics(idx) {
                (None, None, _) => self.statistics_reason(it, idx, fc.statistics_policy),
                (left, right, conflicts) => {
                    let side = |to: usize, metric: Option<ChangeStats>| {
                        label_value(
                            &format!("{} → {}", side_name(1, 3), side_name(to, 3)),
                            &metric_description(metric),
                        )
                    };
                    let mut parts = vec![side(0, left), side(2, right)];
                    if let Some(n) = conflicts {
                        parts.push(label_value(tr("folder.stats_conflicts"), &n.to_string()));
                    }
                    parts.join(" · ")
                }
            }
        } else {
            match self.row_metric(idx) {
                Some(stats) => change_details(stats).join(" · "),
                None => self.statistics_reason(it, idx, fc.statistics_policy),
            }
        };
        Some(label_value(tr("col.changes"), &text))
    }

    /// The item under the cursor.
    fn cursor_item(&self) -> Option<usize> {
        self.cursor
            .or(self.anchor)
            .and_then(|v| self.visible.get(v))
            .copied()
    }

    /// The docked file compare, when it shows the item under the cursor.
    fn docked_view(&mut self) -> Option<&mut DockView> {
        let cur = self.cursor_item();
        match &mut self.dock {
            Some((i, Dock::Ready(Some(v), ..))) if Some(*i) == cur => Some(v),
            _ => None,
        }
    }

    /// The docked text compare, when the item under the cursor is previewed as text.
    fn docked_text(&mut self) -> Option<&mut TextView> {
        match self.docked_view() {
            Some(DockView::Text(v)) => Some(v),
            _ => None,
        }
    }

    /// Current difference block of the docked text preview, when one is selected.
    pub(crate) fn docked_block(&self) -> Option<usize> {
        let cur = self.cursor_item()?;
        match &self.dock {
            Some((i, Dock::Ready(Some(DockView::Text(v)), ..))) if *i == cur => v.cur_block,
            _ => None,
        }
    }

    /// What the file pane says when it is not showing a compare.
    fn dock_note(&self, i: usize) -> String {
        let it = &self.items[i];
        if it.is_dir {
            tr("peek.folder").to_string()
        } else if self.missing_a_side(i) {
            status_text(it, self.n())
        } else if it.size[..self.n()]
            .iter()
            .any(|s| s.unwrap_or(0) > DOCK_MAX_BYTES)
        {
            tr("peek.too_large").to_string()
        } else {
            tr("dock.not_text").to_string()
        }
    }

    /// The item under the cursor, while the docked file compare is still loading it as text.
    fn docking(&self, cfg: &Config) -> Option<usize> {
        let cur = self.cursor_item()?;
        let ready = matches!(self.dock, Some((i, Dock::Ready(..) | Dock::Failed(_))) if i == cur);
        (cfg.folder_file_pane && !ready && may_dock(&self.items[cur], self.n())).then_some(cur)
    }

    /// Next or previous difference: in the docked file compare, then on to the adjacent file
    /// with differences, which the docked compare opens at its first (or last) difference.
    pub fn step_diff(&mut self, forward: bool, cfg: &Config) {
        self.dock_forward = forward;
        self.dock_conflicts = false;
        // A file missing on a side is not compared, even when the file pane has it selected.
        if self.cursor_item().is_some_and(|i| self.missing_a_side(i)) {
            self.step_file(forward, cfg);
            return;
        }
        // Moving on before the file shows would skip its differences: the step waits for it.
        if let Some(cur) = self.docking(cfg) {
            let step = if forward { 1 } else { -1 };
            match &mut self.dock_land {
                Some(land) if land.item == cur && !land.conflicts => land.steps += step,
                land => *land = Some(Land::new(cur, forward)),
            }
            return;
        }
        if matches!(&self.dock, Some((i, Dock::Failed(_))) if Some(*i) == self.cursor_item()) {
            self.step_file(forward, cfg);
            return;
        }
        let moved = self.docked_view().is_some_and(|v| {
            if forward {
                v.next_diff(false)
            } else {
                v.prev_diff(false)
            }
        });
        if !moved {
            self.step_file(forward, cfg);
        }
    }

    /// First or last difference of the docked file compare, or else the first or last file
    /// with differences.
    pub fn edge_diff(&mut self, first: bool, cfg: &Config) {
        // A file missing on a side is not compared: first and last go to a file on every side.
        let skip = self.cursor_item().is_some_and(|i| self.missing_a_side(i));
        if !skip {
            if let Some(cur) = self.docking(cfg) {
                self.dock_land = Some(Land::new(cur, first));
                return;
            }
            if let Some(v) = self.docked_view() {
                if first {
                    v.first_diff();
                } else {
                    v.last_diff();
                }
                return;
            }
        }
        if let Some(i) = self.edge_different_file(cfg, first) {
            self.step_to(i, first, cfg);
        } else if self.review_filtering() {
            self.notice = Some("msg.no_listed_different_files");
        } else if self.running.is_some() || self.stopped {
            self.notice = Some(self.no_more_files(first, false));
        } else {
            self.notice = Some("msg.no_different_files");
        }
    }

    /// What to say when there is no file to step to: the compare may still list more, or
    /// may have been stopped before it listed them all.
    pub fn no_more_files(&self, forward: bool, conflicts: bool) -> &'static str {
        if self.running.is_some() {
            "msg.no_more_files_yet"
        } else if self.stopped {
            "msg.no_more_files_stopped"
        } else {
            match (forward, conflicts) {
                (true, false) => "msg.no_next_file",
                (false, false) => "msg.no_prev_file",
                (true, true) => "msg.no_next_conflict_file",
                (false, true) => "msg.no_prev_conflict_file",
            }
        }
    }

    /// Next or previous open conflict: in the docked file compare, then on through the files
    /// both sides changed, passing over those without open conflicts once they are loaded.
    pub fn step_conflict(&mut self, forward: bool, cfg: &Config) {
        self.dock_forward = forward;
        self.dock_conflicts = true;
        if self.cursor_item().is_some_and(|i| self.missing_a_side(i)) {
            self.step_conflict_file(forward, cfg);
            return;
        }
        if let Some(cur) = self.docking(cfg) {
            let step = if forward { 1 } else { -1 };
            match &mut self.dock_land {
                Some(land) if land.item == cur && land.conflicts => land.steps += step,
                land => *land = Some(Land::conflict(cur, forward)),
            }
            return;
        }
        if matches!(&self.dock, Some((i, Dock::Failed(_))) if Some(*i) == self.cursor_item()) {
            self.step_conflict_file(forward, cfg);
            return;
        }
        let moved = self.docked_text().is_some_and(|v| {
            if forward {
                v.next_diff(true)
            } else {
                v.prev_diff(true)
            }
        });
        if !moved {
            self.step_conflict_file(forward, cfg);
        }
    }

    fn step_conflict_file(&mut self, forward: bool, cfg: &Config) {
        self.dock_forward = forward;
        self.dock_conflicts = true;
        let next = match self.cursor_item() {
            Some(i) => self.adjacent_conflict_file(cfg, &self.items[i].rel_path(), forward),
            None => {
                let stops = &self.stops(cfg).files;
                let mut open = stops.iter().copied().filter(|&i| self.may_conflict(i));
                if forward {
                    open.next()
                } else {
                    open.last()
                }
            }
        };
        if let Some(i) = next {
            if self.reveal(i, cfg) && self.docking(cfg) == Some(i) {
                self.dock_land = Some(Land::conflict(i, forward));
            }
        } else {
            self.notice = Some(self.no_more_files(forward, true));
        }
    }

    fn step_file(&mut self, forward: bool, cfg: &Config) {
        self.dock_forward = forward;
        self.dock_conflicts = false;
        let next = match self.cursor_item() {
            Some(i) => self.adjacent_different_file(cfg, &self.items[i].rel_path(), forward),
            None => self.edge_different_file(cfg, forward),
        };
        if let Some(i) = next {
            self.step_to(i, forward, cfg);
        } else {
            self.notice = Some(self.no_more_files(forward, false));
        }
    }

    /// Selects file `i`, which the docked file compare then opens at its first (or last)
    /// difference.
    fn step_to(&mut self, i: usize, first: bool, cfg: &Config) {
        if self.reveal(i, cfg) && self.docking(cfg) == Some(i) {
            self.dock_land = Some(Land::new(i, first));
        }
    }

    /// Selects item `i`, expanding its folders and scrolling to it, and returns the action that
    /// opens it.
    pub fn reveal_and_open(&mut self, i: usize, cfg: &Config) -> Option<FolderAction> {
        self.reveal(i, cfg);
        self.open_action(i, None)
    }

    /// Whether the file compare docked below the list is still being opened.
    pub fn dock_loading(&self) -> bool {
        matches!(self.dock, Some((_, Dock::Waiting(_) | Dock::Loading(_))))
    }

    /// Selects `rel` without opening it. Returns false if it is missing or filtered out.
    pub fn select_rel(&mut self, rel: &str, cfg: &Config) -> bool {
        if self
            .cursor_item()
            .is_some_and(|i| self.items[i].rel_path() == rel)
        {
            return true;
        }
        self.items
            .iter()
            .position(|it| it.rel_path() == rel)
            .is_some_and(|i| self.reveal(i, cfg))
    }

    /// The file under the cursor and the difference its docked compare shows.
    pub fn cursor_position(&self) -> Option<(String, Option<usize>)> {
        let cur = self.cursor_item()?;
        let at = match &self.dock {
            Some((i, Dock::Ready(Some(v), ..))) if *i == cur => v.diff_position().0,
            _ => None,
        };
        Some((self.items[cur].rel_path(), at))
    }

    /// Opens the review of the file under the cursor, beside the list.
    pub fn open_review(&mut self) {
        self.drawer_open = true;
        self.drawer_tab = FolderPanel::Review;
        if let Some(i) = self.cursor_item().filter(|&i| !self.items[i].is_dir) {
            self.workspace.current = Some(self.items[i].rel_path());
        }
    }

    /// Selects item `i`, expanding its folders and scrolling to it; whether it is listed.
    fn reveal(&mut self, i: usize, cfg: &Config) -> bool {
        let mut p = self.items[i].parent;
        let mut expanded = false;
        while let Some(pi) = p {
            expanded |= self.expanded.insert(self.items[pi].rel_path());
            p = self.items[pi].parent;
        }
        if expanded || !self.visible.contains(&i) {
            // the files stopped at are in order as if every folder were expanded
            let kept = self.stops.take().filter(|(k, _)| k.0 == self.list_gen);
            self.reorder_visible(cfg);
            if let Some((k, stops)) = kept {
                *self.stops.borrow_mut() = Some(((self.list_gen, k.1, k.2, k.3, k.4), stops));
            }
        }
        let Some(v) = self.visible.iter().position(|&x| x == i) else {
            return false;
        };
        self.selected = BTreeSet::from([i]);
        self.anchor = Some(v);
        self.cursor = Some(v);
        self.scroll_to = Some(v);
        true
    }

    // ---------- operations ----------

    /// Relative path of the primary selected item, for shareable change locations.
    pub fn selected_rel_path(&self) -> Option<String> {
        // Prefer the docked / cursor row so Copy matches the hunk from docked_block().
        let i = self
            .cursor_item()
            .or_else(|| self.selected.iter().next().copied())?;
        let path = self.items.get(i)?.rel_path();
        (!path.is_empty()).then_some(path)
    }

    fn selected_targets(&self) -> Vec<usize> {
        // skip items whose ancestor is also selected
        self.selected
            .iter()
            .copied()
            .filter(|&i| {
                let item = &self.items[i];
                if item.is_dir && item.status == CmpStatus::Error && item.error.is_some() {
                    return false;
                }
                let mut p = self.items[i].parent;
                while let Some(pi) = p {
                    if self.selected.contains(&pi) {
                        return false;
                    }
                    p = self.items[pi].parent;
                }
                true
            })
            .collect()
    }

    /// Whether files can be copied to or deleted from side `s` now.
    fn writable(&self, s: usize) -> bool {
        !self.read_only.get(s).copied().unwrap_or(false) && self.file_job.is_none()
    }

    pub fn request_op_copy(&mut self, from: usize, to: usize, cfg: &Config) {
        if !self.writable(to) {
            return;
        }
        let targets: Vec<usize> = self
            .selected_targets()
            .into_iter()
            .filter(|&i| self.items[i].exists[from])
            .collect();
        if targets.is_empty() {
            return;
        }
        let op = PendingOp {
            kind: OpKind::Copy { from, to },
            targets,
        };
        if cfg.confirm_operations {
            self.confirm = Some(op);
        } else {
            self.execute(op, cfg);
        }
    }

    fn request_op(&mut self, kind: OpKind, cfg: &Config) {
        match kind {
            OpKind::Copy { from, to } => self.request_op_copy(from, to, cfg),
            OpKind::Delete { side } => {
                if side.map_or(self.file_job.is_some(), |s| !self.writable(s)) {
                    return;
                }
                let targets = self.selected_targets();
                if !targets.is_empty() {
                    // deletions are always confirmed
                    self.confirm = Some(PendingOp { kind, targets });
                }
            }
        }
    }

    fn execute(&mut self, op: PendingOp, cfg: &Config) {
        self.invalidate_statistics();
        self.dock = None;
        self.dock_land = None;
        self.merge_job = None;
        self.merge_plan = None;
        let mut errors = Vec::new();
        let mut any_dir = false;
        let mut done = 0;
        for &i in &op.targets {
            let it = &self.items[i];
            any_dir |= it.is_dir;
            let r = match op.kind {
                OpKind::Copy { from, to } => {
                    let (src, dest) = (it.path(&self.roots[from]), it.path(&self.roots[to]));
                    let fetched = self.is_remote_side(to);
                    // On the server's side only as an empty folder: what it holds there was not
                    // fetched, so copying into it would meet files not known here, and copying it
                    // elsewhere would copy an empty folder for one that is not.
                    let placeholder = |s: usize| self.shallow_sides.contains(&s) && it.exists[s];
                    if it.is_dir && (placeholder(to) || placeholder(from)) {
                        let option = ("option", tr("label.recursive").to_string());
                        Err(anyhow::anyhow!(trf("folder.copy_shallow", &[option])))
                    } else if let (true, true, Some(filter)) =
                        (fetched, it.is_dir, &self.fetched_filter)
                    {
                        // What the server's side was fetched without is not copied to it either.
                        folder::copy_under(
                            &src,
                            &dest,
                            &self.roots[to],
                            Some((filter, &it.rel_path())),
                        )
                    } else {
                        folder::copy_under(&src, &dest, &self.roots[to], None)
                    }
                }
                OpKind::Delete { side } => {
                    let sides: Vec<usize> = match side {
                        Some(s) => vec![s],
                        None => (0..self.n()).filter(|&s| it.exists[s]).collect(),
                    };
                    let sides = sides.into_iter().filter(|&s| !self.read_only[s]);
                    sides.filter(|&s| it.exists[s]).try_for_each(|s| {
                        folder::delete_under(
                            &it.path(&self.roots[s]),
                            &self.roots[s],
                            cfg.use_recycle_bin,
                        )
                    })
                }
            };
            match r {
                Ok(()) => done += 1,
                Err(e) => errors.push(format!("{}: {e}", it.rel_path())),
            }
        }
        if done > 0 {
            let touched: Vec<usize> = match op.kind {
                OpKind::Copy { to, .. } => vec![to],
                OpKind::Delete { side: Some(s) } => vec![s],
                OpKind::Delete { side: None } => (0..self.n()).collect(),
            };
            for s in touched {
                self.mark_written(s);
            }
        }
        let mut said = trf("msg.op_done", &[("n", done.to_string())]);
        if !errors.is_empty() {
            said.push_str(&format!(" — {}: {}", tr("status.error"), errors.join("; ")));
        }
        // A folder copied or deleted (or partly, before an error) changes what is listed under
        // it: compared again. What the operation did and why it failed stays said meanwhile,
        // and after the comparison, which would otherwise clear it.
        if any_dir {
            self.start_compare();
            self.status = said.clone();
            self.op_note = Some(said);
            return;
        }
        self.status = said;
        for &i in &op.targets {
            folder::refresh_file_item(&mut self.items, i, &self.roots, &self.fopts, &self.dopts);
            // ancestors may now exist on the target side
            let mut p = self.items[i].parent;
            while let Some(pi) = p {
                for s in 0..self.n() {
                    self.items[pi].exists[s] = self.items[pi].path(&self.roots[s]).is_dir();
                }
                p = self.items[pi].parent;
            }
        }
        let n = self.n();
        folder::aggregate(&mut self.items, n);
        self.view_key = None;
        self.list_gen += 1;
    }

    /// The kind of compare for the file `rel` where its name does not tell: text, for one that
    /// a review holds as the text read from it.
    fn review_kind(&self, rel: &str) -> Option<FileKind> {
        (self.review_converted.contains(rel)).then_some(FileKind::Text)
    }

    fn open_action(&self, i: usize, kind: Option<FileKind>) -> Option<FolderAction> {
        let it = &self.items[i];
        let n = self.n();
        let paths: Vec<PathBuf> = self.roots.iter().map(|r| it.path(r)).collect();
        if it.is_dir {
            if self.snapshot_options.is_some() {
                return None;
            }
            if it.exists[..n].iter().all(|&e| e) {
                return Some(FolderAction::OpenFolders { paths });
            }
            return None;
        }
        let missing: Vec<bool> = (0..n).map(|s| !it.exists[s]).collect();
        let rel = it.rel_path();
        let kind = kind.or(self.review_kind(&rel));
        let descriptions = (0..n)
            .map(|s| {
                let root = self.display_roots.get(s).filter(|_| self.read_only[s])?;
                Some(format!("{root}/{rel}"))
            })
            .collect();
        Some(FolderAction::OpenFiles {
            paths,
            missing,
            read_only: self.read_only.clone(),
            descriptions,
            kind,
            rel: it.rel_path(),
            rules: self.rules.clone(),
            snapshot_options: self.snapshot_options.clone(),
        })
    }

    /// The different files the list shows, as its filters, chips, search and review filter leave
    /// it, folded folders' files included, in the list's order.
    fn listed_different_files(&self, cfg: &Config) -> Vec<usize> {
        let listed = if self.review_filtering() {
            self.review_list(cfg)
        } else {
            self.display_order(cfg, true)
        };
        listed
            .into_iter()
            .filter(|&i| {
                let it = &self.items[i];
                !it.is_dir && it.status == CmpStatus::Different
            })
            .collect()
    }

    /// The different files the list shows, each to open in a tab of its own. The app opens
    /// at most [`Config::open_diff_tabs_limit`] of those not opened yet; 0 opens every one.
    fn diff_tabs_action(&self, cfg: &Config) -> Option<FolderAction> {
        let files: Vec<FolderAction> = self
            .listed_different_files(cfg)
            .into_iter()
            .filter_map(|i| self.open_action(i, None))
            .collect();
        (!files.is_empty()).then_some(FolderAction::OpenDiffTabs { files, more: 0 })
    }

    /// Files *Open all in tabs* has already opened or found open in this comparison.
    pub fn diff_tabs_seen(&self) -> &HashSet<String> {
        &self.diff_tabs_seen
    }

    /// Records files *Open all in tabs* opened or found open, so the next click opens the rest.
    pub fn note_diff_tabs_seen(&mut self, rels: impl IntoIterator<Item = String>) {
        for rel in rels {
            self.diff_tabs_pending.remove(&rel);
            self.diff_tabs_seen.insert(rel);
        }
    }

    /// Records a file *Open all in tabs* started that does not have a tab yet.
    pub fn note_diff_tabs_pending(&mut self, rel: String) {
        if !self.diff_tabs_seen.contains(&rel) {
            self.diff_tabs_pending.insert(rel);
        }
    }

    /// The tab for `rel` is open: if *Open all in tabs* started it, remember that it opened.
    pub fn finish_diff_tabs_pending(&mut self, rel: &str) {
        if self.diff_tabs_pending.remove(rel) {
            self.diff_tabs_seen.insert(rel.to_string());
        }
    }

    /// Files *Open all in tabs* started that still have no tab.
    pub fn diff_tabs_pending(&self) -> &HashSet<String> {
        &self.diff_tabs_pending
    }

    /// Drops a pending file that never opened, so the next click can try it again.
    pub fn drop_diff_tabs_pending(&mut self, rel: &str) {
        self.diff_tabs_pending.remove(rel);
    }

    /// Forgets which files *Open all in tabs* already opened, so a later click can open them again.
    pub fn clear_diff_tabs_seen(&mut self) {
        self.diff_tabs_seen.clear();
        self.diff_tabs_pending.clear();
    }

    fn has_two_local_folders(&self) -> bool {
        self.n() == 2
            && self.temps.is_empty()
            && self.snapshot_options.is_none()
            && self.revision.is_none()
            && !self.remote_sides.iter().any(|&remote| remote)
    }

    fn selected_pair(&self, selected: &BTreeSet<usize>) -> Option<[String; 2]> {
        if selected.len() != 2 {
            return None;
        }
        let mut paths = [None, None];
        for &index in selected {
            let item = self.items.get(index)?;
            match (item.is_dir, item.exists) {
                (false, [true, false, false]) => paths[0] = Some(item.rel_path()),
                (false, [false, true, false]) => paths[1] = Some(item.rel_path()),
                _ => return None,
            }
        }
        let [left, right] = paths;
        Some([left?, right?])
    }

    fn open_pair(&self, pair: &[String; 2]) -> Option<FolderAction> {
        if !self.has_two_local_folders() || self.running.is_some() {
            return None;
        }
        let path = |side: usize| {
            let item = self
                .items
                .iter()
                .find(|it| !it.is_dir && it.exists[side] && it.rel_path() == pair[side])?;
            let path = item.path(&self.roots[side]);
            std::fs::symlink_metadata(&path)
                .ok()?
                .is_file()
                .then_some(path)
        };
        Some(FolderAction::OpenPair {
            paths: [path(0)?, path(1)?],
            rules: self.rules.clone(),
        })
    }

    /// Lines shown by the quick preview: a unified diff for text files on both sides,
    /// otherwise what is known about each side.
    fn preview(&self, i: usize) -> Vec<(PeekKind, String)> {
        let it = &self.items[i];
        let n = self.n();
        let mut out = Vec::new();
        let paths: Vec<PathBuf> = self.roots.iter().map(|r| it.path(r)).collect();
        let small = (0..n).all(|s| it.size[s].unwrap_or(0) <= PEEK_MAX_BYTES);
        let present: Vec<usize> = (0..n).filter(|&s| it.exists[s]).collect();
        let push_text = |out: &mut Vec<(PeekKind, String)>, text: &str| {
            let mut lines = text.lines();
            for line in lines.by_ref().take(PEEK_MAX_LINES) {
                let kind = if line.starts_with("+++") || line.starts_with("---") {
                    PeekKind::Meta
                } else if line.starts_with("@@") {
                    PeekKind::Hunk
                } else if line.starts_with('+') {
                    PeekKind::Add
                } else if line.starts_with('-') {
                    PeekKind::Del
                } else {
                    PeekKind::Plain
                };
                out.push((kind, line.to_string()));
            }
            if lines.next().is_some() {
                out.push((PeekKind::Meta, "…".into()));
            }
        };
        if !it.is_dir && !it.binary && small {
            if n == 2 && present.len() == 2 {
                if let (Ok(a), Ok(b)) = (
                    crate::core::unpacker::load_compare_doc(&paths[0], &self.dopts, None),
                    crate::core::unpacker::load_compare_doc(&paths[1], &self.dopts, None),
                ) {
                    let rel = it.rel_path();
                    let input = patch::PatchInput {
                        name_a: &format!("a/{rel}"),
                        name_b: &format!("b/{rel}"),
                        date_a: "",
                        date_b: "",
                        a: &a.lines,
                        b: &b.lines,
                        final_newline_a: a.final_newline,
                        final_newline_b: b.final_newline,
                    };
                    let p = match patch::make_doc_patch(
                        &input,
                        &[&a, &b],
                        &self.dopts,
                        PatchStyle::Unified,
                        3,
                    ) {
                        Ok(p) => p,
                        Err(e) => {
                            out.push((PeekKind::Meta, e));
                            return out;
                        }
                    };
                    if p.is_empty() {
                        out.push((PeekKind::Plain, tr("msg.identical").into()));
                    }
                    push_text(&mut out, &p);
                    return out;
                }
            } else if let [s] = present[..] {
                if let Ok(doc) =
                    crate::core::unpacker::load_compare_doc(&paths[s], &self.dopts, None)
                {
                    out.push((
                        PeekKind::Meta,
                        trf("status.only", &[("side", side_name(s, n).into())]),
                    ));
                    push_text(&mut out, &doc.lines.join("\n"));
                    return out;
                }
            }
        }
        for s in 0..n {
            let what = if it.exists[s] {
                format!("{}  {}", fmt_size(it.size[s]), fmt_time(it.mtime[s]))
            } else {
                tr("peek.missing").to_string()
            };
            out.push((PeekKind::Meta, format!("{}: {what}", side_name(s, n))));
        }
        out.push((PeekKind::Plain, String::new()));
        out.push((PeekKind::Plain, status_text(it, n)));
        let note = if it.is_dir {
            "peek.folder"
        } else if it.binary {
            "peek.binary"
        } else if !small {
            "peek.too_large"
        } else {
            "peek.open_hint"
        };
        out.push((PeekKind::Plain, tr(note).into()));
        out
    }

    fn peek_window(&mut self, ctx: &egui::Context) {
        if !self.peek {
            return;
        }
        let Some(&i) = self
            .cursor
            .or(self.anchor)
            .and_then(|v| self.visible.get(v))
        else {
            self.peek = false;
            return;
        };
        if self.peek_cache.as_ref().map(|(k, _)| *k) != Some(i) {
            self.peek_cache = Some((i, self.preview(i)));
        }
        let Some((_, lines)) = &self.peek_cache else {
            return;
        };
        let mut open = true;
        let title = self.items[i].rel_path();
        let peek_w = widgets::dialog_fit_width(ctx, widgets::dialog_size::PEEK);
        let peek_h =
            widgets::dialog_size::PEEK_HEIGHT.min((ctx.content_rect().height() - 80.0).max(240.0));
        widgets::dialog_window(ctx, &title)
            .id(self.id.with("peek"))
            .fixed_size([peek_w, peek_h])
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                if widgets::dialog_title_info(ui, &title) {
                    open = false;
                }
                widgets::dialog_hint(ui, tr("peek.hint"));
                ui.add_space(widgets::SECTION_GAP);
                let pal = widgets::pal(ui);
                let font = FontId::monospace(theme::size::small());
                let row_h = ui.fonts_mut(|f| f.row_height(&font));
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, lines.len(), |ui, range| {
                        for (kind, text) in &lines[range] {
                            let colors = crate::ui::theme::colors(ui.visuals().dark_mode);
                            let color = match kind {
                                PeekKind::Plain => pal.text,
                                PeekKind::Meta => pal.text_dim,
                                PeekKind::Hunk => colors.modified,
                                PeekKind::Add => colors.added_marker,
                                PeekKind::Del => colors.removed_marker,
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(text).font(font.clone()).color(color),
                                )
                                .extend(),
                            );
                        }
                    });
            });
        if !open {
            self.peek = false;
        }
    }

    /// Copies the selected items of side `side` into `dest` on another thread, keeping their
    /// relative paths.
    pub fn copy_to_folder(&mut self, side: usize, dest: &Path) {
        if self.file_job.is_some() {
            return;
        }
        let jobs: Vec<(String, PathBuf)> = self
            .selected_targets()
            .into_iter()
            .filter(|&i| self.items[i].exists[side])
            .map(|i| {
                (
                    self.items[i].rel_path(),
                    self.items[i].path(&self.roots[side]),
                )
            })
            .collect();
        let dest = dest.to_path_buf();
        self.status = tr("msg.copying").to_string();
        self.file_job = Some((
            std::thread::spawn(move || {
                let mut done = 0;
                let mut errors = Vec::new();
                for (rel, from) in jobs {
                    match folder::copy_under(&from, &dest.join(&rel), &dest, None) {
                        Ok(()) => done += 1,
                        Err(e) => errors.push(format!("{rel}: {e}")),
                    }
                }
                (done, errors)
            }),
            false,
        ));
    }

    /// Takes the result of a finished copy or merge. Returns whether one is still running.
    fn poll_file_job(&mut self) -> bool {
        if !self.file_job.as_ref().is_some_and(|(j, _)| j.is_finished()) {
            return self.file_job.is_some();
        }
        let Some((job, rescan)) = self.file_job.take() else {
            return false;
        };
        self.merge_stop = None;
        let (done, errors) = job
            .join()
            .unwrap_or_else(|_| (0, vec![tr("status.error").to_string()]));
        if rescan {
            if done > 0 {
                self.mark_archives_dirty();
            }
            self.start_compare();
        }
        self.status = trf("msg.op_done", &[("n", done.to_string())]);
        if !errors.is_empty() {
            self.status
                .push_str(&format!(" — {}: {}", tr("status.error"), errors.join("; ")));
        }
        false
    }

    /// Asks where to copy the selected items of side `side`.
    fn pick_copy_destination(&mut self, side: usize) {
        if self.selected.is_empty() {
            return;
        }
        if let Some(dest) = rfd::FileDialog::new()
            .set_title(tr("cmd.copy_to_folder"))
            .ask_folder()
        {
            self.copy_to_folder(side, &dest);
        }
    }

    /// Selects the items whose name matches one of the `;`-separated wildcards, among those
    /// the view options show, opening the folders that hold them.
    pub fn select_matching(&mut self, patterns: &str, cfg: &Config) {
        let res: Vec<regex::Regex> = patterns
            .split(';')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .filter_map(crate::core::filter::wildcard_to_regex)
            .collect();
        let vis = self.visibility(cfg);
        self.selected = (0..self.items.len())
            .filter(|&i| {
                let it = &self.items[i];
                vis[i] && self.shown(it, cfg) && res.iter().any(|re| re.is_match(&it.name))
            })
            .collect();
        for &i in &self.selected {
            let mut p = self.items[i].parent;
            while let Some(pi) = p {
                self.expanded.insert(self.items[pi].rel_path());
                p = self.items[pi].parent;
            }
        }
        self.rebuild_visible(cfg);
        self.view_key = None;
        self.list_gen += 1;
        let first = self.visible.iter().position(|i| self.selected.contains(i));
        self.anchor = first;
        self.cursor = first;
        self.scroll_to = first;
        // The status line counts a selection of more than one item by itself.
        self.status = if self.selected.len() > 1 {
            String::new()
        } else {
            format!("{} {}", self.selected.len(), tr("label.selected"))
        };
    }

    pub fn open_select_pattern(&mut self) {
        self.select_pattern = Some(String::new());
    }

    pub fn open_goto_location(&mut self) {
        self.goto_location = Some(String::new());
    }

    /// Selects the folder item named by a shareable change location.
    ///
    /// May queue [`FolderAction::ShowAll`] / [`FolderAction::FilePane`] so chips and the
    /// file pane catch up on the next frame.
    pub fn apply_change_location(
        &mut self,
        loc: &crate::core::change_explorer::ChangeLocation,
        cfg: &Config,
    ) -> Result<(), &'static str> {
        use crate::core::change_explorer::ChangeLocation;
        let (file, block) = match loc {
            ChangeLocation::FolderFile { file } => (file, None),
            ChangeLocation::TextHunk { file, block } => (file, Some(*block)),
            // Binary / table / tree locations open the file; precise offsets need the file pane.
            ChangeLocation::BinaryRange { file, .. }
            | ChangeLocation::TableRecord { file, .. }
            | ChangeLocation::StructuredPath { file, .. } => (file, None),
        };
        let want = file.replace('\\', "/");
        let base = (!want.contains('/')).then_some(want.as_str());
        let matches: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let rel = item.rel_path().replace('\\', "/");
                (rel == want
                    || base.is_some_and(|b| {
                        std::path::Path::new(&rel)
                            .file_name()
                            .and_then(|n| n.to_str())
                            == Some(b)
                    }))
                .then_some(i)
            })
            .collect();
        let i = match matches.as_slice() {
            [i] => *i,
            [] => return Err("msg.change_location_not_found"),
            many => many
                .iter()
                .copied()
                .find(|&i| self.items[i].rel_path().replace('\\', "/") == want)
                .ok_or("msg.change_location_not_found")?,
        };
        self.search.clear();
        self.review_filter = None;
        self.view_key = None;
        if !self.shown(&self.items[i], cfg) {
            self.pending_actions.push(FolderAction::ShowAll);
        }
        if block.is_some() && !cfg.folder_file_pane {
            self.pending_actions.push(FolderAction::FilePane(true));
        }
        let mut p = self.items[i].parent;
        while let Some(pi) = p {
            self.expanded.insert(self.items[pi].rel_path());
            p = self.items[pi].parent;
        }
        if !self.reveal(i, cfg) {
            self.rebuild_visible(cfg);
            self.selected = BTreeSet::from([i]);
            if let Some(v) = self.visible.iter().position(|&x| x == i) {
                self.anchor = Some(v);
                self.cursor = Some(v);
                self.scroll_to = Some(v);
            } else {
                self.anchor = None;
                self.cursor = None;
                self.pending_reveal = Some(i);
            }
        }
        if let Some(block) = block {
            let rel = self.items[i].rel_path();
            match &mut self.dock {
                Some((dock_i, Dock::Ready(Some(view), ..))) if *dock_i == i => {
                    let block = match view {
                        DockView::Text(v) => {
                            crate::core::change_explorer::resolve_text_hunk_block_filtered(
                                &rel,
                                block,
                                &v.diff,
                                |b| b < v.diff.blocks.len() && !v.diff.blocks[b].ignored,
                            )?
                        }
                        _ => block,
                    };
                    if !view.select_block(block) {
                        return Err("msg.change_location_not_found");
                    }
                    return Ok(());
                }
                Some((dock_i, Dock::Ready(None, ..) | Dock::Failed(_))) if *dock_i == i => {
                    // Same item, but not a text preview — nothing to land on.
                    return Err("msg.change_location_not_found");
                }
                _ => {
                    self.dock_land = Some(Land {
                        item: i,
                        at: LandAt::Block(block),
                        steps: 0,
                        conflicts: false,
                    });
                }
            }
        }
        Ok(())
    }

    /// Finishes a Go to once ShowAll / FilePane from a prior frame have taken effect.
    fn finish_pending_goto(&mut self, cfg: &Config) {
        let Some(i) = self.pending_reveal else {
            return;
        };
        if i >= self.items.len() || !self.shown(&self.items[i], cfg) {
            return;
        }
        self.pending_reveal = None;
        let _ = self.reveal(i, cfg);
    }

    /// Counts of the compared items: a label and a value per row.
    pub fn statistics(&self) -> Vec<(String, String)> {
        let n = self.n();
        let (same, diff, uniq, err) = folder::status_counts(&self.items);
        let files = self.items.iter().filter(|i| !i.is_dir);
        let mut rows = vec![
            (tr("stats.files").to_string(), files.clone().count()),
            (
                tr("stats.folders").to_string(),
                self.items.iter().filter(|i| i.is_dir).count(),
            ),
            (tr("stats.identical").to_string(), same),
            (tr("stats.different").to_string(), diff),
            (tr("stats.unique").to_string(), uniq),
            (tr("stats.errors").to_string(), err),
        ]
        .into_iter()
        .map(|(k, v)| (k, v.to_string()))
        .collect::<Vec<_>>();
        for s in 0..n {
            let only = files
                .clone()
                .filter(|it| (0..n).all(|o| it.exists[o] == (o == s)))
                .count();
            rows.push((
                trf("stats.only_in", &[("side", side_name(s, n).into())]),
                only.to_string(),
            ));
        }
        for s in 0..n {
            let size: u64 = files.clone().filter_map(|it| it.size[s]).sum();
            rows.push((
                trf("stats.total_size", &[("side", side_name(s, n).into())]),
                fmt_size(Some(size)),
            ));
        }
        rows
    }

    /// Plans a 3-way merge into the middle folder, to be confirmed.
    pub fn request_merge(&mut self) {
        if self.n() != 3 || self.running.is_some() || !self.writable(1) {
            return;
        }
        if self.merge_job.is_some() {
            return;
        }
        // Folders not listed would be merged as empty ones, and their files left out.
        if self.stopped || !self.whole_tree {
            self.status = tr("msg.folder_merge_incomplete").to_string();
            return;
        }
        let (mut items, roots) = (self.items.clone(), self.roots.clone());
        for item in &mut items {
            if crate::core::unpacker::find(&self.dopts, &item.path(&roots[0])).is_some() {
                item.binary = true;
            }
        }
        self.merge_job = Some(std::thread::spawn(move || {
            folder_merge::plan(&items, &roots)
        }));
        self.status = tr("msg.folder_merge_planning").to_string();
    }

    /// Takes the merge plan once it is ready.
    fn poll_merge(&mut self, ctx: &egui::Context) {
        if !self.merge_job.as_ref().is_some_and(|j| j.is_finished()) {
            if self.merge_job.is_some() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        }
        match self.merge_job.take().map(JoinHandle::join) {
            Some(Ok(plan)) if !plan.stale.is_empty() => {
                self.status = trf(
                    "msg.folder_merge_stale",
                    &[
                        ("n", plan.stale.len().to_string()),
                        ("file", self.items[plan.stale[0]].rel_path()),
                    ],
                );
            }
            Some(Ok(plan)) if plan.steps.is_empty() => {
                self.status = tr("msg.folder_merge_nothing").to_string();
            }
            Some(Ok(plan)) => {
                self.status.clear();
                self.merge_plan = Some(plan);
            }
            _ => self.status = tr("status.error").to_string(),
        }
    }

    pub fn handles_escape(&self) -> bool {
        self.has_dialog() || self.peek || self.note_edit.is_some()
    }

    /// Whether one of the view's dialogs is open, so the app leaves the keyboard to it.
    pub fn has_dialog(&self) -> bool {
        self.confirm.is_some()
            || self.merge_plan.is_some()
            || self.select_pattern.is_some()
            || self.goto_location.is_some()
            || self.sync.is_some()
    }

    /// Whether a synchronization is changing files now, which quitting would cut short.
    pub fn syncing(&self) -> bool {
        self.sync.as_ref().is_some_and(|d| d.busy())
    }

    /// Whether a synchronization is being planned or applied, so its dialog is not settled yet.
    pub fn sync_settling(&self) -> bool {
        self.sync.as_ref().is_some_and(|d| d.planning() || d.busy())
    }

    /// Whether copying or deleting files is still going on.
    pub fn has_file_job(&self) -> bool {
        self.file_job.is_some()
    }

    /// Opens the preview of synchronizing the two folders, which changes nothing until asked.
    pub fn request_sync(&mut self) {
        if self.n() != 2 || self.running.is_some() || self.file_job.is_some() {
            return;
        }
        if self.stopped || !self.whole_tree {
            self.status = tr("folder_sync.err_incomplete").to_string();
            return;
        }
        let scope = folder_sync::Scope {
            complete: true,
            excluded: self.filter.excludes_anything()
                || self.revision.is_some()
                || self.fopts.skip_hidden,
            filter: self.filter_spec.clone(),
            skip_hidden: self.fopts.skip_hidden,
            copy_links: false,
            content_checked: self.fopts.method.trusts_identical_bytes(),
            compared_at: self.compared_at,
            // Clocks are probed on the planning thread when the dialog opens.
            root_clocks: [None, None],
            root_devs: [None, None],
        };
        let writable = [self.writable(0), self.writable(1)];
        self.sync = Some(Box::new(SyncDialog::new(
            self.items.clone(),
            self.roots.clone(),
            self.display_roots.clone(),
            scope,
            writable,
            self.has_two_local_folders(),
            self.id,
        )));
    }

    fn merge_dialog(&mut self, ui: &Ui, cfg: &Config) {
        let Some(plan) = self.merge_plan.take() else {
            return;
        };
        let (mut keep, mut run) = (true, false);
        let c = plan.counts();
        widgets::modal(ui.ctx(), self.id.with("merge")).show(ui.ctx(), |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
            let pal = widgets::pal(ui);
            widgets::dialog_heading(ui, tr("cmd.folder_merge"));
            ui.label(trf(
                "msg.folder_merge_plan",
                &[
                    ("copies", c.copies.to_string()),
                    ("deletes", c.deletes.to_string()),
                    ("merges", c.merges.to_string()),
                ],
            ));
            let list = |ui: &mut Ui, items: Vec<usize>| {
                widgets::dialog_list(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for &i in items.iter().take(10) {
                        ui.label(
                            egui::RichText::new(self.items[i].rel_path())
                                .monospace()
                                .color(pal.text_dim),
                        );
                    }
                    if items.len() > 10 {
                        ui.label("…");
                    }
                });
            };
            if c.deletes > 0 {
                ui.add_space(widgets::SECTION_GAP);
                ui.label(tr("msg.folder_merge_deletes"));
                list(
                    ui,
                    plan.items_where(|s| matches!(s, Step::Delete | Step::Prune)),
                );
            }
            if c.conflicts > 0 {
                ui.add_space(widgets::SECTION_GAP);
                ui.label(
                    egui::RichText::new(trf(
                        "msg.folder_merge_conflicts",
                        &[("n", c.conflicts.to_string())],
                    ))
                    .color(pal.warning),
                );
                list(ui, plan.items_where(|s| matches!(s, Step::Conflict)));
            }
            widgets::dialog_footer(ui, |ui| {
                let ok = ui.add_enabled_ui(plan.changes() > 0, |ui| {
                    widgets::commit_button(ui, tr("btn.merge"), c.deletes > 0)
                });
                if ok.inner.clicked() {
                    run = true;
                    keep = false;
                }
                if widgets::secondary_button(ui, tr("btn.cancel")).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    keep = false;
                }
            });
        });
        if run {
            let (items, roots) = (self.items.clone(), self.roots.clone());
            let recycle = cfg.use_recycle_bin;
            let backup = crate::core::fsutil::backup_on();
            let stop = Arc::new(AtomicBool::new(false));
            self.merge_stop = Some(stop.clone());
            self.status = tr("msg.folder_merge_applying").to_string();
            self.file_job = Some((
                std::thread::spawn(move || {
                    let stop = || stop.load(Ordering::Relaxed);
                    folder_merge::apply_until(plan, &items, &roots, recycle, backup, &stop)
                }),
                true,
            ));
        } else if keep {
            self.merge_plan = Some(plan);
        }
    }

    fn select_pattern_dialog(&mut self, ui: &Ui, cfg: &Config) {
        let Some(mut text) = self.select_pattern.take() else {
            return;
        };
        let (mut keep, mut run) = (true, false);
        widgets::modal(ui.ctx(), self.id.with("select_pattern")).show(ui.ctx(), |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::SMALL);
            // A menu over it, such as its field's, has the keys while it is open. (This
            // dialog is itself the modal one, so unlike the Go to dialogs it does not ask.)
            let covered = egui::Popup::is_any_open(ui.ctx());
            let keys = (!covered).then(|| widgets::DialogKeys::begin(ui));
            let moved = keys.as_ref().is_some_and(widgets::DialogKeys::moved);
            let close = widgets::dialog_title_close(ui, tr("cmd.select_pattern"));
            keep &= !close.clicked();
            widgets::dialog_hint(ui, tr("hint.select_pattern"));
            let r = ui
                .add(
                    egui::TextEdit::singleline(&mut text)
                        .hint_text("*.c; *.h")
                        .desired_width(f32::INFINITY),
                )
                .accessible_name(plain_label(tr("cmd.select_pattern")));
            if !moved && r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                run = true;
            }
            widgets::dialog_footer(ui, |ui| {
                let ok = widgets::primary_button(ui, tr("btn.ok"));
                let cancel = widgets::secondary_button(ui, tr("btn.cancel"));
                run |= ok.clicked();
                // Escape closes the menu over it first, not the dialog too.
                if cancel.clicked() || (!covered && ui.input(|i| i.key_pressed(Key::Escape))) {
                    keep = false;
                }
                if let Some(keys) = keys {
                    keys.end(ui.ctx(), &[&r, &ok, &cancel, &close]);
                }
            });
        });
        if run {
            self.select_matching(&text, cfg);
        } else if keep {
            self.select_pattern = Some(text);
        }
    }

    fn goto_location_dialog(&mut self, ui: &Ui, cfg: &Config) {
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
            match crate::core::change_explorer::parse_location(text.trim()) {
                Ok(loc) => {
                    if let Err(msg) = self.apply_change_location(&loc, cfg) {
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

    #[cfg(test)]
    fn dock_view(&self, i: usize, cfg: &Config) -> Option<DockView> {
        let kind = self.review_kind(&self.items[i].rel_path());
        load_dock_view(&self.items[i], &self.roots, cfg, &self.dopts, None, kind)
            .ok()
            .and_then(|(view, _)| view)
    }

    /// The item the docked file compare shows once loaded, and its current difference.
    #[cfg(test)]
    pub fn docked(&self) -> Option<(String, Option<usize>)> {
        match &self.dock {
            Some((i, Dock::Ready(Some(v), ..))) => {
                Some((self.items[*i].rel_path(), v.diff_position().0))
            }
            _ => None,
        }
    }

    /// Moves the docked file compare along: it waits for the selection to settle, loads the
    /// files in the background, then shows them.
    fn update_dock(&mut self, ctx: &egui::Context, cfg: &Config) {
        // Prefer the list cursor; while Go to waits on ShowAll, keep the pending item so a
        // hunk land is not dropped when the row is still chip-hidden.
        let cur = self.cursor_item().or(self.pending_reveal);
        if cur != self.dock.as_ref().map(|d| d.0) {
            self.dock = cur.map(|i| (i, Dock::Waiting(Instant::now())));
            self.dock_land = self.dock_land.filter(|l| Some(l.item) == cur);
        }
        if let Some((i, Dock::Ready(view, stamp, checked))) = &mut self.dock {
            if checked.elapsed() >= DOCK_RECHECK {
                *checked = Instant::now();
                if mtimes(&self.items[*i], &self.roots) != *stamp {
                    // Loaded again, it shows the same difference as before.
                    let at = view.as_ref().and_then(|v| v.diff_position().0);
                    if let Some(n) = at {
                        self.dock_land.get_or_insert(Land {
                            item: *i,
                            at: LandAt::Nth(n),
                            steps: 0,
                            conflicts: false,
                        });
                    }
                    let since = Instant::now().checked_sub(DOCK_DELAY);
                    self.dock = Some((*i, Dock::Waiting(since.unwrap_or_else(Instant::now))));
                }
            }
        }
        let Some((i, state)) = &self.dock else {
            return;
        };
        let i = *i;
        let mut step_on = None;
        let next = match state {
            // A file stepped to is wanted at once.
            Dock::Waiting(since)
                if since.elapsed() >= DOCK_DELAY || self.dock_land.is_some_and(|l| l.item == i) =>
            {
                let (it, roots) = (self.items[i].clone(), self.roots.clone());
                let reuse = (self.can_reuse_statistics() && it.change_stats.is_none())
                    .then(|| self.statistics_method());
                let (cfg, dopts) = (cfg.clone(), self.dopts.clone());
                let kind = self.review_kind(&it.rel_path());
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(load_dock_view(&it, &roots, &cfg, &dopts, reuse, kind));
                });
                Some(Dock::Loading(rx))
            }
            Dock::Loading(rx) => match rx.try_recv() {
                Ok(Ok((mut view, statistics))) => {
                    if let Some(statistics) = statistics.filter(|_| {
                        self.can_reuse_statistics() && self.items[i].change_stats.is_none()
                    }) {
                        let item = &self.items[i];
                        let paths: Vec<_> = self.roots.iter().map(|root| item.path(root)).collect();
                        if statistics.holds_for(item, self.statistics_basis())
                            && folder::statistics_fresh(&paths, item)
                        {
                            self.items[i].change_stats = Some(statistics);
                            if let Some(failure) = self.statistics_failures.get_mut(i) {
                                *failure = None;
                            }
                            self.view_key = None;
                        }
                    }
                    let land = self.dock_land.take().filter(|l| l.item == i);
                    if let Some(land) = land {
                        let first = !matches!(land.at, LandAt::Last);
                        // passed over, the file leaves every step asked for to the next one
                        match (&mut view, land.at) {
                            (Some(v), LandAt::First | LandAt::Last) if land.conflicts => {
                                if !v.edge_conflict(first) {
                                    step_on = Some((first, true, land.steps));
                                }
                            }
                            (Some(v), LandAt::First) => v.first_diff(),
                            (Some(v), LandAt::Last) => v.last_diff(),
                            (Some(v), LandAt::Nth(n)) => v.go_to_diff(n),
                            (Some(v), LandAt::Block(block)) => {
                                let ok = match v {
                                    DockView::Text(tv) => {
                                        let rel = self.items[i].rel_path();
                                        match crate::core::change_explorer::resolve_text_hunk_block_filtered(
                                            &rel,
                                            block,
                                            &tv.diff,
                                            |b| b < tv.diff.blocks.len() && !tv.diff.blocks[b].ignored,
                                        ) {
                                            Ok(b) => {
                                                tv.select_block(b);
                                                true
                                            }
                                            Err(_) => false,
                                        }
                                    }
                                    _ => v.select_block(block),
                                };
                                if !ok {
                                    self.status = tr("msg.change_location_not_found").to_string();
                                }
                            }
                            // Not shown as text, so it has no conflicts to stop at.
                            (None, _) if land.conflicts => {
                                step_on = Some((first, true, land.steps));
                            }
                            (None, LandAt::Block(_)) => {
                                self.status = tr("msg.change_location_not_found").to_string();
                            }
                            (None, _) => {}
                        }
                        if let (Some(v), None) = (&mut view, step_on) {
                            let (n, sign) = (land.steps.abs(), land.steps.signum());
                            for taken in 0..n {
                                let forward = sign > 0;
                                let moved = if forward {
                                    v.next_diff(land.conflicts)
                                } else {
                                    v.prev_diff(land.conflicts)
                                };
                                if !moved {
                                    // this step lands in the next file; the rest go on from there
                                    let rest = (n - taken - 1) * sign;
                                    step_on = Some((forward, land.conflicts, rest));
                                    break;
                                }
                            }
                        }
                    }
                    Some(Dock::Ready(
                        view,
                        mtimes(&self.items[i], &self.roots),
                        Instant::now(),
                    ))
                }
                Ok(Err(error)) => {
                    self.dock_land = None;
                    Some(Dock::Failed(error))
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.dock_land = None;
                    Some(Dock::Failed(tr("dock.load_failed").to_string()))
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            },
            _ => None,
        };
        if let Some(state) = next {
            self.dock = Some((i, state));
        }
        // Steps asked for while the file loaded went past its differences or conflicts.
        if let Some((forward, conflicts, rest)) = step_on {
            if conflicts {
                self.step_conflict_file(forward, cfg);
            } else {
                self.step_file(forward, cfg);
            }
            if let Some(land) = self.dock_land.as_mut() {
                land.steps += rest;
            }
        }
        if !matches!(self.dock, Some((_, Dock::Ready(..) | Dock::Failed(_)))) {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn dock_ui(&mut self, ui: &mut Ui, cfg: &Config, c: &Colors) {
        self.update_dock(ui.ctx(), cfg);
        let avail = ui.available_height();
        let rules = self.used_rules().to_string();
        let mut step = None;
        let mut conflict_step = None;
        let mut skip = false;
        let mut retry = false;
        // The share of the view it takes is remembered, in this run and the next, rather than
        // its height: a taller or shorter window gives it the same share. When the height it
        // is in changes, the panel forgets its own size and starts again at that share.
        let pane_id = widgets::remembered("folder_file_pane");
        let ratio_id = pane_id.with("ratio");
        let last_id = pane_id.with("last");
        let last = ui.data(|d| d.get_temp::<f32>(last_id));
        let same_room = last.is_some_and(|a| (a - avail).abs() < 0.5);
        // Where egui keeps the panel's size and its edge's drag: under the id it is given,
        // within the view's scope.
        let panel_id = ui.scope_id().with_salt(egui::IdSalt::new(pane_id));
        if !same_room {
            ui.data_mut(|d| d.remove::<egui::containers::panel::PanelState>(panel_id));
        }
        if let Some(r) = self.pending_dock_ratio.take() {
            let r = r.clamp(0.1, 0.95);
            self.dock_ratio = r;
            ui.data_mut(|d| d.insert_persisted(ratio_id, r));
        }
        let ratio = ui
            .data_mut(|d| d.get_persisted::<f32>(ratio_id))
            .filter(|r| r.is_finite())
            .unwrap_or(self.dock_ratio)
            .clamp(0.1, 0.95);
        self.dock_ratio = ratio;
        let most = (avail - 120.0).max(100.0);
        let maximized = self.dock_max;
        let panel = if maximized {
            egui::Panel::bottom(pane_id.with("max"))
                .resizable(false)
                .exact_size(avail)
        } else {
            egui::Panel::bottom(pane_id)
                .resizable(true)
                .default_size((avail * ratio).clamp(100.0, most))
                .size_range(100.0..=most)
        };
        // What the header names: the file docked, or nothing yet.
        let docked_name = self.dock.as_ref().map(|(i, _)| self.items[*i].rel_path());
        let dock_diff = match &self.dock {
            Some((_, Dock::Ready(Some(v), ..))) => Some(v.diff_position()),
            _ => None,
        };
        let can_open = matches!(self.dock, Some((_, Dock::Ready(..) | Dock::Failed(_))));
        let mut open_tab = false;
        let mut toggle_max = false;
        let mut header_prev = false;
        let mut header_next = false;
        let shown = panel.frame(egui::Frame::new()).show(ui, |ui| {
            // The panel keeps the height its contents take, not the one it gave them: a view
            // that draws shorter for a frame (a converted document just loaded) would shrink it
            // for good. It always takes all of it.
            ui.set_min_height(ui.available_height());
            dock_header(
                ui,
                docked_name.as_deref(),
                dock_diff,
                can_open,
                maximized,
                DockHeaderOut {
                    open_tab: &mut open_tab,
                    toggle_max: &mut toggle_max,
                    prev: &mut header_prev,
                    next: &mut header_next,
                },
            );
            match &mut self.dock {
                Some((_, Dock::Ready(Some(DockView::Text(v)), ..))) => {
                    // Snapshot reviews keep the saved options; lock the docked chip too.
                    if let Some(opts) = &self.snapshot_options {
                        if !v.is_frozen() {
                            v.freeze_options((**opts).clone());
                        }
                    } else {
                        match v.options_for(&self.dopts) {
                            Some(o) => v.set_options(&o),
                            None => v.set_options(&self.dopts),
                        }
                    }
                    v.ui(ui, cfg, c);
                    if let Some(notice) = v.preview_notice.take() {
                        self.notice = Some(notice);
                    }
                    step = v.step_file.take();
                    conflict_step = v.step_conflict.take();
                    if let Some(r) = v.rule_request.take() {
                        self.rule_request = Some(r);
                    }
                    if let Some(layout) = v.layout_choice.take() {
                        self.layout_choice = Some(layout);
                    }
                    if std::mem::take(&mut v.export_request) {
                        let name = report::html_file_name(&v.titles());
                        self.file_report =
                            Some((name, v.html_report_job(&rules, cfg.report_detail)));
                    }
                    if self.snapshot_options.is_some() {
                        v.pending_diff = None;
                        v.open_compare_options = false;
                    } else {
                        if let Some(opts) = v.pending_diff.take() {
                            crate::ui::compare_profile::apply_profile_fields(
                                &mut self.dopts,
                                &opts,
                            );
                            self.pending_diff = Some(opts);
                            self.rescan_for_diff = true;
                        }
                        if std::mem::take(&mut v.open_compare_options) {
                            self.open_compare_options = true;
                        }
                    }
                }
                Some((_, Dock::Ready(Some(DockView::Binary(v)), ..))) => {
                    v.ui(ui, cfg, c);
                    step = v.step_file.take();
                    if let Some(layout) = v.layout_choice.take() {
                        self.layout_choice = Some(layout);
                    }
                    if let Some(on) = v.moved_choice.take() {
                        self.moved_choice = Some(on);
                    }
                }
                Some((_, Dock::Ready(Some(DockView::Image(v)), ..))) => {
                    v.ui(ui, cfg, c);
                    step = v.step_file.take();
                    if let Some(prefs) = v.prefs_choice.take() {
                        self.image_prefs = Some(prefs);
                    }
                }
                Some((i, Dock::Failed(error))) => {
                    let path = self.items[*i].rel_path();
                    widgets::error_state(ui, &path, Some(error.as_str()), |ui| {
                        ui.horizontal(|ui| {
                            retry = widgets::secondary_button(ui, tr("btn.retry")).clicked();
                            skip = widgets::secondary_button(ui, tr("btn.skip")).clicked();
                        });
                    });
                }
                other => {
                    let (item, comparing) = match other {
                        Some((i, Dock::Ready(None, ..))) => (Some(*i), false),
                        Some(_) => (None, true),
                        None => (None, false),
                    };
                    let note = if let Some(i) = item {
                        self.dock_note(i)
                    } else if comparing {
                        tr("msg.comparing").to_string()
                    } else {
                        tr("dock.hint").to_string()
                    };
                    let mark = if comparing {
                        widgets::StateMark::Spinner
                    } else {
                        widgets::StateMark::Icon(Icon::Compare)
                    };
                    widgets::empty_state(ui, mark, &note, None, widgets::pal(ui).text_dim, |_| {});
                }
            }
        });
        if !maximized {
            // Only the user dragging its edge changes the share: one the panel's limits force
            // on a short window would otherwise be kept when the window grows again.
            let dragged = ui.ctx().is_being_dragged(panel_id.with("__resize"));
            let share = shown.response.rect.height() / avail.max(1.0);
            if dragged && share.is_finite() {
                ui.data_mut(|d| d.insert_persisted(ratio_id, share));
            }
            ui.data_mut(|d| d.insert_temp(last_id, avail));
        } else {
            ui.data_mut(|d| d.remove::<f32>(last_id));
        }
        if toggle_max {
            self.dock_max = !self.dock_max;
        }
        if open_tab {
            self.dock_open_tab = true;
        }
        if header_prev {
            let moved = self.docked_view().is_some_and(|v| v.prev_diff(false));
            if !moved {
                self.step_file(false, cfg);
            }
        }
        if header_next {
            let moved = self.docked_view().is_some_and(|v| v.next_diff(false));
            if !moved {
                self.step_file(true, cfg);
            }
        }
        if retry {
            if let Some((i, _)) = self.dock {
                let since = Instant::now().checked_sub(DOCK_DELAY);
                self.dock = Some((i, Dock::Waiting(since.unwrap_or_else(Instant::now))));
            }
        }
        if skip && self.dock_conflicts {
            self.step_conflict_file(self.dock_forward, cfg);
        } else if skip {
            self.step_file(self.dock_forward, cfg);
        }
        if let Some(forward) = step {
            self.step_file(forward, cfg);
        }
        if let Some(forward) = conflict_step {
            self.step_conflict_file(forward, cfg);
        }
    }

    pub fn copy_selected(&mut self, to_right: bool, cfg: &Config) {
        let n = self.n();
        let (from, to) = if to_right { (0, 1) } else { (n - 1, n - 2) };
        self.request_op_copy(from, to, cfg);
    }

    /// Patch of all differing/unique text files, and those left out of it.
    pub fn make_patch(&self, style: PatchStyle, context: usize) -> patch::FolderPatch {
        if self.n() != 2 {
            return patch::FolderPatch::default();
        }
        patch::folder_patch(
            &self.roots,
            &self.display_roots,
            &self.items,
            &self.dopts,
            style,
            context,
        )
    }

    pub fn report(&self, format: ReportFormat, cfg: &Config) -> String {
        let list = self.flat_list(cfg);
        let items: Vec<&DirItem> = list.iter().map(|&i| &self.items[i]).collect();
        let text = if format == ReportFormat::Html {
            let display: Vec<PathBuf> = self.display_roots.iter().map(PathBuf::from).collect();
            report::folder_html(
                &items,
                &self.roots,
                &display,
                None,
                self.used_rules(),
                &self.report_info(cfg),
            )
        } else {
            report::generate_with_statistics(
                &items,
                &self.report_roots(cfg),
                format,
                self.used_rules(),
                &self.report_redact(cfg),
                cfg.folder_columns
                    .changes
                    .then_some(self.statistics_method()),
            )
        };
        self.report_notes(text, format, cfg)
    }

    /// The names reports give the compared folders.
    fn report_roots(&self, cfg: &Config) -> Vec<PathBuf> {
        let display: Vec<PathBuf> = self.display_roots.iter().map(PathBuf::from).collect();
        report::shown_roots(&display, cfg.report_hide_paths)
    }

    /// How a report of the listed items was made: the method, the filter, and which items the
    /// list shows when not all of them.
    fn report_info(&self, cfg: &Config) -> report::FolderReportInfo {
        let n = self.n();
        let unique_slot = |s: usize| if n == 2 && s == 1 { 2 } else { s };
        let mut kinds = Vec::new();
        if cfg.show_different {
            kinds.push(tr("view.different").to_string());
        }
        for s in 0..n {
            if cfg.show_unique[unique_slot(s)] {
                kinds.push(trf("stats.only_in", &[("side", side_name(s, n).into())]));
            }
        }
        if cfg.show_identical {
            kinds.push(tr("view.identical").to_string());
        }
        let mut scope = Vec::new();
        if kinds.len() < n + 2 {
            scope.push(trf("report.scope_shown", &[("kinds", kinds.join(", "))]));
        }
        let query = self.search.trim();
        if !query.is_empty() {
            scope.push(trf("report.scope_search", &[("q", query.to_string())]));
        }
        if cfg.folder_columns.changes && cfg.folder_columns.change_filter != ChangeFilter::All {
            scope.push(label_value(
                tr("folder.stats_filter"),
                &cfg.folder_columns.change_filter.label(),
            ));
        }
        report::FolderReportInfo {
            change_statistics: cfg.folder_columns.changes,
            reuse_statistics: self.can_reuse_statistics(),
            method: Some(self.statistics_method()),
            filter: self.filter_spec.clone(),
            scope: (!scope.is_empty()).then(|| scope.join(" · ")),
            hide_paths: cfg.report_hide_paths,
            detail: cfg.report_detail,
        }
    }

    /// Writes the HTML report of the listed items followed by the differences of every changed
    /// text file; it reads every changed file, so it can run on another thread.
    pub fn report_with_diffs_job(&self, cfg: &Config) -> impl FnOnce() -> String + Send + 'static {
        let items: Vec<DirItem> = self
            .flat_list(cfg)
            .into_iter()
            .map(|i| self.items[i].clone())
            .collect();
        let display: Vec<PathBuf> = self.display_roots.iter().map(PathBuf::from).collect();
        let (roots, dopts) = (self.roots.clone(), self.dopts.clone());
        let rules = self.used_rules().to_string();
        let info = self.report_info(cfg);
        let notes = self.report_review_notes(cfg);
        let temps = self.temps.clone();
        move || {
            let _keep_alive = temps;
            let refs: Vec<&DirItem> = items.iter().collect();
            crate::core::review::annotate_report(
                report::folder_html_with_diffs(&refs, &roots, &display, &dopts, &rules, &info),
                ReportFormat::Html,
                &notes,
            )
        }
    }

    /// Makes the PDF report of the listed items with the differences of every changed text
    /// file, review notes and the review summary; it reads
    /// every changed file, so it runs on another thread.
    pub fn pdf_job(
        &self,
        cfg: &Config,
        pdf: crate::core::pdf_report::PdfOptions,
        lang: String,
    ) -> impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static {
        use crate::core::pdf_report::Section;
        let items: Vec<DirItem> = self
            .flat_list(cfg)
            .into_iter()
            .map(|i| self.items[i].clone())
            .collect();
        let display: Vec<PathBuf> = self.display_roots.iter().map(PathBuf::from).collect();
        let (roots, dopts) = (self.roots.clone(), self.dopts.clone());
        let rules = self.used_rules().to_string();
        let info = self.report_info(cfg);
        let notes = self.report_review_notes(cfg);
        let review_summary = self.report_review_summary(cfg, items.iter());
        let mut sections = Vec::new();
        if !notes.is_empty() {
            sections.push(Section {
                title: crate::i18n::tr("review.notes").to_string(),
                lines: notes
                    .iter()
                    .map(|(path, note)| format!("{path}: {note}"))
                    .collect(),
                mono: false,
            });
        }
        if let Some(summary) = review_summary {
            let json = serde_json::to_string_pretty(&summary).unwrap_or_default();
            sections.push(Section {
                title: tr("workspace.title").into(),
                lines: json.lines().map(str::to_owned).collect(),
                mono: true,
            });
        }
        let temps = self.temps.clone();
        move || {
            let _keep_alive = temps;
            let refs: Vec<&DirItem> = items.iter().collect();
            let fonts = crate::ui::fonts::document_fonts(&lang);
            crate::core::pdf_report::folder_pdf(
                &refs,
                &roots,
                &display,
                Some(&dopts),
                &rules,
                &info,
                &sections,
                &fonts,
                &pdf,
            )
        }
    }

    /// Makes the HTML slideshow of the listed items: a slide for each difference of every
    /// changed text file. It reads every changed file, so it can run on another thread.
    pub fn slideshow_job(&self, cfg: &Config) -> impl FnOnce() -> String + Send + 'static {
        let items: Vec<DirItem> = self
            .flat_list(cfg)
            .into_iter()
            .map(|i| self.items[i].clone())
            .collect();
        let display: Vec<PathBuf> = self.display_roots.iter().map(PathBuf::from).collect();
        let (roots, dopts) = (self.roots.clone(), self.dopts.clone());
        let rules = self.used_rules().to_string();
        let info = self.report_info(cfg);
        let notes = self.report_review_notes(cfg);
        let temps = self.temps.clone();
        move || {
            let _keep_alive = temps;
            let refs: Vec<&DirItem> = items.iter().collect();
            crate::core::review::annotate_report(
                report::folder_slideshow(&refs, &roots, &display, &dopts, &rules, &info),
                ReportFormat::Html,
                &notes,
            )
        }
    }

    /// What the tab of all the differences shows: the changed files listed, in display order.
    pub fn diffs_source(&self, cfg: &Config) -> crate::ui::diffs_view::Source {
        crate::ui::diffs_view::Source {
            roots: self.roots.clone(),
            display_roots: self.display_roots.clone(),
            read_only: self.read_only.clone(),
            dopts: self.dopts.clone(),
            reuse_statistics: self
                .can_reuse_statistics()
                .then(|| self.statistics_method()),
            snapshot_options: self.snapshot_options.as_deref().cloned(),
            rules: self.rules.clone(),
            title: self.title(),
            items: self
                .display_order(cfg, true)
                .into_iter()
                .map(|i| self.items[i].clone())
                .collect(),
            stopped: self.stopped,
            temps: self.temps.clone(),
        }
    }

    pub(crate) fn accept_reused_statistics(&mut self, roots: &[PathBuf], items: Vec<DirItem>) {
        if !self.can_reuse_statistics() || self.roots != roots {
            return;
        }
        let basis = self.statistics_basis();
        let mut by_path: HashMap<_, _> = items
            .iter()
            .map(|it| ((&*it.rel_dir, it.name.as_str()), it))
            .collect();
        let mut updated = false;
        let snapshots: Vec<_> = self
            .items
            .iter()
            .map(|it| by_path.remove(&(&*it.rel_dir, it.name.as_str())))
            .collect();
        for (i, (item, snapshot)) in self.items.iter_mut().zip(snapshots).enumerate() {
            let Some(snapshot) = snapshot else {
                continue;
            };
            if item.change_stats.is_some() {
                continue;
            }
            // Measured under this listing's method and options, from the sides it lists.
            let Some(measured) = snapshot
                .change_stats
                .as_ref()
                .filter(|m| item.status == snapshot.status && m.holds_for(item, basis))
            else {
                continue;
            };
            let paths: Vec<_> = roots.iter().map(|root| item.path(root)).collect();
            if folder::statistics_fresh(&paths, item) {
                item.change_stats = Some(measured.clone());
                if let Some(failure) = self.statistics_failures.get_mut(i) {
                    *failure = None;
                }
                updated = true;
            }
        }
        if updated {
            self.view_key = None;
        }
    }

    pub fn outcome(&self) -> Outcome {
        if self.running.is_some() || self.file_job.is_some() {
            return Outcome::Busy;
        }
        let (_, diff, uniq, err) = folder::status_counts(&self.items);
        if err > 0 || self.failed {
            Outcome::Error
        } else if diff + uniq > 0 {
            Outcome::Different
        } else {
            Outcome::Identical
        }
    }

    /// Background statistics work, for the status bar: running or paused by the user.
    fn statistics_state(&self) -> Option<String> {
        if !self.collect_statistics {
            return None;
        }
        if self.statistics_job.as_ref().is_some_and(|job| !job.manual) {
            Some(tr("folder.stats_calculating").into())
        } else if self.statistics_paused
            && self.statistics_policy != StatisticsPolicy::Manual
            && self.running.is_none()
            && !self.stopped
        {
            Some(tr("folder.stats_paused").into())
        } else {
            None
        }
    }

    pub fn status_line(&self) -> String {
        if let Some(r) = &self.running {
            return format!(
                "{} {}/{}",
                tr("msg.comparing"),
                r.progress.done.load(Ordering::Relaxed),
                r.progress.total.load(Ordering::Relaxed)
            );
        }
        let (same, diff, uniq, err) = folder::status_counts(&self.items);
        let mut s = trf(
            "msg.folder_summary",
            &[
                ("same", same.to_string()),
                ("diff", diff.to_string()),
                ("unique", uniq.to_string()),
                ("err", err.to_string()),
            ],
        );
        if let Some(e) = self.elapsed {
            s.push_str(&format!("  |  {:.2}s", e.as_secs_f32()));
        }
        if self.selected.len() > 1 {
            s.push_str(&format!(
                "  |  {} {}",
                self.selected.len(),
                tr("label.selected")
            ));
        }
        if !self.status.is_empty() {
            s.push_str("  |  ");
            s.push_str(&self.status);
        }
        if let Some(state) = self.statistics_state() {
            s.push_str("  |  ");
            s.push_str(&state);
        }
        s
    }

    /// The status line for the status bar: the chips above the list show the counts.
    pub fn status_detail(&self) -> String {
        if self.running.is_some() {
            return match &self.nav_text {
                Some(nav) => format!("{nav}  |  {}", self.status_line()),
                None => self.status_line(),
            };
        }
        let mut parts: Vec<String> = self.nav_text.iter().cloned().collect();
        if let Some(text) = self.cursor_stats.as_ref().and_then(|known| known.1.clone()) {
            parts.push(text);
        }
        if let Some(e) = self.elapsed {
            let secs = format!("{:.2}", e.as_secs_f32());
            parts.push(trf("folder.compared_in", &[("s", secs)]));
        }
        if self.selected.len() > 1 {
            parts.push(format!("{} {}", self.selected.len(), tr("label.selected")));
        }
        if !self.status.is_empty() {
            parts.push(self.status.clone());
        }
        if let Some(state) = self.statistics_state() {
            parts.push(state);
        }
        if parts.is_empty() {
            return self.status_line();
        }
        parts.join("  |  ")
    }

    pub fn expand_all(&mut self, expand: bool) {
        if expand {
            self.expanded = self
                .items
                .iter()
                .filter(|i| i.is_dir)
                .map(|i| i.rel_path())
                .collect();
        } else {
            self.expanded.clear();
        }
        self.view_key = None;
        self.list_gen += 1;
    }

    /// Expanded folder relative paths, sorted.
    pub fn expanded_paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self.expanded.iter().cloned().collect();
        paths.sort();
        paths
    }

    /// Restores which folders were expanded; applied once the item list is ready.
    pub fn restore_expanded_paths(&mut self, paths: &[String]) {
        self.pending_expanded_paths = Some(paths.to_vec());
        self.apply_pending_expanded_paths();
    }

    fn apply_pending_expanded_paths(&mut self) {
        let Some(paths) = self.pending_expanded_paths.take() else {
            return;
        };
        if self.items.is_empty() && self.running.is_some() {
            // Still scanning: try again when the list arrives.
            self.pending_expanded_paths = Some(paths);
            return;
        }
        let known: HashSet<String> = self
            .items
            .iter()
            .filter(|i| i.is_dir)
            .map(|i| i.rel_path())
            .collect();
        self.expanded = paths
            .iter()
            .filter(|p| known.contains(p.as_str()))
            .cloned()
            .collect();
        self.view_key = None;
        self.list_gen += 1;
    }

    /// Queues a dock share to apply on the next draw (session recovery).
    pub fn set_dock_ratio(&mut self, ratio: f32) {
        let ratio = ratio.clamp(0.1, 0.95);
        self.dock_ratio = ratio;
        self.pending_dock_ratio = Some(ratio);
    }

    // ---------- UI ----------

    pub fn focus_search(&mut self) {
        self.focus_search = true;
    }

    fn header_bar(
        &mut self,
        ui: &mut Ui,
        cfg: &Config,
        named: &[FltFilter],
    ) -> (bool, Option<FolderAction>) {
        if let Some(options) = &self.snapshot_options {
            let copy = crate::ui::compare_profile::chip_copy_with_rules(
                options,
                true,
                Some(self.used_rules()),
            );
            widgets::toolbar(ui, |ui| {
                let dense = FontId::proportional(theme::size::dense());
                ui.label(egui::RichText::new(tr("review.snapshot")).font(dense.clone()));
                ui.label(
                    egui::RichText::new(format!("{}: {}", tr("label.filter"), self.filter_spec))
                        .font(dense),
                );
                let _ = widgets::chip_button_named(
                    ui,
                    Icon::Lock,
                    tr("compare.profile_frozen"),
                    &copy.summary,
                    true,
                    widgets::ChipOpts {
                        a11y: Some(&copy.a11y),
                        openable: false,
                        filled: true,
                        quiet: copy.quiet,
                        value_max: None,
                    },
                )
                .on_hover_text(&copy.tip);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    widgets::drawer_toggle(ui, &mut self.drawer_open);
                });
            });
            ui.horizontal_wrapped(|ui| {
                for label in &self.display_roots {
                    ui.label(label);
                }
            });
            return (false, None);
        }
        let mut refresh = false;
        let mut action = None;
        let mut new_filter: Option<String> = None;
        let mut new_options: Option<(folder::CompareMethod, bool)> = None;
        let mut new_rules: Option<String> = None;
        let n = self.n();
        let sel = !self.selected.is_empty();
        widgets::toolbar(ui, |ui| {
            let key = widgets::with_key;
            // Icons and shorter chips once the full toolbar, as last measured, does not fit:
            // long filter or rule names and longer translations need more room.
            // Measured again whenever the labels change, shorter or longer.
            let start_x = ui.cursor().min.x;
            let need_id = self.id.with("toolbar_width");
            let profile = crate::ui::compare_profile::chip_copy_with_rules(
                &self.dopts,
                false,
                Some(self.used_rules()),
            );
            let labels = egui::Id::unique((
                &self.filter_spec,
                &self.rules,
                self.fopts.method.key(),
                crate::i18n::current_language(),
                cfg.tree_mode,
                theme::look().compact,
                // Its buttons and their icons grow with the interface font.
                (theme::ui_scale() * 100.0).round() as u32,
                // The compare-options chip grows and shrinks with its summary.
                &profile.summary,
            ));
            let measured = |ui: &Ui, id: egui::Id| {
                ui.data(|d| d.get_temp::<(egui::Id, f32)>(id))
                    .filter(|&(l, _)| l == labels)
                    .map_or(0.0, |(_, w)| w)
            };
            let need = measured(ui, need_id);
            let compact = ui.available_width() < need.max(1180.0);
            // The chips at the right end, as last measured, are left room: the groups that
            // would reach them go in the More menu. Where even that leaves too little, the
            // chips take a row of their own.
            // Where even the compact chips leave no room for the More button, their values are
            // cut shorter and the search field narrows: decided from the chips' width as they
            // are otherwise, so the choice does not swing from frame to frame.
            let loose_id = self.id.with(("toolbar_right_width", compact, false));
            let more = widgets::icon_button_size(ui).x + 8.0;
            let tight = compact && ui.available_width() < more + measured(ui, loose_id) + 16.0;
            let right_id = self.id.with(("toolbar_right_width", compact, tight));
            let chip_opts = widgets::ChipOpts {
                value_max: tight.then_some(64.0),
                ..Default::default()
            };
            let wrap = !widgets::toolbar_reserve(ui, measured(ui, right_id) + 16.0) && compact;
            let labelled = |ui: &mut Ui, icon: Icon, label: &str| {
                if compact {
                    widgets::icon_button(ui, icon, label)
                } else {
                    widgets::ghost_icon_button(ui, icon, label)
                }
            };
            // In outlined groups, as the file views' toolbars are; no captions, as this
            // toolbar measures its own width to fall back to icons.
            widgets::tool_group(ui, None, |ui| {
                if widgets::ghost_icon_button(ui, Icon::Refresh, tr("cmd.refresh"))
                    .on_hover_text("F5")
                    .clicked()
                {
                    refresh = true;
                }
                if cfg.tree_mode {
                    if widgets::icon_button(ui, Icon::ExpandAll, tr("cmd.expand_all")).clicked() {
                        self.expand_all(true);
                    }
                    if widgets::icon_button(ui, Icon::CollapseAll, tr("cmd.collapse_all")).clicked()
                    {
                        self.expand_all(false);
                    }
                }
                let mut pane = cfg.folder_file_pane;
                let tip = Cmd::ToggleFilePane.tip();
                if widgets::toggle_icon_button(ui, &mut pane, Some(Icon::BottomPane), "", &tip)
                    .clicked()
                {
                    action = Some(FolderAction::FilePane(pane));
                }
            });
            widgets::tool_group(ui, None, |ui| {
                if n == 2 {
                    if widgets::icon_button_enabled(
                        ui,
                        sel && self.writable(1),
                        Icon::CopyRight,
                        &Cmd::CopyRight.tip(),
                    )
                    .clicked()
                    {
                        self.request_op_copy(0, 1, cfg);
                    }
                    if widgets::icon_button_enabled(
                        ui,
                        sel && self.writable(0),
                        Icon::CopyLeft,
                        &Cmd::CopyLeft.tip(),
                    )
                    .clicked()
                    {
                        self.request_op_copy(1, 0, cfg);
                    }
                    let idle = self.running.is_none() && self.file_job.is_none();
                    if ui
                        .add_enabled_ui(idle, |ui| {
                            labelled(ui, Icon::Sync, tr("cmd.sync_folders"))
                                .on_hover_text(tr("folder_sync.tip"))
                        })
                        .inner
                        .clicked()
                    {
                        self.request_sync();
                    }
                } else {
                    let sel = sel && self.writable(1);
                    if widgets::icon_button_enabled(
                        ui,
                        sel,
                        Icon::CopyRight,
                        tr("cmd.copy_from_left"),
                    )
                    .clicked()
                    {
                        self.request_op_copy(0, 1, cfg);
                    }
                    if widgets::icon_button_enabled(
                        ui,
                        sel,
                        Icon::CopyLeft,
                        tr("cmd.copy_from_right"),
                    )
                    .clicked()
                    {
                        self.request_op_copy(2, 1, cfg);
                    }
                    if widgets::icon_button_enabled(
                        ui,
                        self.running.is_none() && self.merge_job.is_none() && self.writable(1),
                        Icon::Bolt,
                        tr("cmd.folder_merge"),
                    )
                    .clicked()
                    {
                        self.request_merge();
                    }
                }
            });
            widgets::tool_group(ui, None, |ui| {
                if widgets::icon_button(ui, Icon::Check, tr("cmd.select_pattern")).clicked() {
                    self.open_select_pattern();
                }
            });
            widgets::tool_group(ui, None, |ui| {
                let ready = self.running.is_none();
                if ui
                    .add_enabled_ui(ready, |ui| {
                        labelled(ui, Icon::Table, tr("cmd.all_diffs"))
                            .on_hover_text(tr("diffs.tip"))
                            .on_disabled_hover_text(tr("msg.comparing"))
                    })
                    .inner
                    .clicked()
                {
                    action = Some(FolderAction::AllDiffs);
                }
                // From the counts, not the list: working out which are listed is left for the
                // click, as it goes through every item.
                let any = self.total.different > 0;
                let tip = if cfg.open_diff_tabs_limit == 0 {
                    tr("folder.open_diff_tabs_tip").to_owned()
                } else {
                    trf(
                        "folder.open_diff_tabs_tip_limit",
                        &[("n", cfg.open_diff_tabs_limit.to_string())],
                    )
                };
                if ui
                    .add_enabled_ui(ready && any, |ui| {
                        labelled(ui, Icon::OpenTab, tr("folder.open_diff_tabs"))
                            .on_hover_text(tip)
                            .on_disabled_hover_text(if ready {
                                tr("folder.open_diff_tabs_none")
                            } else {
                                tr("msg.comparing")
                            })
                    })
                    .inner
                    .clicked()
                {
                    action = Some(self.diff_tabs_action(cfg).unwrap_or(
                        FolderAction::OpenDiffTabs {
                            files: Vec::new(),
                            more: 0,
                        },
                    ));
                }
                if labelled(ui, Icon::Export, tr("btn.export_html"))
                    .on_hover_text(Cmd::HtmlReport.tip())
                    .clicked()
                {
                    action = Some(FolderAction::HtmlReport);
                }
            });
            let left_end = ui.cursor().min.x + 4.0;
            if wrap {
                ui.end_row();
            }
            let right = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = if tight { 4.0 } else { 6.0 };
                if !wrap {
                    let mut clip = ui.clip_rect();
                    clip.min.x = clip.min.x.max(left_end);
                    ui.set_clip_rect(clip);
                }
                let close = egui::PopupCloseBehavior::CloseOnClickOutside;
                widgets::drawer_toggle(ui, &mut self.drawer_open);

                // As tall as the toolbar's buttons.
                let search = widgets::search_edit_at(
                    ui,
                    &mut self.search,
                    &key(tr("folder.search_hint"), Cmd::Find.key()),
                    if tight {
                        90.0
                    } else if compact {
                        120.0
                    } else {
                        170.0
                    },
                    Some(widgets::icon_button_size(ui).y),
                );
                if std::mem::take(&mut self.focus_search) {
                    search.request_focus();
                    widgets::select_all(ui.ctx(), search.id, &self.search);
                }
                if search.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                    self.search.clear();
                    self.view_key = None;
                    self.list_gen += 1;
                }
                if search.changed() {
                    self.view_key = None;
                    self.list_gen += 1;
                }

                let method_id = self.id.with("method_popup");
                let r = widgets::chip_button_named(
                    ui,
                    Icon::Method,
                    tr("label.method"),
                    tr(self.fopts.method.key()),
                    !compact,
                    chip_opts,
                )
                .on_hover_text(tr("tip.click_change"));
                let frame = widgets::pick_frame(ui);
                let shown = popup_below(&r, method_id, close).frame(frame).show(|ui| {
                    let width = widgets::pick_width(
                        ui,
                        folder::CompareMethod::ALL
                            .iter()
                            .map(|m| tr(m.key()))
                            .chain([tr("label.recursive")]),
                        r.rect.width().max(PICK_MENU_MIN_WIDTH),
                        PICK_MENU_MAX_WIDTH,
                    );
                    widgets::pick_list(ui, width, |ui| {
                        widgets::pick_caption(ui, tr("label.method"));
                        for m in folder::CompareMethod::ALL {
                            let on = self.fopts.method == m;
                            if widgets::pick_row(ui, on, None, tr(m.key()), false).clicked() && !on
                            {
                                new_options = Some((m, self.fopts.recursive));
                            }
                        }
                        widgets::pick_sep(ui);
                        // Apart from the methods: it is on or off with any of them.
                        let recursive = self.fopts.recursive;
                        if widgets::pick_switch(
                            ui,
                            recursive,
                            Some(Icon::Folder),
                            tr("label.recursive"),
                        )
                        .clicked()
                        {
                            new_options = Some((self.fopts.method, !recursive));
                        }
                    })
                });
                widgets::chip_open(ui, &r, shown.is_some());

                let rules_id = self.id.with("rules_popup");
                let shown = if self.rules.is_empty() {
                    tr("rules.none")
                } else {
                    rules::display_name(&self.rules)
                };
                let r = widgets::chip_button_named(
                    ui,
                    Icon::Settings,
                    tr("label.rules"),
                    shown,
                    !compact,
                    chip_opts,
                )
                .on_hover_text(tr("tip.rules"));
                if r.clicked() {
                    self.rule_names = rules::list().into_iter().map(|s| s.name).collect();
                }
                let shown = popup_below(&r, rules_id, close).frame(frame).show(|ui| {
                    let edit = plain_label(tr("cmd.edit_rules"));
                    let width = widgets::pick_width(
                        ui,
                        self.rule_names
                            .iter()
                            .map(String::as_str)
                            .chain([tr("rules.none"), edit.as_str()]),
                        r.rect.width().max(PICK_MENU_MIN_WIDTH),
                        PICK_MENU_MAX_WIDTH,
                    );
                    widgets::pick_list(ui, width, |ui| {
                        widgets::pick_caption(ui, tr("menu.rules"));
                        if widgets::pick_row(
                            ui,
                            self.rules.is_empty(),
                            None,
                            tr("rules.none"),
                            false,
                        )
                        .clicked()
                        {
                            new_rules = Some(String::new());
                        }
                        let refs: Vec<&str> = self.rule_names.iter().map(String::as_str).collect();
                        let picked = rules::chosen(&self.rules, &refs);
                        for name in &self.rule_names {
                            let on = picked == Some(name.as_str());
                            if widgets::pick_row(ui, on, None, name, false).clicked() {
                                new_rules = Some(name.clone());
                            }
                        }
                        widgets::pick_sep(ui);
                        // Not a choice of the list: it opens the editor.
                        if widgets::pick_action(ui, Icon::Settings, tr("cmd.edit_rules")).clicked()
                        {
                            ui.close();
                            action = Some(FolderAction::EditRules);
                        }
                    })
                });
                widgets::chip_open(ui, &r, shown.is_some());

                let filter_id = self.id.with("filter_popup");
                let r = widgets::chip_button_named(
                    ui,
                    Icon::Filter,
                    tr("label.filter"),
                    &self.filter_spec,
                    !compact,
                    chip_opts,
                )
                .on_hover_text(tr("tip.click_change"));
                let opened = r.clicked();
                if opened {
                    self.filter_edit = Some(self.filter_spec.clone());
                }
                let shown = popup_below(&r, filter_id, close).frame(frame).show(|ui| {
                    // As wide as the longest filter listed, with room to type one in whatever
                    // the chip shows of it, and no wider than a menu should be: a filter
                    // longer than that is cut short.
                    let saved = plain_label(tr("menu.filters"));
                    let width = widgets::pick_width(
                        ui,
                        cfg.recent_filters
                            .iter()
                            .map(String::as_str)
                            .chain(named.iter().map(|f| f.name.as_str())),
                        r.rect.width().max(FILTER_MENU_MIN_WIDTH),
                        FILTER_MENU_MAX_WIDTH,
                    );
                    widgets::pick_list(ui, width, |ui| {
                        let edit = self
                            .filter_edit
                            .get_or_insert_with(|| self.filter_spec.clone());
                        // The key that applies what is typed is named at the field's end.
                        let field = ui
                            .add(
                                egui::TextEdit::singleline(edit)
                                    .font(FontId::monospace(theme::size::small()))
                                    .margin(Margin {
                                        left: 8,
                                        right: 48,
                                        top: 5,
                                        bottom: 5,
                                    })
                                    .desired_width(f32::INFINITY),
                            )
                            .accessible_name(tr("label.filter"));
                        ui.painter().text(
                            field.rect.right_center() - vec2(8.0, 0.0),
                            egui::Align2::RIGHT_CENTER,
                            widgets::key_text("Enter"),
                            FontId::proportional(theme::size::caption()),
                            widgets::pal(ui).text_dim,
                        );
                        if opened {
                            field.request_focus();
                        }
                        if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            new_filter = Some(edit.clone());
                        }
                        ui.add_space(f32::from(theme::space::XS));
                        if !cfg.recent_filters.is_empty() {
                            widgets::pick_caption(ui, tr("label.recent"));
                        }
                        for f in &cfg.recent_filters {
                            let on = *f == self.filter_spec;
                            if widgets::pick_row(ui, on, Some(Icon::Clock), f, true).clicked() {
                                new_filter = Some(f.clone());
                            }
                        }
                        // The filters kept as files, by their names.
                        if !named.is_empty() {
                            if !cfg.recent_filters.is_empty() {
                                widgets::pick_sep(ui);
                            }
                            widgets::pick_caption(ui, &saved);
                        }
                        for f in named {
                            let full = format!("{}{}", crate::core::filter::FLT_PREFIX, f.name);
                            let on = full == self.filter_spec;
                            if widgets::pick_row(ui, on, Some(Icon::Filter), &f.name, false)
                                .clicked()
                            {
                                new_filter = Some(full);
                            }
                        }
                    })
                });
                widgets::chip_open(ui, &r, shown.is_some());

                // Filled standalone chip (folder toolbar has no tool_group outline).
                let chip = widgets::chip_button_named(
                    ui,
                    Icon::Compare,
                    tr("compare.profile"),
                    &profile.summary,
                    !compact,
                    widgets::ChipOpts {
                        a11y: Some(&profile.a11y),
                        openable: true,
                        filled: true,
                        quiet: profile.quiet,
                        value_max: chip_opts.value_max,
                    },
                );
                let popup = egui::Popup::from_toggle_button_response(&chip)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .frame(widgets::pick_frame(ui));
                if !popup.is_open() {
                    chip.clone().on_hover_text(&profile.tip);
                }
                let shown = popup.show(|ui| {
                    let mut draft = self.dopts.clone();
                    let outcome = crate::ui::compare_profile::menu(ui, &mut draft);
                    if outcome.changed {
                        crate::ui::compare_profile::apply_profile_fields(&mut self.dopts, &draft);
                        // Prefer pending_diff over the single `action` slot so a later
                        // OptionsChanged / CompareOptions cannot drop the edit.
                        self.pending_diff = Some(draft);
                        self.rescan_for_diff = true;
                    }
                    if outcome.open_full {
                        action = Some(FolderAction::CompareOptions);
                    }
                });
                widgets::chip_open(ui, &chip, shown.is_some());
            });
            let store = |id, width: f32| {
                if (measured(ui, id) - width).abs() > 0.5 {
                    ui.data_mut(|d| d.insert_temp(id, (labels, width)));
                    ui.ctx().request_repaint();
                }
            };
            if !wrap {
                store(right_id, right.response.rect.width());
                // The whole toolbar, which says whether icons are needed, when all of it was
                // on the row.
                if !compact && !widgets::toolbar_overflowing() {
                    store(
                        need_id,
                        left_end - start_x + right.response.rect.width() + 16.0,
                    );
                }
            }
        });
        if let Some((method, recursive)) = new_options {
            if method != self.fopts.method {
                egui::Popup::close_all(ui.ctx());
            }
            self.set_method(method);
            self.set_recursive(recursive);
            self.start_compare();
            action = Some(FolderAction::OptionsChanged { method, recursive });
        }
        if let Some(name) = new_rules {
            egui::Popup::close_all(ui.ctx());
            self.rules = name;
            refresh = true;
        }
        if let Some(spec) = new_filter.filter(|s| !s.trim().is_empty()) {
            egui::Popup::close_all(ui.ctx());
            self.filter_edit = None;
            self.filter_spec = spec.clone();
            refresh = true;
            action = Some(FolderAction::FilterChanged(spec));
        }
        let pal = widgets::pal(ui);
        let chip_action = self.status_chips(ui, cfg);
        action = action.or(chip_action);
        if let Some(r) = &self.running {
            let done = r.progress.done.load(Ordering::Relaxed);
            let total = r.progress.total.load(Ordering::Relaxed);
            let mut stop = false;
            egui::Frame::new()
                .inner_margin(Margin::symmetric(theme::space::CONTROL, theme::space::SM))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let frac = if total > 0 {
                            done as f32 / total as f32
                        } else {
                            0.0
                        };
                        let text = if total > 0 {
                            format!("{done} / {total}")
                        } else {
                            format!(
                                "{} {}",
                                tr("msg.scanning"),
                                r.progress
                                    .current
                                    .lock()
                                    .map(|c| c.clone())
                                    .unwrap_or_default()
                            )
                        };
                        ui.label(
                            egui::RichText::new(text)
                                .size(theme::size::small())
                                .color(pal.text_dim),
                        );
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .fill(pal.accent)
                                .desired_height(6.0)
                                .corner_radius(theme::radius::XS)
                                .desired_width(ui.available_width() - 90.0)
                                .animate(total == 0 && !theme::look().reduce_motion),
                        );
                        if widgets::secondary_button(ui, tr("btn.stop")).clicked() {
                            stop = true;
                        }
                    });
                });
            if stop {
                self.stop();
            }
        }
        if let Some(flag) = &self.merge_stop {
            let stopping = flag.load(Ordering::Relaxed);
            let mut stop = false;
            egui::Frame::new()
                .inner_margin(Margin::symmetric(theme::space::CONTROL, theme::space::SM))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(tr("msg.folder_merge_applying"))
                                .size(theme::size::small())
                                .color(pal.text_dim),
                        );
                        ui.add(
                            egui::ProgressBar::new(0.0)
                                .fill(pal.accent)
                                .desired_height(6.0)
                                .corner_radius(theme::radius::XS)
                                .desired_width(ui.available_width() - 90.0)
                                .animate(!theme::look().reduce_motion),
                        );
                        let button = ui.add_enabled_ui(!stopping, |ui| {
                            widgets::secondary_button(ui, tr("btn.stop"))
                        });
                        stop = button.inner.clicked();
                    });
                });
            if stop {
                self.stop();
            }
        }
        // The roots sit right above the list's column headings, as the file headers of a text
        // comparison sit above its text.
        let paths = egui::Frame::new()
            .fill(pal.frame_background)
            .inner_margin(Margin::symmetric(theme::space::CONTROL, theme::space::SM))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.columns(n, |cols| {
                    for (s, col) in cols.iter_mut().enumerate() {
                        col.horizontal(|ui| {
                            widgets::side_chip(ui, s, n);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&self.display_roots[s])
                                        .size(theme::size::dense()),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&self.display_roots[s]);
                        });
                    }
                });
            });
        let rect = paths.response.rect;
        let line = Stroke::new(1.0_f32, pal.border);
        ui.painter().hline(rect.x_range(), rect.top() + 0.5, line);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        // Joined to the column headings: their top line falls on this bottom line.
        ui.add_space(-ui.spacing().item_spacing.y - 1.0);
        (refresh, action)
    }

    /// Chips that show or hide each kind of item, with how many files are of that kind.
    fn status_chips(&self, ui: &mut Ui, cfg: &Config) -> Option<FolderAction> {
        let n = self.n();
        let t = &self.total;
        let unique_slot = |s: usize| if n == 2 && s == 1 { 2 } else { s };
        let mut identical = cfg.show_identical;
        let mut different = cfg.show_different;
        let mut unique = cfg.show_unique;
        let all_on = identical && different && (0..n).all(|s| unique[unique_slot(s)]);
        let mut all = all_on;
        let mut changed = false;
        egui::Frame::new()
            .inner_margin(Margin::symmetric(theme::space::MD, theme::space::XS))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let count = |label: &str, k: usize| (label.to_owned(), k);
                    let files = t.all();
                    // Each kind wears the color of its rows' status dot, shown or hidden alike,
                    // so the chips say what they stand for apart from whether they are on.
                    let pal = widgets::pal(ui);
                    let mut chip = |ui: &mut Ui,
                                    on: &mut bool,
                                    (label, k): (String, usize),
                                    dot: Option<Color32>| {
                        let r = widgets::filter_chip(ui, *on, &label, Some(k), dot);
                        if r.clicked() {
                            *on = !*on;
                            changed = true;
                        }
                        r
                    };
                    chip(ui, &mut all, count(tr("view.all"), files), None);
                    widgets::toolbar_sep(ui);
                    chip(
                        ui,
                        &mut different,
                        count(tr("view.different"), t.different + t.errors),
                        Some(pal.warning),
                    );
                    for s in 0..n {
                        let label = trf("stats.only_in", &[("side", side_name(s, n).into())]);
                        chip(
                            ui,
                            &mut unique[unique_slot(s)],
                            count(&label, t.only[s]),
                            Some(widgets::side_color(ui, s, n)),
                        );
                    }
                    chip(
                        ui,
                        &mut identical,
                        count(tr("view.identical"), t.identical),
                        Some(pal.success),
                    );
                });
            });
        if !changed {
            return None;
        }
        if all != all_on {
            // "All" turns everything on; clicked while everything is on, it keeps only the
            // differences.
            identical = !all_on;
            different = true;
            unique = [true; 3];
        }
        Some(FolderAction::Show {
            identical,
            different,
            unique,
        })
    }

    /// Shown instead of the list when a finished comparison has nothing to list.
    fn empty_state(
        &mut self,
        ui: &mut Ui,
        cfg: &Config,
        named: &[FltFilter],
    ) -> Option<FolderAction> {
        let pal = widgets::pal(ui);
        let hidden = !self.items.is_empty();
        let default_filter = matches!(self.filter_spec.trim(), "" | "*.*" | "*");
        let mut action = None;
        if !self.search.trim().is_empty() {
            let query = self.search.trim().to_string();
            widgets::empty_state(
                ui,
                widgets::StateMark::Icon(Icon::Search),
                &trf("folder.no_match", &[("text", query)]),
                None,
                pal.text,
                |ui| {
                    if widgets::secondary_button(ui, tr("btn.clear_search")).clicked() {
                        self.search.clear();
                        self.view_key = None;
                        self.list_gen += 1;
                    }
                },
            );
            return None;
        }
        let title = if hidden {
            tr("folder.empty_hidden")
        } else {
            tr("folder.empty_none")
        };
        let detail = (!hidden && !default_filter)
            .then(|| format!("{}  {}", tr("label.filter"), self.filter_spec));
        let mut sync = false;
        widgets::empty_state(
            ui,
            widgets::StateMark::Icon(if hidden { Icon::Filter } else { Icon::Folder }),
            title,
            detail.as_deref(),
            pal.text,
            |ui| {
                // One button above the next, so each stays centered whatever its width.
                if hidden {
                    if cfg.folder_columns.changes
                        && cfg.folder_columns.change_filter != ChangeFilter::All
                        && widgets::secondary_button(ui, tr("folder.stats_filter_all")).clicked()
                    {
                        let mut cols = cfg.folder_columns;
                        cols.change_filter = ChangeFilter::All;
                        action = Some(FolderAction::Columns(cols));
                    }
                    if widgets::secondary_button(ui, tr("folder.empty_filters")).clicked() {
                        action = Some(FolderAction::ShowAll);
                    }
                } else if !default_filter
                    && widgets::secondary_button(ui, tr("filters.clear")).clicked()
                {
                    self.filter_spec = "*.*".into();
                    self.refresh(cfg, named);
                    action = Some(FolderAction::FilterChanged(self.filter_spec.clone()));
                }
                if widgets::secondary_button(ui, tr("folder.empty_options")).clicked() {
                    action = Some(FolderAction::FolderOptions);
                }
                if hidden
                    && self.n() == 2
                    && self.running.is_none()
                    && self.file_job.is_none()
                    && widgets::secondary_button(ui, tr("folder.empty_sync")).clicked()
                {
                    sync = true;
                }
            },
        );
        if sync {
            self.request_sync();
        }
        action
    }

    fn review_ui(&mut self, ui: Option<&mut Ui>, cfg: &Config) {
        use crate::core::analysis;
        if self
            .workspace
            .bind_policy(&self.dopts, &self.fopts, &self.filter_spec)
        {
            self.view_key = None;
            self.list_gen += 1;
        }
        if self.running.is_none() {
            if let Some(path) = self.review_resume.take() {
                if let Some(i) = self.items.iter().position(|item| item.rel_path() == path) {
                    self.reveal(i, cfg);
                }
            }
        }
        if self.running.is_none()
            && !self.review_checked
            && !self.workspace.entries.is_empty()
            && self.review_fingerprints.is_none()
        {
            let paths: Vec<_> = self
                .items
                .iter()
                .filter(|i| !i.is_dir)
                .map(|i| i.rel_path())
                .collect();
            let roots = self.roots.clone();
            let opts = self.dopts.clone();
            self.review_fingerprints =
                Some(super::analysis::Task::start(move |cancel, progress| {
                    let mut fingerprints = BTreeMap::new();
                    for path in paths {
                        analysis::check_cancel(cancel)?;
                        let p = crate::core::review_state::prints(&path, &roots, &opts)
                            .unwrap_or_else(|_| crate::core::review_state::Prints::unreadable());
                        fingerprints.insert(path, p);
                        progress.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(fingerprints)
                }));
        }
        if let Some(task) = &mut self.review_fingerprints {
            if let Some(result) = task.poll() {
                match result {
                    Ok(f) => self.workspace.reconcile(&f),
                    Err(e) => {
                        for d in self.workspace.entries.values_mut() {
                            d.stale = true;
                        }
                        self.status = e.to_string();
                    }
                };
                self.review_fingerprints = None;
                self.review_checked = true;
                self.view_key = None;
                self.list_gen += 1;
            }
        }
        let Some(ui) = ui else { return };
        if let Some(task) = &self.review_fingerprints {
            task.status(ui);
        }
        let progress = self.review_progress_ui(ui, cfg);
        ui.add_space(theme::space::SM as f32);
        ui.separator();
        self.review_decision_ui(ui);
        ui.add_space(theme::space::SM as f32);
        ui.separator();
        self.review_next_ui(ui, cfg, progress);
    }

    /// The paths of the files under review.
    fn review_paths(&self) -> impl Iterator<Item = String> + '_ {
        self.items
            .iter()
            .filter(|i| !i.is_dir)
            .map(|i| i.rel_path())
    }

    /// First in the review pane, how far the review has come within the folder filters and search:
    /// how many files were reviewed, how they stand, how many changed since they were decided, and the
    /// filters, one for each of those counts, listing just the files counted. Returns the counts.
    fn review_progress_ui(
        &mut self,
        ui: &mut Ui,
        cfg: &Config,
    ) -> crate::core::review_state::Progress {
        use crate::core::review_state::Standing;
        let progress = self
            .workspace
            .progress(self.review_candidates(cfg).map(|(_, item)| item.rel_path()));
        let pal = widgets::pal(ui);
        ui.label(
            egui::RichText::new(tr("workspace.progress_title"))
                .font(theme::semibold(theme::size::body())),
        );
        ui.label(
            egui::RichText::new(trf(
                "workspace.reviewed_of",
                &[
                    ("done", progress.reviewed().to_string()),
                    ("total", progress.total.to_string()),
                ],
            ))
            .font(theme::semibold(theme::size::body() * 1.5)),
        );
        // The bar: accepted, then needing action, out of every file.
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(bar, 3.0, pal.border);
        if progress.total > 0 {
            let part = |n: usize| bar.width() * n as f32 / progress.total as f32;
            let accepted = part(progress.accepted);
            let needs = part(progress.needs_action);
            let left = egui::Rect::from_min_size(bar.min, egui::vec2(accepted, bar.height()));
            let right = egui::Rect::from_min_size(
                bar.min + egui::vec2(accepted, 0.0),
                egui::vec2(needs, bar.height()),
            );
            painter.rect_filled(left.union(right), 3.0, pal.warning);
            painter.rect_filled(left, 3.0, pal.success);
        }
        ui.label(
            egui::RichText::new(trf(
                "workspace.counts",
                &[
                    ("accepted", progress.accepted.to_string()),
                    ("needs", progress.needs_action.to_string()),
                    ("remaining", progress.remaining.to_string()),
                ],
            ))
            .color(pal.text_dim),
        );
        if progress.changed > 0 {
            ui.colored_label(
                pal.warning,
                trf(
                    "workspace.changed_count",
                    &[("n", progress.changed.to_string())],
                ),
            );
        }
        ui.horizontal_wrapped(|ui| {
            let mut pick = None;
            let all = self.review_filter.is_none();
            if widgets::filter_chip(ui, all, tr("analysis.all"), Some(progress.total), None)
                .clicked()
            {
                pick = Some(None);
            }
            for (filter, key, n) in [
                (
                    ReviewFilter::Standing(Standing::Remaining),
                    "workspace.remaining",
                    progress.remaining,
                ),
                (
                    ReviewFilter::Standing(Standing::Accepted),
                    "workspace.accepted",
                    progress.accepted,
                ),
                (
                    ReviewFilter::Standing(Standing::NeedsAction),
                    "workspace.needs_action",
                    progress.needs_action,
                ),
                (ReviewFilter::Changed, "workspace.changed", progress.changed),
            ] {
                let on = self.review_filter == Some(filter);
                if widgets::filter_chip(ui, on, tr(key), Some(n), None).clicked() {
                    pick = Some(Some(filter));
                }
            }
            if let Some(filter) = pick.filter(|&f| f != self.review_filter) {
                self.review_filter = filter;
                self.view_key = None;
                self.list_gen += 1;
            }
        });
        progress
    }

    /// Second, the decision on the file selected: its state, who decided and why, kept as
    /// typed; and, above them, a warning when the file changed since it was decided.
    fn review_decision_ui(&mut self, ui: &mut Ui) {
        use crate::core::{
            analysis,
            review_state::{Decision, State},
        };
        let selected = self
            .cursor
            .and_then(|v| self.visible.get(v))
            .copied()
            .or_else(|| self.selected.iter().next().copied());
        let Some(i) = selected.filter(|&i| !self.items[i].is_dir) else {
            ui.weak(tr("workspace.select_file"));
            return;
        };
        let path = self.items[i].rel_path();
        self.workspace.current = Some(path.clone());
        ui.label(egui::RichText::new(&path).font(theme::semibold(theme::size::body())));
        let mut decision = self.workspace.decision(&path);
        if decision.stale {
            ui.colored_label(widgets::pal(ui).warning, tr("workspace.stale"));
        }
        if let Some(old) = &decision.renamed_from {
            let key = if decision.ambiguous_rename {
                "workspace.ambiguous_rename"
            } else {
                "workspace.renamed_from"
            };
            ui.label(trf(key, &[("path", old.clone())]));
        }
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            for state in State::ALL {
                // A decision made before the file changed stays shown, under the warning above.
                let on = decision.state == state;
                if widgets::filter_chip(ui, on, tr(state.key()), None, None).clicked() {
                    match crate::core::review_state::prints(&path, &self.roots, &self.dopts) {
                        Ok(prints) => {
                            decision.id = analysis::identity(&(&path, &prints.fingerprint));
                            decision.fingerprint = prints.fingerprint;
                            decision.content = prints.content;
                            decision.state = state;
                            decision.stale = false;
                            decision.ambiguous_rename = false;
                            changed = true;
                        }
                        Err(e) => self.status = e.to_string(),
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            let caption = ui.label(tr("workspace.reviewer")).id;
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut decision.reviewer)
                        .char_limit(64)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(caption)
                .changed();
        });
        changed |= ui
            .add(
                egui::TextEdit::multiline(&mut decision.comment)
                    .hint_text(tr("workspace.comment"))
                    .char_limit(4096)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            )
            .accessible_name(tr("workspace.comment"))
            .changed();
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut decision.rationale)
                    .hint_text(tr("workspace.rationale"))
                    .char_limit(4096)
                    .desired_width(f32::INFINITY),
            )
            .accessible_name(tr("workspace.rationale"))
            .changed();
        if changed {
            self.workspace.entries.insert(path, Decision { ..decision });
            self.view_key = None;
            self.list_gen += 1;
        }
    }

    /// Last, what to do next: go to the next file still to review, the main action; the export
    /// of the summary and new inputs for the review are kept apart, in a menu. The review is
    /// said to be done only when none is left of the files of a comparison that ran to its end,
    /// listing some, and whose earlier decisions have been checked against them; otherwise,
    /// with nothing left, the button is just unavailable.
    fn review_next_ui(
        &mut self,
        ui: &mut Ui,
        cfg: &Config,
        progress: crate::core::review_state::Progress,
    ) {
        use crate::core::{analysis, review_state::Standing};
        let any = progress.remaining > 0;
        let done = !any
            && progress.total > 0
            && self.running.is_none()
            && !self.stopped
            && self.review_fingerprints.is_none()
            && self
                .review_paths()
                .all(|path| self.workspace.standing(&path) != Standing::Remaining);
        ui.horizontal(|ui| {
            let mut next = ui
                .add_enabled_ui(any, |ui| widgets::primary_button(ui, tr("workspace.next")))
                .inner;
            if done {
                next = next.on_disabled_hover_text(tr("workspace.all_reviewed"));
            }
            if next.clicked() {
                if let Some((path, i)) = self.next_to_review(cfg) {
                    self.review_filter = None;
                    self.view_key = None;
                    self.list_gen += 1;
                    if self.reveal(i, cfg) {
                        self.workspace.current = Some(path);
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button(tr("workspace.more"), |ui| {
                    if ui.button(tr("workspace.export")).clicked() {
                        ui.close();
                        let summary = self.workspace.summary(self.review_paths());
                        if let Some(path) = rfd::FileDialog::new()
                            .set_file_name("review-summary.json")
                            .ask_save()
                        {
                            if let Err(e) = analysis::report(&summary, &path, &self.roots) {
                                self.status = e.to_string();
                            }
                        }
                    }
                    if ui.button(tr("workspace.update_inputs")).clicked() {
                        ui.close();
                        self.update_review_inputs();
                    }
                });
            });
        });
        if done {
            ui.weak(tr("workspace.all_reviewed"));
        }
    }

    /// The file still to review that comes next by path after the one the review is on, or
    /// else the first; worked out only when asked for, as it goes through every file.
    fn next_to_review(&self, cfg: &Config) -> Option<(String, usize)> {
        use crate::core::review_state::Standing;
        let current = self.workspace.current.as_deref();
        let remaining = self
            .review_candidates(cfg)
            .map(|(i, item)| (item.rel_path(), i))
            .filter(|(path, _)| self.workspace.standing(path) == Standing::Remaining);
        let mut first: Option<(String, usize)> = None;
        let mut after: Option<(String, usize)> = None;
        for (path, i) in remaining {
            if first.as_ref().is_none_or(|(p, _)| path < *p) {
                first = Some((path.clone(), i));
            }
            if current.is_none_or(|c| path.as_str() > c)
                && after.as_ref().is_none_or(|(p, _)| path < *p)
            {
                after = Some((path, i));
            }
        }
        after.or(first)
    }

    /// Asks for new folders to review, one for each side, and compares them, read-only.
    fn update_review_inputs(&mut self) {
        let mut roots = Vec::new();
        for _ in 0..self.n() {
            if let Some(path) = rfd::FileDialog::new().ask_folder() {
                roots.push(path);
            } else {
                break;
            }
        }
        if roots.len() == self.n() {
            self.display_roots = roots.iter().map(|p| p.display().to_string()).collect();
            self.roots = roots;
            self.read_only = vec![true; self.n()];
            self.start_compare();
        }
    }

    /// The side panels: each keeps its background work going; the one shown in the drawer,
    /// if any, is drawn there.
    fn panels(
        &mut self,
        mut ui: Option<&mut Ui>,
        shown: Option<FolderPanel>,
        cfg: &Config,
    ) -> (
        Option<String>,
        Option<super::baseline_panel::CapturedComparison>,
    ) {
        let mut ui_for = |panel| {
            if shown == Some(panel) {
                ui.take()
            } else {
                None
            }
        };
        self.review_ui(ui_for(FolderPanel::Review), cfg);
        let navigate = self.merge_verification.ui(
            ui_for(FolderPanel::Verification),
            &self.items,
            &self.roots,
            &self.dopts,
            self.running.is_some() || self.file_job.is_some(),
            &self.filter_spec,
        );
        let (entries, dopts) = (&self.workspace.entries, &self.dopts);
        let review = || crate::core::policy::check::Review {
            entries: entries.clone(),
            options: dopts.clone(),
            sha256: None,
        };
        let captured = self.baseline_panel.ui(
            ui_for(FolderPanel::Baselines),
            &self.roots,
            &self.dopts,
            &self.filter_spec,
            Some(&review),
        );
        (navigate, captured)
    }

    fn panel_tabs(&self) -> Vec<(FolderPanel, &'static str)> {
        let mut tabs = vec![(FolderPanel::Review, tr("workspace.title"))];
        if self.n() == 3 && self.snapshot_options.is_none() {
            tabs.push((FolderPanel::Verification, tr("analysis.merge_verification")));
        }
        if self.snapshot_options.is_none() {
            tabs.push((FolderPanel::Baselines, tr("baseline.title")));
        }
        tabs
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        cfg: &Config,
        c: &Colors,
        named: &[FltFilter],
    ) -> Option<FolderAction> {
        self.note_window(ui);
        self.poll_statistics();
        self.pump_statistics(ui.ctx());
        let was_running = self.running.is_some();
        self.poll();
        // Before the header, whose chips show the counts worked out with the list.
        self.update_visible(ui.ctx(), cfg);
        if let Some(i) = self.reveal_next.take().filter(|&i| i < self.items.len()) {
            if !self.reveal(i, cfg) {
                let name = self.items[i].rel_path();
                self.status = trf("outline.hidden", &[("name", name)]);
            }
        }
        self.nav_text = self.nav_label(cfg);
        self.update_cursor_statistics(cfg);
        widgets::remember_open(
            ui,
            "folder_drawer",
            &mut self.drawer_open,
            &mut self.drawer_seen,
        );
        let (refresh, header_action) = self.header_bar(ui, cfg, named);
        // Only an explicit request shows its progress here. Small automatic batches of the
        // visible rows say so in the status bar, so the list does not jump as they start.
        if let Some((done, total)) = self.statistics_request_progress() {
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.label(trf(
                    "folder.stats_progress",
                    &[("done", done.to_string()), ("total", total.to_string())],
                ));
                if widgets::secondary_button(ui, tr("btn.cancel")).clicked() {
                    cancel = true;
                }
            });
            if cancel {
                self.cancel_statistics_request();
            }
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        // Another filter chosen than the one the server's side was fetched with: what that one
        // left out is still not shown, and this says why.
        if let Some(spec) = self
            .fetched_spec
            .as_ref()
            .filter(|s| **s != self.filter_spec)
        {
            let text = trf("folder.fetched_filter", &[("filter", spec.clone())]);
            widgets::info_bar(ui, widgets::Icon::Filter, &text, widgets::pal(ui).accent);
        }
        // Subfolders asked for, which the server's side does not have.
        if !self.shallow_sides.is_empty() && self.fopts.recursive {
            let option = ("option", tr("label.recursive").to_string());
            let text = trf("folder.fetched_shallow", &[option]);
            widgets::info_bar(ui, widgets::Icon::Folder, &text, widgets::pal(ui).accent);
        }
        if refresh {
            self.refresh(cfg, named);
        }
        let (mut navigate, captured) = if self.drawer_open {
            let tabs = self.panel_tabs();
            let mut tab = self.drawer_tab;
            let mut out = (None, None);
            if widgets::drawer(
                ui,
                self.id.with("drawer"),
                "folder_drawer",
                &mut tab,
                &tabs,
                |ui, tab| {
                    out = self.panels(Some(ui), Some(tab), cfg);
                },
            ) {
                // Overlay drawer: click the dimmed compare to close and restore full width.
                self.drawer_open = false;
            }
            self.drawer_tab = tab;
            out
        } else {
            self.panels(None, None, cfg)
        };
        if let Some(path) = self
            .baseline_panel
            .review_request
            .take()
            .filter(|path| self.items.iter().any(|item| item.rel_path() == *path))
        {
            // Reviewing from baselines: open the review panel beside (or over) the list.
            self.drawer_open = true;
            self.drawer_tab = FolderPanel::Review;
            self.workspace.current = Some(path.clone());
            navigate = Some(path);
        }
        if let Some(path) = navigate {
            if let Some(i) = self.items.iter().position(|item| item.rel_path() == path) {
                self.reveal(i, cfg);
            }
        }

        let captured_action = captured.map(|comparison| FolderAction::OpenCaptured { comparison });
        if was_running {
            // Also repaints once after finishing, as the status bar was drawn before this poll.
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        // Restore selection / dock after a compare-options rescan finished this frame.
        if self.running.is_none() {
            if let Some(restore) = self.rescan_restore.take() {
                self.apply_rescan_restore(restore, cfg);
            }
        }
        self.update_visible(ui.ctx(), cfg);
        // Chip edits can empty the list (identical rows hidden). Rescan before the empty
        // return so toggling options back can recover; dock may also set the flag below.
        if std::mem::take(&mut self.rescan_for_diff) {
            self.begin_diff_rescan();
            self.update_visible(ui.ctx(), cfg);
        }
        if self.running.is_none() && self.visible.is_empty() {
            self.list_hovered = false;
            if cfg.folder_columns.changes
                && cfg.folder_columns.statistics_policy != StatisticsPolicy::Manual
            {
                self.start_filtered_statistics(cfg.folder_columns.change_filter, ui.ctx());
            }
            self.finish_pending_goto(cfg);
            self.select_pattern_dialog(ui, cfg);
            self.goto_location_dialog(ui, cfg);
            return captured_action
                .or(header_action)
                .or_else(|| {
                    (!self.pending_actions.is_empty()).then(|| self.pending_actions.remove(0))
                })
                .or_else(|| {
                    std::mem::take(&mut self.open_compare_options)
                        .then_some(FolderAction::CompareOptions)
                })
                .or_else(|| self.pending_diff.take().map(FolderAction::DiffOptions))
                .or_else(|| self.empty_state(ui, cfg, named));
        }
        // Reveal after ShowAll before the dock runs, and keep a hunk land across a deferred
        // FilePane enable (the pane-off path would otherwise wipe dock_land first).
        self.finish_pending_goto(cfg);
        let pane_pending = self
            .pending_actions
            .iter()
            .any(|a| matches!(a, FolderAction::FilePane(true)));
        if cfg.folder_file_pane {
            self.dock_ui(ui, cfg, c);
        } else {
            self.dock = None;
            if !pane_pending {
                self.dock_land = None;
            }
            self.dock_max = false;
        }
        // Dock chip edits land after the early rescan above.
        if std::mem::take(&mut self.rescan_for_diff) {
            self.begin_diff_rescan();
        }

        let mut result: Option<FolderAction> = captured_action
            .or(header_action)
            .or_else(|| (!self.pending_actions.is_empty()).then(|| self.pending_actions.remove(0)))
            .or_else(|| self.rule_request.take().map(FolderAction::AddRule))
            .or_else(|| self.columns_request.take().map(FolderAction::Columns))
            .or_else(|| {
                // The docked file in a tab of its own, as Enter opens it.
                let asked = std::mem::take(&mut self.dock_open_tab);
                let i = self.dock.as_ref().map(|(i, _)| *i)?;
                asked.then(|| self.open_action(i, None)).flatten()
            })
            .or_else(|| self.layout_choice.take().map(FolderAction::Layout))
            .or_else(|| self.moved_choice.take().map(FolderAction::BinaryMoved))
            .or_else(|| self.image_prefs.take().map(FolderAction::ImagePrefs))
            .or_else(|| {
                self.file_report
                    .take()
                    .map(|(name, job)| FolderAction::ExportFileReport { name, job })
            })
            .or_else(|| {
                std::mem::take(&mut self.open_compare_options)
                    .then_some(FolderAction::CompareOptions)
            })
            .or_else(|| self.pending_diff.take().map(FolderAction::DiffOptions));
        let mut toggle: Option<usize> = None;
        let mut click: Option<(usize, Modifiers)> = None;
        let mut double: Option<usize> = None;
        let mut menu: Option<MenuCmd> = None;
        let mut new_sort: Option<Col> = None;
        let mut new_cols: Option<crate::config::FolderColumns> = None;

        // keyboard navigation
        let row_h =
            theme::density::folder_row().max(ui.text_style_height(&egui::TextStyle::Body) + 4.0);
        if !widgets::typing(ui.ctx())
            && !widgets::modal_open(ui.ctx())
            && self.confirm.is_none()
            && self.merge_plan.is_none()
            && self.select_pattern.is_none()
            && self.goto_location.is_none()
            && !self.visible.is_empty()
        {
            let last = self.visible.len() - 1;
            let cur = self.cursor.or(self.anchor).unwrap_or(0).min(last);
            let page = ((ui.available_height() / row_h) as usize)
                .saturating_sub(2)
                .max(1);
            let mut target = None;
            let mut extend = false;
            let mut select_all = false;
            let mut peek = false;
            ui.input_mut(|i| {
                extend = i.modifiers.shift;
                peek = i.consume_key(Modifiers::NONE, Key::Space);
                if self.peek && i.consume_key(Modifiers::NONE, Key::Escape) {
                    self.peek = false;
                }
                for (key, to) in [
                    (Key::ArrowDown, (cur + 1).min(last)),
                    (Key::ArrowUp, cur.saturating_sub(1)),
                    (Key::PageDown, (cur + page).min(last)),
                    (Key::PageUp, cur.saturating_sub(page)),
                    (Key::Home, 0),
                    (Key::End, last),
                ] {
                    // Matches with or without Shift; Shift extends the selection.
                    if i.consume_key(Modifiers::NONE, key) {
                        target = Some(to);
                    }
                }
                if i.consume_key(Modifiers::COMMAND, Key::A) {
                    select_all = true;
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) && self.anchor.is_some() {
                    double = Some(self.visible[cur]);
                }
                if cfg.tree_mode && i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                    let it = &self.items[self.visible[cur]];
                    if it.is_dir && !self.expanded.contains(&it.rel_path()) {
                        toggle = Some(self.visible[cur]);
                    }
                }
                if cfg.tree_mode && i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                    let it = &self.items[self.visible[cur]];
                    if it.is_dir && self.expanded.contains(&it.rel_path()) {
                        toggle = Some(self.visible[cur]);
                    }
                }
            });
            if let Some(t) = target {
                match self.anchor.filter(|_| extend) {
                    Some(a) => {
                        let a = a.min(last);
                        let (lo, hi) = if a < t { (a, t) } else { (t, a) };
                        self.selected = self.visible[lo..=hi].iter().copied().collect();
                    }
                    None => {
                        self.selected.clear();
                        self.selected.insert(self.visible[t]);
                        self.anchor = Some(t);
                    }
                }
                self.cursor = Some(t);
                self.scroll_to = Some(t);
            }
            if select_all {
                self.selected = self.visible.iter().copied().collect();
            }
            if peek {
                self.peek = !self.peek;
                if self.peek && self.cursor.or(self.anchor).is_none() {
                    self.selected = BTreeSet::from([self.visible[cur]]);
                    self.anchor = Some(cur);
                    self.cursor = Some(cur);
                }
            }
        }

        let n = self.n();
        let pal = widgets::pal(ui);
        let side_cols: Vec<Color32> = (0..n).map(|s| widgets::side_color(ui, s, n)).collect();
        let status_color = |it: &DirItem| -> Color32 {
            match it.status {
                CmpStatus::Identical => pal.success,
                CmpStatus::Different => pal.warning,
                CmpStatus::Error => pal.danger,
                CmpStatus::NotCompared | CmpStatus::Pending => pal.text_dim,
                CmpStatus::Unique => {
                    let present: Vec<usize> = (0..n).filter(|&s| it.exists[s]).collect();
                    if present.len() == 1 {
                        side_cols[present[0]]
                    } else {
                        pal.warning
                    }
                }
            }
        };
        let list_rect = ui.available_rect_before_wrap();
        let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
        list_ui.set_clip_rect(list_rect.intersect(ui.clip_rect()));
        // Under a maximized preview the list is not shown; the keys still step through it.
        if self.dock_max && cfg.folder_file_pane {
            list_ui.set_invisible();
        }
        // Like a file manager's list: the view color, alternate rows in its alternate color.
        list_ui
            .painter()
            .rect_filled(list_rect, 0.0, pal.view_background);
        let ui = &mut list_ui;
        // The tree already shows where each item is.
        let folder_col = !cfg.tree_mode;
        // The columns shown, as the View settings pick them; the name is always one.
        let fc = cfg.folder_columns;
        let mut shown = vec![Col::Name];
        if folder_col {
            shown.push(Col::Folder);
        }
        if fc.result {
            shown.push(Col::Result);
        }
        if fc.changes {
            shown.push(Col::Changes);
        }
        if fc.modified {
            shown.push(Col::Modified);
        }
        if fc.side_modified {
            shown.extend((0..n).map(Col::SideModified));
        }
        if fc.sizes {
            shown.extend((0..n).map(Col::Size));
        }
        // The extension takes what the others leave; without it, an empty column does, so the
        // last one shown keeps its width.
        let filler = !fc.ext;
        if fc.ext {
            shown.push(Col::Ext);
        }
        let sized = if filler { shown.len() } else { shown.len() - 1 };
        // Starting widths and minimums of the columns before the one that takes the rest.
        let mut widths: Vec<(f32, f32)> = shown[..sized]
            .iter()
            .map(|c| match c {
                Col::Name => (280.0, 80.0),
                Col::Folder => (160.0, 40.0),
                Col::Result => (230.0, 60.0),
                Col::Changes | Col::ChangeCount | Col::ChangeRight | Col::ChangeConflicts => {
                    (180.0, 55.0)
                }
                Col::Modified => (210.0, 60.0),
                Col::SideModified(_) => (170.0, 60.0),
                Col::Size(_) => (90.0, 30.0),
                Col::Ext => (90.0, 30.0),
            })
            .collect();
        let modified = shown[..sized].iter().position(|c| *c == Col::Modified);
        // They hold text, so they grow with the interface font, as a larger font starts afresh.
        let grow = theme::ui_scale().max(1.0);
        for w in &mut widths {
            w.0 = (w.0 * grow).round();
        }
        let font_step = (grow * 10.0).round() as u8;
        // The Modified column starts wide enough for a time and the widest "newer" badge, at
        // any font; narrowed with the others, it keeps the whole time and cuts the badge.
        // A fixed probe (same shape as [`fmt_time`]) keeps the width off the wall clock:
        // proportional digits vary (1 vs 8), which would shift Size/Ext between captures.
        let (time_w, date_w) = {
            let measure = |text: String, font: FontId| {
                ui.painter()
                    .layout_no_wrap(text, font, Color32::PLACEHOLDER)
                    .size()
                    .x
            };
            let time = measure(
                "2020-08-08 08:08:08".into(),
                egui::TextStyle::Body.resolve(ui.style()),
            );
            let badge = (0..n)
                .map(|s| {
                    measure(
                        trf("folder.newer", &[("side", side_name(s, n).into())]),
                        FontId::proportional(theme::size::small()),
                    )
                })
                .fold(0.0, f32::max);
            (
                (time + 16.0).ceil(),
                (time + ui.spacing().item_spacing.x + badge + 16.0).ceil(),
            )
        };
        if let Some(m) = modified {
            widths[m].0 = widths[m].0.max(date_w);
        }
        // A column of a side starts wide enough for its heading, which names the side and is
        // longer in some languages, with room for the sort mark; one of times, for a time.
        let pad = 2.0 * ui.spacing().button_padding.x + theme::icon_px(14.0) + 12.0;
        // What each of those headings needs to show whole, for a narrowed list to give it.
        let mut heading_needs = vec![0.0_f32; sized];
        for (k, col) in shown[..sized].iter().enumerate() {
            let heading = match col {
                Col::Changes | Col::Size(_) | Col::SideModified(_) => column_heading(*col, n),
                _ => continue,
            };
            let heading = ui
                .painter()
                .layout_no_wrap(
                    heading,
                    theme::semibold(theme::size::small()),
                    Color32::PLACEHOLDER,
                )
                .size()
                .x;
            heading_needs[k] = (heading + pad).ceil();
            let w = &mut widths[k].0;
            *w = w.max(heading_needs[k]);
            if matches!(col, Col::SideModified(_)) {
                *w = w.max(time_w);
            }
        }
        // The Changes column never narrows past its narrowest value at this font: a cut
        // percentage misstates it, where a cut heading keeps its name on hover.
        let changes_floor = {
            let probe = |text: &str, small: bool| {
                let mut font = egui::TextStyle::Body.resolve(ui.style());
                if small {
                    font.size = theme::size::small();
                }
                ui.painter()
                    .layout_no_wrap(text.into(), font, Color32::PLACEHOLDER)
                    .size()
                    .x
            };
            let (probes, small) = if n == 3 {
                (["100%/100%", ">99%/>99%"], true)
            } else {
                (["100%", ">99%"], false)
            };
            // The cell keeps two points beside its label.
            (probes
                .map(|t| probe(t, small))
                .into_iter()
                .fold(0.0, f32::max)
                + 3.0)
                .ceil()
        };
        let floors: Vec<f32> = shown[..sized]
            .iter()
            .map(|c| match c {
                Col::Changes | Col::ChangeCount | Col::ChangeRight | Col::ChangeConflicts => {
                    changes_floor
                }
                _ => 0.0,
            })
            .collect();
        // A list too narrow for them starts them narrower, in steps of an eighth, each step
        // keeping its own column state, so every column stays in view. Modified prefers to keep
        // the "newer" badge: other columns shrink first; only a tight list drops the badge.
        // The columns at `scale`, each at least its floor, but for `skip`.
        let need_at = |scale: f32, skip: Option<usize>| -> f32 {
            widths
                .iter()
                .zip(&floors)
                .enumerate()
                .filter(|(i, _)| Some(*i) != skip)
                .map(|(_, ((w, _), floor))| (w * scale).max(*floor))
                .sum()
        };
        let fixed = 40.0
            + ui.spacing().scroll.allocated_width()
            + ui.spacing().item_spacing.x * (widths.len() + 2) as f32;
        // Reserve a little extra for the compact Changes column: long translated
        // final headers must remain inside the minimum-size window.
        let budget = list_rect.width() - fixed - if fc.changes { 8.0 } else { 0.0 };
        // With the Changes column, whose values must stay whole, the others may narrow to an
        // eighth before anything runs out of the window.
        let min_step = if fc.changes { 1_u8 } else { 3_u8 };
        let mod_preferred = modified.map(|i| widths[i].0).unwrap_or(0.0);
        let (eighths, modified_width) = if let Some(_i) = modified {
            let badge_step = (3_u8..=8)
                .rev()
                .find(|&step| need_at(step as f32 / 8.0, modified) + date_w <= budget);
            if let Some(step) = badge_step {
                (step, Some((date_w, true)))
            } else {
                let step = (min_step..=8)
                    .rev()
                    .find(|&step| {
                        let scale = step as f32 / 8.0;
                        let extra = (time_w - mod_preferred * scale).max(0.0);
                        need_at(scale, None) + extra <= budget
                    })
                    .unwrap_or(min_step);
                let scale = step as f32 / 8.0;
                let minimum = (mod_preferred * scale).max(time_w);
                (step, Some((minimum, false)))
            }
        } else {
            let step = (min_step..=8)
                .rev()
                .find(|&step| need_at(step as f32 / 8.0, None) <= budget)
                .unwrap_or(min_step);
            (step, None)
        };
        let scale = eighths as f32 / 8.0;
        let at_step: Vec<f32> = widths
            .iter()
            .enumerate()
            .map(|(i, (width, _))| {
                modified_width
                    .filter(|_| Some(i) == modified)
                    .map_or((width * scale).max(floors[i]), |(width, _)| width)
            })
            .collect();
        // Steps of an eighth leave room over for the column that takes the rest: the headings
        // that would be cut are given it first, the step staying as chosen.
        let is_changes: Vec<bool> = shown[..sized].iter().map(|c| *c == Col::Changes).collect();
        let (whole, at_step) = whole_headings(&at_step, &heading_needs, &is_changes, budget);
        // The header strip is painted under the table: each cell is clipped to its own rect,
        // which would leave the gaps between columns in the view color.
        let strip = ui.painter().add(egui::Shape::Noop);
        let half_gap = 0.5 * ui.spacing().item_spacing.y;
        let mut head = egui::Rect::NOTHING;
        // The list takes the rest of the room: under the pointer, its rows hold still.
        self.list_hovered = ui.rect_contains_pointer(ui.available_rect_before_wrap());
        theme::list_states(ui.visuals_mut(), &pal);
        let mut table = TableBuilder::new(ui)
            // No taller than the room left, which a large preview below can make less than
            // the default 200 pt the list would otherwise run over it with.
            .min_scrolled_height(0.0)
            .id_salt(self.id.with((
                folder_col,
                eighths,
                // and which headings are kept whole: a column keeps the width it started with,
                // so one widened for its heading would stay wide in a list too narrow for it
                whole,
                modified_width.is_some_and(|(_, badge_fits)| badge_fits),
                font_step,
                // the Modified column is as wide as its badge in the language shown
                crate::i18n::current_language(),
                // and a column shown or hidden starts the widths afresh
                &shown,
            )))
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center));
        for (i, (_, least)) in widths.into_iter().enumerate() {
            let width = at_step[i];
            let least = least.max(floors[i]).min(width);
            table = table.column(Column::initial(width).at_least(least).clip(true));
        }
        // Not resizable: egui_extras keeps a resizable column's width until the frame ends,
        // so on the frame after the list narrows, as when the tabs' sidebar settles, the last
        // column would still be as wide as before and run out of the window, its heading uncut.
        // A column that is not resizable takes what is left in the same frame.
        table = table.column(
            Column::remainder()
                .at_least(40.0)
                .clip(true)
                .resizable(false),
        );
        if let Some(r) = self.scroll_to.take() {
            table = table.scroll_to_row(r, None);
        }
        let cols: Vec<(Col, String)> = shown
            .iter()
            .map(|&c| {
                let mut label = column_heading(c, n);
                if c == Col::Changes && fc.change_filter != ChangeFilter::All {
                    label.push_str(&format!(" · {}", fc.change_filter.label()));
                }
                (c, label)
            })
            .collect();

        let mut statistics_visible = Vec::new();
        let mut statistics_cmd = None;
        let statistics_can_request = self.can_start_statistics();
        let statistics_paused = self.statistics_paused
            && fc.statistics_policy != StatisticsPolicy::Manual
            && statistics_can_request;
        let statistics_rows = self
            .statistics_job
            .as_ref()
            .map(|job| job.rows.clone())
            .unwrap_or_default();
        let statistics_queued = &self.statistics_queue.queued;
        let sort = self.sort;
        let tolerance = self.fopts.time_tolerance_secs;
        let tallies = &self.tallies;
        let directory_stats = &self.directory_stats;
        let directory_stats_right = &self.directory_stats_right;
        let directory_conflicts = &self.directory_conflicts;
        let method = self.statistics_method();
        let items = &self.items;
        let visible = &self.visible;
        let selected = &self.selected;
        let expanded = &self.expanded;
        let searching = !self.search.trim().is_empty();
        let tree = cfg.tree_mode;
        // Where the columns' menu button goes: the right end of the last heading.
        let mut columns_button = None;
        let last_col = cols.last().map(|(c, _)| *c).filter(|_| !filler);
        table
            .header(row_h, |mut header| {
                for (col, label) in &cols {
                    header.col(|ui| {
                        head = head.union(ui.max_rect());
                        if last_col == Some(*col) {
                            columns_button = Some(reserve_columns_button(ui));
                        }
                        let sorted = sort.0 == *col
                            || (*col == Col::Changes
                                && matches!(
                                    sort.0,
                                    Col::ChangeCount | Col::ChangeRight | Col::ChangeConflicts
                                ));
                        let color = if sorted { pal.text } else { pal.text_dim };
                        let text = egui::RichText::new(label.as_str())
                            .font(theme::semibold(theme::size::small()))
                            .color(color);
                        let response = ui.add(egui::Button::new(text).frame(false).truncate());
                        let response = if *col == Col::Changes {
                            let sides = if n == 3 {
                                format!(
                                    "{} → {} / {}",
                                    side_name(1, 3),
                                    side_name(0, 3),
                                    side_name(2, 3)
                                )
                            } else {
                                format!("{} → {}", side_name(0, 2), side_name(1, 2))
                            };
                            response.on_hover_text(format!(
                                "{sides}\n{}",
                                tr("folder.stats_header_tip")
                            ))
                        } else {
                            response
                        };
                        if sorted {
                            let key = if sort.1 {
                                "col.sorted_ascending"
                            } else {
                                "col.sorted_descending"
                            };
                            let name = format!("{label}, {}", tr(key));
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Button, true, &name)
                            });
                        }
                        if response.clicked() {
                            new_sort = Some(*col);
                        }
                        // The headings' menu picks the columns, as a file manager's does.
                        response.context_menu(|ui| {
                            widgets::menu(ui, |ui| {
                                let mut c = fc;
                                if *col == Col::Changes {
                                    if widgets::menu_check(
                                        ui,
                                        sort.0 == Col::Changes,
                                        tr(if n == 3 {
                                            "folder.stats_sort_left"
                                        } else {
                                            "folder.stats_sort_ratio"
                                        }),
                                        "",
                                    )
                                    .on_hover_text(tr("folder.stats_sort_ratio_tip"))
                                    .clicked()
                                    {
                                        new_sort = Some(Col::Changes);
                                    }
                                    if widgets::menu_check(
                                        ui,
                                        sort.0 == Col::ChangeCount,
                                        tr("folder.stats_sort_count"),
                                        "",
                                    )
                                    .clicked()
                                    {
                                        new_sort = Some(Col::ChangeCount);
                                    }
                                    if n == 3 {
                                        if widgets::menu_check(
                                            ui,
                                            sort.0 == Col::ChangeRight,
                                            tr("folder.stats_sort_right"),
                                            "",
                                        )
                                        .clicked()
                                        {
                                            new_sort = Some(Col::ChangeRight);
                                        }
                                        if widgets::menu_check(
                                            ui,
                                            sort.0 == Col::ChangeConflicts,
                                            tr("folder.stats_sort_conflicts"),
                                            "",
                                        )
                                        .clicked()
                                        {
                                            new_sort = Some(Col::ChangeConflicts);
                                        }
                                    }
                                    ui.separator();
                                    if widgets::menu_item(
                                        ui,
                                        statistics_can_request,
                                        tr("folder.stats_calculate_all"),
                                        "",
                                    )
                                    .clicked()
                                    {
                                        statistics_cmd = Some(StatisticsCmd::CalculateAll);
                                    }
                                    if statistics_paused
                                        && widgets::menu_item(
                                            ui,
                                            true,
                                            tr("folder.stats_resume"),
                                            "",
                                        )
                                        .clicked()
                                    {
                                        statistics_cmd = Some(StatisticsCmd::Resume);
                                    }
                                    ui.separator();
                                }
                                columns_menu(ui, &mut c);
                                if c != fc {
                                    new_cols = Some(c);
                                }
                            });
                        });
                        if sorted {
                            let mark = if sort.1 { Icon::Prev } else { Icon::Next };
                            widgets::small_icon(ui, mark, color);
                        }
                    });
                }
                if filler {
                    header.col(|ui| {
                        head = head.union(ui.max_rect());
                        columns_button = Some(reserve_columns_button(ui));
                    });
                }
            })
            .body(|mut body| {
                // Rows scrolled under the headings are cut off there, and so are their outlines.
                let body_clip = body.ui_mut().clip_rect();
                body.rows(row_h, visible.len(), |mut row| {
                    let vi = row.index();
                    let idx = visible[vi];
                    if fc.changes && fc.statistics_policy != StatisticsPolicy::Manual {
                        statistics_visible.push(idx);
                    }
                    let it = &items[idx];
                    let is_sel = selected.contains(&idx);
                    row.set_selected(is_sel);
                    // Only errors tint the whole row; other differences mark its edge, so a
                    // list where most rows differ stays readable.
                    let bg = (it.status == CmpStatus::Error).then_some(c.folder_error_row);
                    let paint_bg = |ui: &mut Ui| {
                        if let Some(bg) = bg {
                            if !selected.contains(&idx) {
                                let r = ui.max_rect().expand2(vec2(4.0, 2.0));
                                ui.painter().rect_filled(r, 0.0, bg);
                            }
                        }
                    };
                    let txt = egui::RichText::new;
                    let sc = status_color(it);
                    for &col in &shown {
                        match col {
                            Col::Name => {
                                row.col(|ui| {
                                    paint_bg(ui);
                                    if matches!(
                                        it.status,
                                        CmpStatus::Different | CmpStatus::Unique | CmpStatus::Error
                                    ) {
                                        let r = ui.max_rect().expand2(vec2(0.0, 2.0));
                                        let edge =
                                            egui::Rect::from_min_size(r.min, vec2(3.0, r.height()));
                                        ui.painter().rect_filled(edge, 0.0, sc);
                                    }
                                    if tree {
                                        ui.add_space(it.depth as f32 * 16.0);
                                        if it.is_dir && !it.children.is_empty() {
                                            let open =
                                                searching || expanded.contains(&it.rel_path());
                                            let (icon, key) = if open {
                                                (Icon::Next, "folder.collapse")
                                            } else {
                                                (Icon::ChevronRight, "folder.expand")
                                            };
                                            let name = trf(key, &[("name", it.name.clone())]);
                                            if widgets::mini_icon_button(ui, icon, &name).clicked()
                                            {
                                                toggle = Some(idx);
                                            }
                                        } else {
                                            ui.add_space(f32::from(theme::space::XL));
                                        }
                                    }
                                    let (icon, icon_color) = if it.is_dir {
                                        (Icon::Folder, pal.folder_icon)
                                    } else {
                                        (Icon::File, pal.text_dim)
                                    };
                                    widgets::inline_icon(ui, icon, icon_color);
                                    ui.add(
                                        egui::Label::new(txt(
                                            if self.notes.contains_key(&it.rel_path()) {
                                                format!("* {}", it.name)
                                            } else {
                                                it.name.clone()
                                            },
                                        ))
                                        .selectable(false)
                                        .truncate(),
                                    );
                                });
                            }
                            Col::Folder => {
                                row.col(|ui| {
                                    paint_bg(ui);
                                    ui.add(
                                        egui::Label::new(
                                            txt(it.rel_dir.to_string()).color(pal.text_dim),
                                        )
                                        .selectable(false)
                                        .truncate(),
                                    );
                                });
                            }
                            Col::Result => {
                                row.col(|ui| {
                                    paint_bg(ui);
                                    let (dot, _) =
                                        ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                                    ui.painter().circle_filled(dot.center(), 4.0, sc);
                                    let label = shown_status(it, n, tallies.get(idx));
                                    let detail =
                                        (!it.is_dir && it.binary && it.status != CmpStatus::Unique)
                                            .then(|| tr("kind.binary"));
                                    let r = ui.add(
                                        egui::Label::new(
                                            txt(label)
                                                .font(FontId::proportional(theme::size::control())),
                                        )
                                        .selectable(false)
                                        .truncate(),
                                    );
                                    if let Some(d) = detail {
                                        ui.label(
                                            txt(format!("· {d}"))
                                                .size(theme::size::small())
                                                .color(pal.text_dim),
                                        );
                                    }
                                    r.on_hover_ui(|ui| {
                                        ui.label(status_text(it, n));
                                    });
                                });
                            }
                            Col::Changes
                            | Col::ChangeCount
                            | Col::ChangeRight
                            | Col::ChangeConflicts => {
                                row.col(|ui| {
                                    paint_bg(ui);
                                    if it.is_dir && !fc.directory_changes {
                                        return;
                                    }
                                    let style = StatsStyle {
                                        method,
                                        show_counts: fc.change_counts,
                                        stacked: fc.stacked_changes,
                                        colors: c,
                                        selected: is_sel,
                                    };
                                    if statistics_rows.contains(&idx) {
                                        draw_unmeasured(ui, "…", &style, || {
                                            tr("folder.stats_calculating").into()
                                        });
                                        return;
                                    }
                                    if statistics_queued.contains(&idx) {
                                        draw_unmeasured(ui, "…", &style, || {
                                            tr("folder.stats_queued").into()
                                        });
                                        return;
                                    }
                                    let reason =
                                        || self.statistics_reason(it, idx, fc.statistics_policy);
                                    if n == 3 {
                                        let metrics = if it.is_dir {
                                            (
                                                directory_stats.get(idx).copied().flatten(),
                                                directory_stats_right.get(idx).copied().flatten(),
                                                directory_conflicts.get(idx).copied().flatten(),
                                            )
                                        } else {
                                            three_way_metrics(it, method)
                                        };
                                        if metrics.0.is_none() && metrics.1.is_none() {
                                            let marker = unmeasured_marker(it);
                                            draw_unmeasured(ui, marker, &style, reason);
                                        } else {
                                            // An equal file shows the verdict's zeros.
                                            let provenance = it
                                                .change_stats
                                                .as_deref()
                                                .filter(|_| it.status != CmpStatus::Identical)
                                                .map(|m| m.provenance);
                                            draw_three_way_stats(
                                                ui, metrics, provenance, &style, reason,
                                            );
                                        }
                                        return;
                                    }
                                    match displayed_metric(
                                        it,
                                        directory_stats.get(idx).copied().flatten(),
                                        method,
                                        n,
                                    ) {
                                        Some(stats) => draw_change_stats(ui, it, stats, &style),
                                        None => {
                                            let marker = unmeasured_marker(it);
                                            draw_unmeasured(ui, marker, &style, reason);
                                        }
                                    }
                                });
                            }
                            Col::Modified => {
                                row.col(|ui| {
                                    paint_bg(ui);
                                    let r = ui.add(
                                        egui::Label::new(txt(fmt_time(newest(it))))
                                            .selectable(false),
                                    );
                                    if let Some(s) = newer_side(it, n, tolerance) {
                                        ui.label(
                                            txt(trf(
                                                "folder.newer",
                                                &[("side", side_name(s, n).into())],
                                            ))
                                            .size(theme::size::small())
                                            .color(side_cols[s]),
                                        );
                                    }
                                    if it.mtime[..n].iter().flatten().count() > 1 {
                                        r.on_hover_ui(|ui| {
                                            for s in (0..n).filter(|&s| it.exists[s]) {
                                                ui.label(format!(
                                                    "{}  {}",
                                                    side_name(s, n),
                                                    fmt_time(it.mtime[s])
                                                ));
                                            }
                                        });
                                    }
                                });
                            }
                            Col::SideModified(s) => {
                                row.col(|ui| {
                                    paint_bg(ui);
                                    // The newer side's time in its color, when the sides differ.
                                    let color = (newer_side(it, n, tolerance) == Some(s))
                                        .then_some(side_cols[s]);
                                    let mut t = txt(fmt_time(it.mtime[s]));
                                    if let Some(c) = color {
                                        t = t.color(c);
                                    }
                                    ui.add(egui::Label::new(t).selectable(false).truncate());
                                });
                            }
                            Col::Size(s) => {
                                let size = it.size[s];
                                row.col(|ui| {
                                    paint_bg(ui);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if fc.compact_sizes {
                                            let r = ui.add(
                                                egui::Label::new(txt(fmt_size_compact(size)))
                                                    .selectable(false),
                                            );
                                            // The exact number of bytes, as the full sizes show it.
                                            if let Some(b) = size.filter(|b| *b >= 1024) {
                                                r.on_hover_text(trf(
                                                    "folder.bytes",
                                                    &[("n", fmt_size(Some(b)))],
                                                ));
                                            }
                                        } else {
                                            ui.add(
                                                egui::Label::new(txt(fmt_size(size)))
                                                    .selectable(false),
                                            );
                                        }
                                    });
                                });
                            }
                            Col::Ext => {
                                row.col(|ui| {
                                    paint_bg(ui);
                                    ui.add(egui::Label::new(txt(it.ext())).selectable(false));
                                });
                            }
                        }
                    }
                    if filler {
                        row.col(paint_bg);
                    }
                    let resp = row.response();
                    // Selected rows are outlined in the accent, a run of them as one block,
                    // which a hovered row never is: the two fills alone are alike in lightness.
                    if is_sel {
                        let rect = resp.rect.shrink2(vec2(0.0, 0.5));
                        let above = vi > 0 && selected.contains(&visible[vi - 1]);
                        let below = vi + 1 < visible.len() && selected.contains(&visible[vi + 1]);
                        let painter =
                            egui::Painter::new(resp.ctx.clone(), resp.layer_id, body_clip);
                        let stroke = Stroke::new(1.0_f32, pal.accent);
                        let (l, r) = (rect.left() + 0.5, rect.right() - 0.5);
                        let (top, bottom) = (resp.rect.top(), resp.rect.bottom());
                        painter.vline(l, top..=bottom, stroke);
                        painter.vline(r, top..=bottom, stroke);
                        if !above {
                            painter.hline(l..=r, top + 0.5, stroke);
                        }
                        if !below {
                            painter.hline(l..=r, bottom - 0.5, stroke);
                        }
                    }
                    if let Some(note) = self.notes.get(&it.rel_path()) {
                        resp.clone().on_hover_text(note);
                    }
                    if resp.double_clicked() {
                        double = Some(idx);
                    } else if resp.clicked() {
                        click = Some((vi, resp.ctx.input(|i| i.modifiers)));
                    }
                    if resp.secondary_clicked() && !selected.contains(&idx) {
                        click = Some((vi, Modifiers::NONE));
                    }
                    resp.context_menu(|ui| {
                        widgets::menu(ui, |ui| {
                            if ui.button(tr("cmd.compare")).clicked() {
                                menu = Some(MenuCmd::Open(idx, None));
                            }
                            if fc.changes
                                && (it.status == CmpStatus::Different
                                    || n == 3 && it.is_dir && it.status == CmpStatus::Unique
                                    || folder::statistics_candidate(it, n, method, true))
                            {
                                // The selection the row is part of, folders with what is in them.
                                let rows = self.statistics_targets(idx);
                                let key = if rows.len() > 1 || it.is_dir {
                                    "folder.stats_calculate_n"
                                } else if it.change_stats.is_some() {
                                    "folder.stats_recalculate"
                                } else {
                                    "folder.stats_calculate"
                                };
                                let label = trf(key, &[("n", rows.len().to_string())]);
                                let disabled = if !self.can_start_statistics() {
                                    tr("folder.stats_busy").to_string()
                                } else {
                                    self.statistics_reason(it, idx, StatisticsPolicy::Manual)
                                };
                                if ui
                                    .add_enabled(
                                        self.can_start_statistics() && !rows.is_empty(),
                                        egui::Button::new(label),
                                    )
                                    .on_disabled_hover_text(disabled)
                                    .clicked()
                                {
                                    menu = Some(MenuCmd::CalculateStatistics(rows));
                                }
                            }
                            if self.has_two_local_folders() && self.running.is_none() && !it.is_dir
                            {
                                if selected.contains(&idx) {
                                    if let Some(pair) = self.selected_pair(selected) {
                                        if ui.button(tr("folder.pair_selected")).clicked() {
                                            menu = Some(MenuCmd::Pair(pair));
                                        }
                                    }
                                }
                                let rel = it.rel_path();
                                if let Some(pair) = self.file_pairs.iter().find(|p| {
                                    (it.exists[0] && p[0] == rel) || (it.exists[1] && p[1] == rel)
                                }) {
                                    if ui.button(tr("folder.compare_pair")).clicked() {
                                        menu = Some(MenuCmd::OpenPair(pair.clone()));
                                    }
                                    if ui.button(tr("folder.remove_pair")).clicked() {
                                        menu = Some(MenuCmd::RemovePair(pair.clone()));
                                    }
                                }
                            }
                            if !it.is_dir {
                                widgets::submenu(ui, tr("cmd.compare_as"), |ui| {
                                    for (kind, key) in [
                                        (FileKind::Text, "kind.text"),
                                        (FileKind::Binary, "kind.binary"),
                                        (FileKind::Image, "kind.image"),
                                        (FileKind::Web, "kind.web"),
                                    ] {
                                        if ui.button(tr(key)).clicked() {
                                            menu = Some(MenuCmd::Open(idx, Some(kind)));
                                        }
                                    }
                                });
                            }
                            ui.separator();
                            for (from, &exists) in it.exists.iter().enumerate().take(n) {
                                for to in 0..n {
                                    if from != to && (n == 2 || from == 1 || to == 1) {
                                        let label = trf(
                                            "cmd.copy_from_to",
                                            &[
                                                ("from", side_name(from, n).into()),
                                                ("to", side_name(to, n).into()),
                                            ],
                                        );
                                        if ui
                                            .add_enabled(
                                                exists && self.writable(to),
                                                egui::Button::new(label),
                                            )
                                            .clicked()
                                        {
                                            menu = Some(MenuCmd::Op(OpKind::Copy { from, to }));
                                        }
                                    }
                                }
                            }
                            widgets::submenu(ui, tr("cmd.copy_to_folder"), |ui| {
                                for (s, &exists) in it.exists.iter().enumerate().take(n) {
                                    if ui
                                        .add_enabled(exists, egui::Button::new(side_name(s, n)))
                                        .clicked()
                                    {
                                        menu = Some(MenuCmd::CopyTo(s));
                                    }
                                }
                            });
                            widgets::submenu(ui, tr("cmd.delete"), |ui| {
                                for (s, &exists) in it.exists.iter().enumerate().take(n) {
                                    if ui
                                        .add_enabled(
                                            exists && self.writable(s),
                                            egui::Button::new(side_name(s, n)),
                                        )
                                        .clicked()
                                    {
                                        menu = Some(MenuCmd::Op(OpKind::Delete { side: Some(s) }));
                                    }
                                }
                                if ui.button(tr("side.all")).clicked() {
                                    menu = Some(MenuCmd::Op(OpKind::Delete { side: None }));
                                }
                            });
                            ui.separator();
                            widgets::submenu(ui, tr("cmd.open_with_app"), |ui| {
                                for (s, &exists) in it.exists.iter().enumerate().take(n) {
                                    if ui
                                        .add_enabled(exists, egui::Button::new(side_name(s, n)))
                                        .clicked()
                                    {
                                        menu = Some(MenuCmd::SystemOpen(idx, s));
                                    }
                                }
                            });
                            widgets::submenu(ui, tr("cmd.reveal"), |ui| {
                                for (s, &exists) in it.exists.iter().enumerate().take(n) {
                                    if ui
                                        .add_enabled(exists, egui::Button::new(side_name(s, n)))
                                        .clicked()
                                    {
                                        menu = Some(MenuCmd::Reveal(idx, s));
                                    }
                                }
                            });
                            widgets::submenu(ui, tr("cmd.copy_path"), |ui| {
                                for s in 0..n {
                                    if ui.button(side_name(s, n)).clicked() {
                                        menu = Some(MenuCmd::CopyPath(idx, s));
                                    }
                                }
                            });
                            ui.separator();
                            let differs = self.change_of(it).is_some();
                            let label = tr(Cmd::ExplainDifference.label());
                            if ui.add_enabled(differs, egui::Button::new(label)).clicked() {
                                menu = Some(MenuCmd::Explain);
                            }
                            if ui.button(tr("cmd.toggle_bookmark")).clicked() {
                                menu = Some(MenuCmd::Bookmark(idx));
                            }
                            if ui.button(tr("dlg.bookmark_comment")).clicked() {
                                menu = Some(MenuCmd::Comment(idx));
                            }
                            if ui
                                .add_enabled(
                                    self.running.is_none(),
                                    egui::Button::new(tr("review.save_selected")),
                                )
                                .clicked()
                            {
                                menu = Some(MenuCmd::SaveReview);
                            }
                            if !it.is_dir
                                && self.snapshot_options.is_none()
                                && self
                                    .panel_tabs()
                                    .iter()
                                    .any(|(tab, _)| *tab == FolderPanel::Baselines)
                                && ui.button(tr("impact.investigate")).clicked()
                            {
                                menu = Some(MenuCmd::Investigate(idx));
                            }
                            if !it.is_dir && ui.button(tr("cmd.copy_change_location")).clicked() {
                                let file = it.rel_path();
                                let loc = match self
                                    .docked_block()
                                    .filter(|_| self.cursor_item() == Some(idx))
                                {
                                    Some(block) => {
                                        crate::core::change_explorer::ChangeLocation::TextHunk {
                                            file,
                                            block,
                                        }
                                    }
                                    None => {
                                        crate::core::change_explorer::ChangeLocation::FolderFile {
                                            file,
                                        }
                                    }
                                };
                                ui.ctx()
                                    .copy_text(crate::core::change_explorer::encode_location(&loc));
                                ui.close();
                            }
                            if ui.button(tr("cmd.select_pattern")).clicked() {
                                menu = Some(MenuCmd::SelectPattern);
                            }
                            if menu.is_some() {
                                ui.close();
                            }
                        })
                    });
                });
            });
        // The strip reaches the first row's background, which egui_extras widens by half a gap.
        if head.is_positive() {
            let rect = egui::Rect::from_x_y_ranges(
                list_rect.x_range(),
                list_rect.top()..=head.bottom() + half_gap,
            );
            let line = Stroke::new(1.0_f32, pal.border);
            ui.painter().set(
                strip,
                egui::Shape::Vec(vec![
                    egui::Shape::rect_filled(rect, 0.0, pal.frame_background),
                    egui::Shape::hline(rect.x_range(), rect.top() + 0.5, line),
                    egui::Shape::hline(rect.x_range(), rect.bottom() - 0.5, line),
                ]),
            );
        }
        // The headings' menu, for those who would not think to right-click a heading. Added
        // after the table, so it is the one under the pointer, not the heading's cell.
        if let Some(rect) = columns_button {
            let button = ui.put(rect, |ui: &mut Ui| {
                widgets::mini_icon_button(ui, Icon::ChevronDown, tr("view.columns"))
            });
            egui::Popup::menu(&button).show(|ui| {
                widgets::menu(ui, |ui| {
                    let mut c = fc;
                    columns_menu(ui, &mut c);
                    if c != fc {
                        new_cols = Some(c);
                    }
                })
            });
        }

        match statistics_cmd {
            Some(StatisticsCmd::CalculateAll) => {
                self.resume_statistics();
                let rows = self.statistics_candidates();
                self.request_statistics(rows, ui.ctx());
            }
            Some(StatisticsCmd::Resume) => self.resume_statistics(),
            None => {}
        }
        if new_cols.is_some() {
            self.columns_request = new_cols;
        }
        if let Some(col) = new_sort {
            self.sort = if self.sort.0 == col {
                (col, !self.sort.1)
            } else {
                (col, true)
            };
            self.view_key = None;
            self.list_gen += 1;
        }
        if let Some((vi, mods)) = click {
            let idx = self.visible[vi];
            if mods.command {
                if !self.selected.remove(&idx) {
                    self.selected.insert(idx);
                }
                self.anchor = Some(vi);
            } else if mods.shift && self.anchor.is_some() {
                let a = self.anchor.unwrap().min(self.visible.len() - 1);
                let (lo, hi) = if a < vi { (a, vi) } else { (vi, a) };
                self.selected = self.visible[lo..=hi].iter().copied().collect();
            } else {
                self.selected.clear();
                self.selected.insert(idx);
                self.anchor = Some(vi);
            }
            self.cursor = Some(vi);
        }
        if let Some(i) = toggle {
            let key = self.items[i].rel_path();
            if !self.expanded.remove(&key) {
                self.expanded.insert(key);
            }
            self.view_key = None;
            self.list_gen += 1;
        }
        if let Some(i) = double {
            let it = &self.items[i];
            if it.is_dir && cfg.tree_mode && !it.children.is_empty() {
                let key = it.rel_path();
                if !self.expanded.remove(&key) {
                    self.expanded.insert(key);
                }
                self.view_key = None;
                self.list_gen += 1;
            } else {
                result = self.open_action(i, None);
                self.peek = false;
            }
        }
        self.peek_window(ui.ctx());
        if let Some(m) = menu {
            match m {
                MenuCmd::Open(i, kind) => result = self.open_action(i, kind),
                MenuCmd::CalculateStatistics(rows) => {
                    self.resume_statistics();
                    self.request_statistics(rows, ui.ctx());
                }
                MenuCmd::Pair(pair) => {
                    result = self.open_pair(&pair);
                    if result.is_some() {
                        self.file_pairs
                            .retain(|p| p[0] != pair[0] && p[1] != pair[1]);
                        self.file_pairs.push(pair);
                    } else {
                        self.status = tr("folder.pair_unavailable").into();
                    }
                }
                MenuCmd::OpenPair(pair) => {
                    result = self.open_pair(&pair);
                    if result.is_none() {
                        self.status = tr("folder.pair_unavailable").into();
                    }
                }
                MenuCmd::RemovePair(pair) => self.file_pairs.retain(|p| p != &pair),
                MenuCmd::Op(kind) => self.request_op(kind, cfg),
                MenuCmd::SystemOpen(i, s) => {
                    if let Err(e) = system_open(&self.items[i].path(&self.roots[s])) {
                        self.status = e;
                    }
                }
                MenuCmd::Reveal(i, s) => {
                    if let Err(e) = reveal(&self.items[i].path(&self.roots[s])) {
                        self.status = e;
                    }
                }
                MenuCmd::CopyPath(i, s) => ui
                    .ctx()
                    .copy_text(self.items[i].path(&self.roots[s]).display().to_string()),
                MenuCmd::CopyTo(s) => self.pick_copy_destination(s),
                MenuCmd::SelectPattern => self.open_select_pattern(),
                MenuCmd::Bookmark(i) => {
                    let path = self.items[i].rel_path();
                    if self.notes.remove(&path).is_none() {
                        self.notes.insert(path, String::new());
                    }
                }
                MenuCmd::Comment(i) => {
                    let path = self.items[i].rel_path();
                    self.note_edit = Some((
                        path.clone(),
                        self.notes.get(&path).cloned().unwrap_or_default(),
                    ));
                }
                MenuCmd::SaveReview => result = Some(FolderAction::SaveReview(true)),
                MenuCmd::Explain => result = Some(FolderAction::Explain),
                MenuCmd::Investigate(i) => {
                    let path = self.items[i].rel_path();
                    self.drawer_open = true;
                    self.drawer_tab = FolderPanel::Baselines;
                    self.baseline_panel.investigate_path(path);
                }
            }
        }

        if fc.changes
            && fc.statistics_policy != StatisticsPolicy::Manual
            && !self.dock_max
            && self.statistics_idle()
            && self.statistics_queue.rows.is_empty()
            && !self.statistics_paused
        {
            let mut rows: Vec<_> = self
                .selected
                .iter()
                .copied()
                .take(16)
                .chain(statistics_visible)
                .collect();
            // A visible collapsed folder needs the statistics of its descendants too.
            // Walk the descendant trees once and stop after enough eligible work for a batch.
            let mut seen = HashSet::new();
            let roots: Vec<_> = rows
                .iter()
                .copied()
                .filter(|&i| {
                    self.items[i].is_dir
                        && fc.directory_changes
                        && (self.directory_stats.get(i).copied().flatten().is_none()
                            || (self.n() == 3
                                && self
                                    .directory_stats_right
                                    .get(i)
                                    .copied()
                                    .flatten()
                                    .is_none()))
                        && !self.statistics_descendant_exhausted.contains(&i)
                })
                .collect();
            let mut pending = roots.clone();
            let mut added = 0;
            while let Some(i) = pending.pop() {
                if !seen.insert(i) {
                    continue;
                }
                let it = &self.items[i];
                if it.is_dir {
                    pending.extend(it.children.iter().copied());
                } else if it.change_stats.is_none()
                    && self.statistics_failures.get(i).copied().flatten().is_none()
                    && folder::statistics_candidate(it, self.n(), self.statistics_method(), false)
                {
                    rows.push(i);
                    added += 1;
                    if added >= 16 {
                        break;
                    }
                }
            }
            if added == 0 {
                self.statistics_descendant_exhausted.extend(roots);
            }
            self.start_statistics(rows, false, ui.ctx());
            self.start_filtered_statistics(fc.change_filter, ui.ctx());
        }

        // confirmation dialog
        if let Some(op) = self.confirm.take() {
            let mut keep = true;
            let mut run = false;
            let msg = match op.kind {
                OpKind::Copy { from, to } => trf(
                    "msg.confirm_copy",
                    &[
                        ("n", op.targets.len().to_string()),
                        ("from", side_name(from, n).into()),
                        ("to", side_name(to, n).into()),
                    ],
                ),
                OpKind::Delete { side } => trf(
                    "msg.confirm_delete",
                    &[
                        ("n", op.targets.len().to_string()),
                        (
                            "side",
                            side.map(|s| side_name(s, n))
                                .unwrap_or(tr("side.all"))
                                .into(),
                        ),
                    ],
                ),
            };
            let (title, commit, destructive) = match op.kind {
                OpKind::Delete { .. } => (tr("cmd.delete"), tr("cmd.delete"), true),
                OpKind::Copy { .. } => (tr("btn.copy"), tr("btn.copy"), false),
            };
            widgets::modal(ui.ctx(), self.id.with("confirm")).show(ui.ctx(), |ui| {
                widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
                let pal = widgets::pal(ui);
                widgets::dialog_heading(ui, title);
                ui.label(msg);
                ui.add_space(widgets::SECTION_GAP);
                widgets::dialog_list(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for &i in op.targets.iter().take(10) {
                        ui.label(
                            egui::RichText::new(self.items[i].rel_path())
                                .monospace()
                                .color(pal.text_dim),
                        );
                    }
                    if op.targets.len() > 10 {
                        ui.label("…");
                    }
                });
                widgets::dialog_footer(ui, |ui| {
                    if widgets::commit_button(ui, commit, destructive).clicked() {
                        run = true;
                        keep = false;
                    }
                    if widgets::secondary_button(ui, tr("btn.cancel")).clicked()
                        || ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        keep = false;
                    }
                });
            });
            if run {
                self.execute(op, cfg);
            } else if keep {
                self.confirm = Some(op);
            }
        }
        self.poll_merge(ui.ctx());
        if self.poll_file_job() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        self.merge_dialog(ui, cfg);
        self.select_pattern_dialog(ui, cfg);
        self.goto_location_dialog(ui, cfg);
        if let Some(rescan) = self.sync.as_mut().and_then(|d| d.show(ui)) {
            self.sync = None;
            if rescan {
                self.mark_archives_dirty();
                self.start_compare();
            }
        }
        if let Some(i) = self.cursor.and_then(|v| self.visible.get(v)).copied() {
            if !self.items[i].is_dir {
                self.workspace.current = Some(self.items[i].rel_path());
            }
        }
        // The status bar was drawn before the keys moved the cursor: draw it again, so it
        // tells of the row the cursor is on now.
        if self
            .cursor_stats
            .as_ref()
            .is_some_and(|known| known.0 .0 != self.cursor_item())
        {
            ui.ctx().request_repaint();
        }
        result
    }
}

/// Applies `redact` to every string of `value`, the keys of its objects included.
fn redact_strings(value: &mut serde_json::Value, redact: &crate::core::html_report::Redact) {
    use serde_json::Value;
    match value {
        Value::String(s) => *s = redact.apply(s),
        Value::Array(items) => items.iter_mut().for_each(|v| redact_strings(v, redact)),
        Value::Object(map) => {
            let old = std::mem::take(map);
            for (k, mut v) in old {
                redact_strings(&mut v, redact);
                map.insert(redact.apply(&k), v);
            }
        }
        _ => {}
    }
}

/// Compares `roots`, then steps from the first file with differences to the last as Next
/// Difference does without the docked compare, reading the status bar position at each.
#[cfg(test)]
pub(crate) fn navigation_bench(roots: &[PathBuf]) -> String {
    let cfg = Config::default();
    let display = roots.iter().map(|r| r.display().to_string()).collect();
    let started = Instant::now();
    let mut v = FolderView::new(roots.to_vec(), display, Vec::new(), "", &[], &cfg);
    while v.running.is_some() {
        std::thread::sleep(Duration::from_millis(2));
        v.poll();
    }
    let compared = started.elapsed();
    v.rebuild_visible(&cfg);
    let started = Instant::now();
    v.edge_diff(true, &cfg);
    let first = started.elapsed();
    let mut steps = 1;
    loop {
        std::hint::black_box(v.nav_label(&cfg));
        v.step_diff(true, &cfg);
        if v.take_notice().is_some() {
            break;
        }
        steps += 1;
    }
    let walked = started.elapsed();
    format!(
        "{steps} files in {} ms, {:.2} ms a step, first {} ms; compare {} ms",
        walked.as_millis(),
        walked.as_secs_f64() * 1000.0 / steps as f64,
        first.as_millis(),
        compared.as_millis()
    )
}

/// How the Changes column runs in [`statistics_bench`].
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatisticsBench {
    /// The column hidden: what a folder compare costs without the feature.
    Hidden,
    /// The default policy: the rows on screen are measured as they are drawn.
    Visible,
    /// Every changed file measured on request, the list drawn meanwhile.
    All,
}

/// The statistics work of a tab: a batch running, rows queued, or results to take in.
#[cfg(test)]
fn statistics_busy(v: &FolderView) -> bool {
    v.statistics_job.is_some()
        || !v.statistics_queue.rows.is_empty()
        || v.statistics_publish.is_some()
}

/// Frame times as `count, median, p95`.
#[cfg(test)]
fn frame_times(frames: &mut [Duration]) -> String {
    if frames.is_empty() {
        return "none".into();
    }
    frames.sort();
    let at = |q: f64| frames[((frames.len() - 1) as f64 * q).round() as usize];
    format!(
        "{}, median {:.2} ms, p95 {:.2} ms",
        frames.len(),
        at(0.5).as_secs_f64() * 1000.0,
        at(0.95).as_secs_f64() * 1000.0
    )
}

/// The window the statistics benchmarks draw into, 1400 × 900.
#[cfg(test)]
fn bench_input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            vec2(1400.0, 900.0),
        )),
        ..Default::default()
    }
}

/// The folders of `roots` compared and drawn in a 1400 × 900 window frame after frame, with
/// the Changes column as `mode` has it, until no statistics work is left. Reports how many
/// files were measured, how long that took, the median and 95th percentile frame times, and
/// the most rows queued and workers busy at once.
#[cfg(test)]
pub(crate) fn statistics_bench(roots: &[PathBuf], mode: StatisticsBench) -> String {
    let mut cfg = Config::default();
    cfg.folder_columns.changes = mode != StatisticsBench::Hidden;
    cfg.folder_columns.statistics_policy = match mode {
        StatisticsBench::All => StatisticsPolicy::Manual,
        _ => StatisticsPolicy::Visible,
    };
    let display = roots.iter().map(|r| r.display().to_string()).collect();
    let started = Instant::now();
    let mut v = FolderView::new(roots.to_vec(), display, Vec::new(), "", &[], &cfg);
    while v.running.is_some() {
        std::thread::sleep(Duration::from_millis(2));
        v.poll();
    }
    let compared = started.elapsed();
    let ctx = egui::Context::default();
    let colors = theme::colors(false);
    // The most rows waiting in the queue, and statistics workers busy, at any frame. A request
    // queues its rows at once and starts a batch: the queue is at its longest just before.
    let (mut queue_peak, mut workers_peak) = (0, 0);
    if mode == StatisticsBench::All {
        let rows = v.statistics_candidates();
        queue_peak = rows.len();
        v.request_statistics(rows, &ctx);
    }
    // Frames while statistics work runs, and after it until 20 frames in a row have none:
    // the busy ones say what the work costs a frame, the idle ones what the list costs.
    let (mut busy_frames, mut idle_frames, mut idle) = (Vec::new(), Vec::new(), 0);
    let started = Instant::now();
    let mut worked = Duration::ZERO;
    while idle < 20 && started.elapsed() < Duration::from_secs(300) {
        let frame = Instant::now();
        let mut output = ctx.run_ui(bench_input(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                v.ui(ui, &cfg, &colors, &[]);
            });
        });
        output.textures_delta.clear();
        let took = frame.elapsed();
        queue_peak = queue_peak.max(v.statistics_queue.rows.len());
        workers_peak = workers_peak.max(STATISTICS_IN_FLIGHT.load(Ordering::Relaxed));
        if statistics_busy(&v) {
            busy_frames.push(took);
            worked = started.elapsed();
            idle = 0;
            std::thread::sleep(Duration::from_millis(1));
        } else {
            idle_frames.push(took);
            idle += 1;
        }
    }
    let changed: Vec<_> = v
        .items
        .iter()
        .filter(|it| !it.is_dir && it.status == CmpStatus::Different)
        .collect();
    let measured = changed
        .iter()
        .filter(|it| it.change_stats.is_some())
        .count();
    format!(
        "{measured} of {} changed files measured in {} ms; busy frames {}; idle frames {}; \
         queue peak {queue_peak}, workers peak {workers_peak}; compare {} ms",
        changed.len(),
        worked.as_millis(),
        frame_times(&mut busy_frames),
        frame_times(&mut idle_frames),
        compared.as_millis()
    )
}

/// The folders of `roots` open in `tabs` tabs at once, each asked to measure every changed
/// file, as Calculate all in each would; the front tab is drawn frame after frame and every
/// tab polled, as the window does, until no tab has statistics work left. The tabs share
/// [`STATISTICS_WORKERS`] workers. Reports how many files were measured, how long that took,
/// the front tab's frame times while the work ran, and the most rows queued in all tabs and
/// workers busy at once.
#[cfg(test)]
pub(crate) fn statistics_tabs_bench(roots: &[PathBuf], tabs: usize) -> String {
    let mut cfg = Config::default();
    cfg.folder_columns.changes = true;
    cfg.folder_columns.statistics_policy = StatisticsPolicy::Manual;
    let display: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
    let started = Instant::now();
    let mut views: Vec<FolderView> = (0..tabs)
        .map(|_| FolderView::new(roots.to_vec(), display.clone(), Vec::new(), "", &[], &cfg))
        .collect();
    while views.iter().any(|v| v.running.is_some()) {
        std::thread::sleep(Duration::from_millis(2));
        for v in &mut views {
            v.poll();
        }
    }
    let compared = started.elapsed();
    let ctx = egui::Context::default();
    let colors = theme::colors(false);
    let mut queue_peak = 0;
    for v in &mut views {
        let rows = v.statistics_candidates();
        queue_peak += rows.len();
        v.request_statistics(rows, &ctx);
    }
    let (mut busy_frames, mut workers_peak) = (Vec::new(), 0);
    let started = Instant::now();
    let mut worked = Duration::ZERO;
    let mut idle = 0;
    while idle < 20 && started.elapsed() < Duration::from_secs(300) {
        let frame = Instant::now();
        let mut output = ctx.run_ui(bench_input(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                views[0].ui(ui, &cfg, &colors, &[]);
            });
        });
        output.textures_delta.clear();
        for v in &mut views {
            v.poll_background();
        }
        let took = frame.elapsed();
        queue_peak = queue_peak.max(views.iter().map(|v| v.statistics_queue.rows.len()).sum());
        workers_peak = workers_peak.max(STATISTICS_IN_FLIGHT.load(Ordering::Relaxed));
        // A background tab takes in its results when it is next shown, so only its batches
        // and queue are work left; the front tab also takes them in as they land.
        let background =
            |v: &FolderView| v.statistics_job.is_some() || !v.statistics_queue.rows.is_empty();
        if statistics_busy(&views[0]) || views[1..].iter().any(background) {
            busy_frames.push(took);
            worked = started.elapsed();
            idle = 0;
            std::thread::sleep(Duration::from_millis(1));
        } else {
            idle += 1;
        }
    }
    let (mut changed, mut measured) = (0, 0);
    for v in &views {
        for it in v
            .items
            .iter()
            .filter(|it| !it.is_dir && it.status == CmpStatus::Different)
        {
            changed += 1;
            measured += usize::from(it.change_stats.is_some());
        }
    }
    format!(
        "{measured} of {changed} changed files in {tabs} tabs measured in {} ms; front tab frames {}; \
         queue peak {queue_peak}, workers peak {workers_peak} of {STATISTICS_WORKERS}; compare {} ms",
        worked.as_millis(),
        frame_times(&mut busy_frames),
        compared.as_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::folder_statistics::ThreeWayStats;

    #[test]
    fn a_job_names_no_temporary_copy_but_reads_a_working_folders_revision_again() {
        let dir = tempfile::tempdir().unwrap();
        let copies = dir.path().join("copies");
        let [rev, v1, v2, archive] = ["rev", "v1", "v2", "archive"].map(|n| copies.join(n));
        let work = dir.path().join("work");
        let other = dir.path().join("other");
        for d in [&rev, &v1, &v2, &archive, &work, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let cfg = Config::default();
        let temps = [copies.as_path()];
        let names = || vec!["left".to_string(), "right".to_string()];
        let view = |roots: Vec<PathBuf>| {
            FolderView::with_options(roots, names(), Vec::new(), "", &[], &cfg)
        };
        let against = |copy: &Path, work: &Path| {
            FolderView::against_revision(
                vec![copy.to_path_buf(), work.to_path_buf()],
                names(),
                "",
                &[],
                &cfg,
                work.to_path_buf(),
                "HEAD",
            )
        };

        // *Compare with revision*: the job names the working folder and the revision, which
        // it reads again, not the revision's copy.
        assert!(!against(&rev, &work).job_needs_copies(&temps));
        // ... unless the working side is a copy too.
        assert!(against(&rev, &v1).job_needs_copies(&temps));
        // Two revisions, or an archive's contents beside a folder: copies a later run lacks.
        assert!(view(vec![v1.clone(), v2.clone()]).job_needs_copies(&temps));
        assert!(view(vec![other.clone(), archive.clone()]).job_needs_copies(&temps));
        // Folders on disk.
        assert!(!view(vec![other, work]).job_needs_copies(&temps));
    }

    #[test]
    fn the_room_a_step_leaves_widens_the_changes_heading_first_then_the_others_from_the_left() {
        // Columns of 100, 60, 50 and 50 at the step, 260 in all, whose headings need 0, 90, 80
        // and 70: the third, Changes, lacks 30, the second 30 and the last 20.
        let at_step = [100.0, 60.0, 50.0, 50.0];
        let needs = [0.0, 90.0, 80.0, 70.0];
        let changes = [false, false, true, false];
        assert_eq!(
            whole_headings(&at_step, &needs, &changes, 290.0),
            (0b0100, vec![100.0, 60.0, 80.0, 50.0]),
            "30 to give: Changes takes it"
        );
        assert_eq!(
            whole_headings(&at_step, &needs, &changes, 320.0),
            (0b0110, vec![100.0, 90.0, 80.0, 50.0]),
            "60: then the second, from the left"
        );
        assert_eq!(
            whole_headings(&at_step, &needs, &changes, 315.0),
            (0b1100, vec![100.0, 60.0, 80.0, 70.0]),
            "55: the second lacks more than the 25 left, the last does not"
        );
        assert_eq!(
            whole_headings(&at_step, &needs, &changes, 285.0),
            (0b1000, vec![100.0, 60.0, 50.0, 70.0]),
            "25: too little for Changes, which the last's heading does not wait on"
        );
        assert_eq!(
            whole_headings(&at_step, &needs, &changes, 260.0),
            (0, at_step.to_vec()),
            "none: the step's widths stand"
        );
        assert_eq!(
            whole_headings(&at_step, &needs, &changes, 400.0),
            (0b1110, vec![100.0, 90.0, 80.0, 70.0]),
            "plenty: the first, which needs nothing more, is left alone"
        );
    }

    fn item(name: &str, is_dir: bool, exists: [bool; 3], status: CmpStatus) -> DirItem {
        DirItem::new(
            folder::ListedRow {
                name: name.into(),
                is_dir,
                exists,
                ..Default::default()
            },
            status,
        )
    }

    #[test]
    fn folder_statistics_dock_reuses_exact_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("a.txt"), "same\nold\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "same\nnew\n").unwrap();
        let cfg = Config::default();
        let opts = cfg.comparison_options();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &opts,
            progress: &Progress::default(),
        }
        .run();
        let it = &items[0];
        let basis = Basis::of(&FolderOptions::default(), &opts);
        let full = Some(CompareMethod::FullContents);
        let (_, metric) = load_dock_view(it, &roots, &cfg, &opts, full, None).unwrap();
        let metric = metric.unwrap();
        assert_eq!(metric.stats.two_way().unwrap().percent(), "50%");
        // Recorded as the preview's, under the listing's method and options, from its sides.
        assert_eq!(metric.provenance.origin, Origin::Preview);
        assert!(metric.holds_for(it, basis));
        // A preview comparing under other options records those, which the listing refuses.
        let other = Config {
            diff: DiffOptions {
                ignore_case: !opts.ignore_case,
                ..cfg.diff.clone()
            },
            ..cfg.clone()
        };
        let other_opts = other.comparison_options();
        let (_, metric) = load_dock_view(it, &roots, &other, &other_opts, full, None).unwrap();
        let metric = metric.unwrap();
        assert!(!metric.holds_for(it, basis));
        assert!(metric.holds_for(it, Basis::of_text(CompareMethod::FullContents, &other_opts)));
        let (_, metric) = load_dock_view(it, &roots, &cfg, &opts, None, None).unwrap();
        assert!(metric.is_none());
        std::fs::write(roots[1].join("a.txt"), "same\nbad\n").unwrap();
        let (_, metric) = load_dock_view(it, &roots, &cfg, &opts, full, None).unwrap();
        assert!(metric.is_none());
    }

    #[test]
    fn folder_statistics_preview_values_land_only_under_the_listings_options() {
        let (_dir, mut v) = statistics_view(1, StatisticsPolicy::Visible);
        let mut cfg = Config {
            folder_file_pane: true,
            ..Config::default()
        };
        cfg.folder_columns.statistics_policy = StatisticsPolicy::Visible;
        v.rebuild_visible(&cfg);
        let i = (0..v.items.len()).find(|&i| !v.items[i].is_dir).unwrap();
        // Visible measures nothing during the scan: the preview is the first to.
        assert!(v.items[i].change_stats.is_none() && v.can_reuse_statistics());
        v.cursor = v.visible.iter().position(|&row| row == i);
        let ctx = egui::Context::default();
        let started = Instant::now();
        while !matches!(v.dock, Some((_, Dock::Ready(..)))) {
            assert!(started.elapsed() < Duration::from_secs(20), "never docked");
            v.update_dock(&ctx, &cfg);
            std::thread::sleep(Duration::from_millis(5));
        }
        let landed = v.items[i].change_stats.clone().unwrap();
        assert_eq!(landed.provenance.origin, Origin::Preview);
        assert!(landed.holds_for(&v.items[i], v.statistics_basis()));
        // A preview's value measured under other options is not taken; the listing's is.
        let land = |v: &mut FolderView, basis: Basis| {
            v.items[i].change_stats = None;
            let measured = basis.measured(landed.stats.clone(), &v.items[i], Origin::Preview);
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(Ok((None, Some(Arc::new(measured))))).unwrap();
            v.dock = Some((i, Dock::Loading(rx)));
            v.update_dock(&ctx, &cfg);
            v.items[i].change_stats.clone()
        };
        let mut other = v.dopts.clone();
        other.ignore_case = !other.ignore_case;
        assert_eq!(
            land(&mut v, Basis::of_text(CompareMethod::FullContents, &other)),
            None
        );
        let basis = v.statistics_basis();
        assert_eq!(land(&mut v, basis), Some(landed));
    }

    #[test]
    fn folder_statistics_reused_batch_rejects_mismatched_options_and_stale_sources() {
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        for name in ["a.txt", "b.txt"] {
            std::fs::write(roots[0].join(name), "same\nold\n").unwrap();
            std::fs::write(roots[1].join(name), "same\nnew\n").unwrap();
        }
        let cfg = Config::default();
        let mut v = FolderView::new(
            roots.to_vec(),
            vec!["left".into(), "right".into()],
            Vec::new(),
            "",
            &[],
            &cfg,
        );
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(5));
            v.poll();
        }
        let opts = v.dopts.clone();
        let basis = v.statistics_basis();
        let mut results = v.items.clone();
        for it in &mut results {
            let (_, metric) =
                load_dock_view(it, &roots, &cfg, &opts, Some(basis.method), None).unwrap();
            assert!(metric.is_some());
            it.change_stats = metric;
        }
        // The same values, recorded as measured under other options, another method, or
        // from other sides than the rows list: none is taken.
        let mut mismatch = opts.clone();
        mismatch.ignore_case = !opts.ignore_case;
        let others = [
            Basis {
                options: crate::core::folder_statistics::options_digest(false, &mismatch),
                ..basis
            },
            Basis {
                method: CompareMethod::QuickContents,
                ..basis
            },
        ];
        for other in others {
            assert_ne!(other, basis);
            let elsewhere = results
                .iter()
                .cloned()
                .map(|mut it| {
                    let stats = it.change_stats.take().unwrap().stats.clone();
                    it.change_stats = Some(Arc::new(other.measured(stats, &it, Origin::Preview)));
                    it
                })
                .collect();
            v.accept_reused_statistics(&roots, elsewhere);
            assert!(v.items.iter().all(|it| it.change_stats.is_none()));
        }
        let moved = results
            .iter()
            .cloned()
            .map(|mut it| {
                let stats = it.change_stats.take().unwrap().stats.clone();
                it.change_stats = Some(Arc::new(basis.measured_from(stats, 0, Origin::Preview)));
                it
            })
            .collect();
        v.accept_reused_statistics(&roots, moved);
        assert!(v.items.iter().all(|it| it.change_stats.is_none()));
        std::fs::write(roots[1].join("b.txt"), "different size\n").unwrap();
        v.accept_reused_statistics(&roots, results);
        assert_eq!(
            v.items
                .iter()
                .find(|it| it.name == "a.txt")
                .unwrap()
                .statistics()
                .unwrap()
                .two_way()
                .unwrap()
                .percent(),
            "50%"
        );
        assert!(v
            .items
            .iter()
            .find(|it| it.name == "b.txt")
            .unwrap()
            .change_stats
            .is_none());
    }

    #[test]
    fn folder_statistics_three_way_draws_two_independent_left_aligned_bars() {
        let ctx = egui::Context::default();
        let mut it = item("file", false, [true, true, true], CmpStatus::Different);
        let metric = |changed| ChangeStats {
            unit: Unit::Lines,
            changed,
            total: 100,
            blocks: None,
            breakdown: None,
        };
        it.change_stats = Some(Measured::test(FileStatistics::ThreeWay(Box::new(
            ThreeWayStats {
                left: Some(metric(20)),
                right: Some(metric(75)),
                conflicts: Some(1),
            },
        ))));
        let mut edge = 0.0;
        let mut border = egui::Color32::TRANSPARENT;
        let mut sides = [egui::Color32::TRANSPARENT; 2];
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                border = widgets::pal(ui).border;
                sides = [widgets::side_color(ui, 0, 3), widgets::side_color(ui, 2, 3)];
                ui.allocate_ui_with_layout(
                    vec2(250.0, 26.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        edge = ui.max_rect().left();
                        let colors = theme::colors(false);
                        let style = StatsStyle {
                            method: CompareMethod::FullContents,
                            show_counts: true,
                            stacked: false,
                            colors: &colors,
                            selected: false,
                        };
                        draw_three_way_stats(
                            ui,
                            three_way_metrics(&it, CompareMethod::FullContents),
                            None,
                            &style,
                            String::new,
                        );
                    },
                );
            });
        });
        output.textures_delta.clear();
        let shapes: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(r) if (r.rect.height() - 5.0).abs() < 0.1 => Some(r),
                _ => None,
            })
            .collect();
        let tracks: Vec<_> = shapes.iter().filter(|r| r.fill == border).collect();
        assert_eq!(tracks.len(), 2);
        for (i, fraction) in [0.2, 0.75].into_iter().enumerate() {
            let track = tracks[i].rect;
            let fill = shapes
                .iter()
                .find(|r| r.fill == sides[i] && (r.rect.top() - track.top()).abs() < 0.1)
                .unwrap()
                .rect;
            assert!((track.left() - edge).abs() < 0.1);
            assert!((fill.left() - edge).abs() < 0.1);
            assert!((fill.width() / track.width() - fraction).abs() < 0.01);
        }
        assert!(tracks[0].rect.bottom() < tracks[1].rect.top());
    }

    #[test]
    fn folder_statistics_three_way_labels_narrow_before_they_clip() {
        let labels = [
            "20% / 75% · !1".to_string(),
            "20% / 75%".into(),
            "20%/75%".into(),
        ];
        // Widest first, normal size before small, the shortest truncated as the last resort.
        assert_eq!(fit_label(&labels, |_, _| true), (labels[0].clone(), false));
        assert_eq!(
            fit_label(&labels, |l, _| l.len() < 12),
            (labels[1].clone(), false)
        );
        assert_eq!(
            fit_label(&labels, |l, small| small && !l.contains(' ')),
            (labels[2].clone(), true)
        );
        assert_eq!(fit_label(&labels, |_, _| false), (labels[2].clone(), true));

        let ctx = egui::Context::default();
        let colors = theme::colors(false);
        let metric = |changed| ChangeStats {
            unit: Unit::Lines,
            changed,
            total: 100,
            blocks: None,
            breakdown: None,
        };
        let metrics = (Some(metric(20)), Some(metric(75)), Some(1));
        let mut cells = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                cells.clear();
                for width in [250.0, 90.0, 60.0] {
                    ui.allocate_ui_with_layout(
                        vec2(width, 26.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            cells.push(ui.max_rect());
                            let style = StatsStyle {
                                method: CompareMethod::FullContents,
                                show_counts: true,
                                stacked: false,
                                colors: &colors,
                                selected: false,
                            };
                            draw_three_way_stats(ui, metrics, None, &style, String::new);
                        },
                    );
                }
            });
        });
        output.textures_delta.clear();
        // A truncated galley keeps its whole text and says it was cut.
        let texts: Vec<(String, egui::Rect)> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(t) => {
                    assert!(!t.galley.elided, "{} is cut", t.galley.text());
                    Some((
                        t.galley.text().to_owned(),
                        shape.shape.visual_bounding_rect(),
                    ))
                }
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), cells.len(), "{texts:?}");
        assert_eq!(texts[0].0, "20% / 75% · !1");
        for ((text, rect), cell) in texts.iter().zip(&cells) {
            assert!(!text.contains('…'), "{text} is cut at {cell:?}");
            assert!(text.contains("20%") && text.contains("75%"), "{text}");
            assert!(
                rect.left() >= cell.left() - 0.5 && rect.right() <= cell.right() + 0.5,
                "{text} at {rect:?} leaves {cell:?}"
            );
        }
        assert!(!texts[2].0.contains('!'), "{}", texts[2].0);
    }

    #[test]
    fn folder_statistics_three_way_directory_aggregates_each_side_independently() {
        let mut items = vec![
            item("dir", true, [true; 3], CmpStatus::Different),
            item("a.txt", false, [true; 3], CmpStatus::Different),
            item("b.txt", false, [true; 3], CmpStatus::Different),
        ];
        let metric = |changed, total| ChangeStats {
            unit: Unit::Lines,
            changed,
            total,
            blocks: None,
            breakdown: None,
        };
        for (i, (l, r)) in [
            (metric(2, 10), metric(8, 10)),
            (metric(1, 20), metric(4, 20)),
        ]
        .into_iter()
        .enumerate()
        {
            items[i + 1].parent = Some(0);
            items[i + 1].size = [Some(10); 3];
            items[i + 1].change_stats = Some(Measured::test(FileStatistics::ThreeWay(Box::new(
                ThreeWayStats {
                    left: Some(l),
                    right: Some(r),
                    conflicts: None,
                },
            ))));
        }
        let side = |items: &[DirItem], right| {
            directory_statistics(items, true, CompareMethod::FullContents, 3, right)[0]
        };
        assert_eq!(side(&items, false).unwrap().percent(), "10%");
        assert_eq!(side(&items, true).unwrap().percent(), "40%");
        items[2].change_stats = Some(Measured::test(FileStatistics::ThreeWay(Box::new(
            ThreeWayStats {
                left: Some(metric(1, 20)),
                right: None,
                conflicts: None,
            },
        ))));
        assert_eq!(side(&items, false).unwrap().percent(), "10%");
        assert!(side(&items, true).is_none());
    }

    #[test]
    fn folder_statistics_bars_start_at_the_left_edge_of_each_cell() {
        let ctx = egui::Context::default();
        let colors = theme::colors(false);
        let it = item("file", false, [true, true, false], CmpStatus::Different);
        let mut left_edges = Vec::new();
        let mut border = egui::Color32::TRANSPARENT;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                left_edges.clear();
                border = widgets::pal(ui).border;
                for (width, changed, blocks) in [(220.0, 5, 1), (220.0, 100, 23), (100.0, 25, 1)] {
                    ui.allocate_ui_with_layout(
                        vec2(width, 24.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            left_edges.push(ui.max_rect().left());
                            let style = StatsStyle {
                                method: CompareMethod::FullContents,
                                show_counts: true,
                                stacked: false,
                                colors: &colors,
                                selected: false,
                            };
                            draw_change_stats(
                                ui,
                                &it,
                                ChangeStats {
                                    unit: Unit::Lines,
                                    changed,
                                    total: 100,
                                    blocks: Some(blocks),
                                    breakdown: None,
                                },
                                &style,
                            );
                        },
                    );
                }
            });
        });
        output.textures_delta.clear();
        let bars: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(r) if r.fill == border && (r.rect.height() - 7.0).abs() < 0.1 => {
                    Some(r.rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), left_edges.len());
        for (bar, left) in bars.iter().zip(left_edges) {
            assert!(
                (bar.left() - left).abs() < 0.1,
                "bar {bar:?} must begin at {left}"
            );
        }
    }

    #[test]
    fn folder_statistics_aggregate_directory_content_magnitudes() {
        let mut items = vec![
            item("root", true, [true, true, false], CmpStatus::Different),
            item("nested", true, [true, true, false], CmpStatus::Different),
            item("large", false, [true, true, false], CmpStatus::Different),
            item("small", false, [true, true, false], CmpStatus::Different),
            item("same", false, [true, true, false], CmpStatus::Identical),
        ];
        items[1].parent = Some(0);
        for (i, (changed, total)) in [(10, 100), (1, 1), (0, 9)].into_iter().enumerate() {
            let it = &mut items[i + 2];
            it.parent = Some(if i < 2 { 1 } else { 0 });
            it.size = [Some(total * 10), Some(total * 10), None];
            it.change_stats = Some(Measured::test(FileStatistics::TwoWay(ChangeStats {
                unit: Unit::Lines,
                changed,
                total,
                blocks: None,
                breakdown: None,
            })));
        }
        let stats = |items: &[DirItem], complete| {
            directory_statistics(items, complete, CompareMethod::FullContents, 2, false)
        };
        let metric = stats(&items, true)[0].unwrap();
        assert_eq!((metric.changed, metric.total), (11, 110));
        assert_eq!(metric.percent(), "10%");
        assert_eq!(stats(&items, true)[1].unwrap().percent(), "11%");
        items[4].change_stats = None; // Equal without exact line count: size-weighted fallback.
        let metric = stats(&items, true)[0].unwrap();
        assert_eq!(metric.unit, Unit::FolderMagnitude);
        assert_eq!(metric.percent(), "10%");
        assert!(stats(&items, false)[0].is_none());
        items[3].change_stats = None; // An unknown changed file is not a zero.
        assert!(stats(&items, true)[0].is_none());
        items[3].status = CmpStatus::Error;
        assert!(stats(&items, true)[0].is_none());
    }

    #[test]
    fn metadata_equality_is_not_a_content_metric() {
        let it = item("file", false, [true, true, false], CmpStatus::Identical);
        assert!(displayed_metric(&it, None, CompareMethod::Size, 2).is_none());
        assert_eq!(
            displayed_metric(&it, None, CompareMethod::QuickContents, 2)
                .unwrap()
                .percent(),
            "0%"
        );
        assert!(displayed_metric(&it, None, CompareMethod::DateSize, 2).is_none());
    }

    /// A finished two-way comparison of `files` changed files, half their lines each.
    fn statistics_view(files: usize, policy: StatisticsPolicy) -> (tempfile::TempDir, FolderView) {
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        for i in 0..files {
            std::fs::write(roots[0].join(format!("{i:03}.txt")), "same\nold\n").unwrap();
            std::fs::write(roots[1].join(format!("{i:03}.txt")), "same\nnew\n").unwrap();
        }
        let mut cfg = Config::default();
        cfg.folder_columns.statistics_policy = policy;
        let mut v = FolderView::new(
            roots.to_vec(),
            vec!["left".into(), "right".into()],
            Vec::new(),
            "",
            &[],
            &cfg,
        );
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(5));
            v.poll();
        }
        (dir, v)
    }

    fn finish_statistics(v: &mut FolderView, ctx: &egui::Context) {
        let started = Instant::now();
        while v.statistics_job.is_some() || !v.statistics_queue.rows.is_empty() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "statistics never finished"
            );
            std::thread::sleep(Duration::from_millis(2));
            v.poll_statistics();
            v.pump_statistics(ctx);
        }
    }

    /// Requests `rows` and waits until their first batch runs, which its abort flag is given of:
    /// the tests running beside this one share the workers, and may hold every one of them.
    fn start_request(
        v: &mut FolderView,
        rows: impl IntoIterator<Item = usize>,
        ctx: &egui::Context,
    ) -> Arc<AtomicBool> {
        v.request_statistics(rows, ctx);
        let started = Instant::now();
        while v.statistics_job.is_none() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "no worker came free"
            );
            std::thread::sleep(Duration::from_millis(2));
            v.pump_statistics(ctx);
        }
        v.statistics_job.as_ref().unwrap().abort.clone()
    }

    #[test]
    fn folder_statistics_explicit_requests_queue_rather_than_refuse() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(40, StatisticsPolicy::Manual);
        let rows = v.statistics_candidates();
        assert_eq!(rows.len(), 40);
        assert!(v.items.iter().all(|it| it.change_stats.is_none()));
        start_request(&mut v, rows[..10].to_vec(), &ctx);
        assert!(v.statistics_job.as_ref().is_some_and(|job| job.manual));
        // Asked again while the first batch runs: queued once, never refused or doubled.
        v.request_statistics(rows.clone(), &ctx);
        assert_eq!(v.statistics_request_progress().unwrap().1, 40);
        finish_statistics(&mut v, &ctx);
        assert!(
            v.statistics_request_progress().is_none(),
            "the strip goes away"
        );
        assert!(v.items.iter().all(|it| it
            .statistics()
            .and_then(FileStatistics::two_way)
            .is_some_and(|m| m.percent() == "50%")));
    }

    #[test]
    fn folder_statistics_cancel_keeps_measured_rows_and_pauses_until_resumed() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(40, StatisticsPolicy::Visible);
        let rows = v.statistics_candidates();
        start_request(&mut v, rows, &ctx);
        v.cancel_statistics_request();
        assert!(v.statistics_paused);
        assert!(v.statistics_request_progress().is_none());
        finish_statistics(&mut v, &ctx);
        // What the batch measured before Cancel is valid; nothing is recorded as failed,
        // so a canceled row is measured again later.
        assert!(
            v.items
                .iter()
                .filter(|it| it.change_stats.is_some())
                .count()
                <= STATISTICS_BATCH
        );
        assert!(v.statistics_failures.iter().all(Option::is_none));
        assert_eq!(
            v.statistics_state(),
            Some(tr("folder.stats_paused").to_string())
        );
        assert!(
            v.start_statistics([0], false, &ctx).is_none(),
            "automatic work paused"
        );
        v.resume_statistics();
        assert!(v.statistics_state().is_none());
        let started = Instant::now();
        while v
            .start_statistics(v.statistics_candidates(), false, &ctx)
            .is_none()
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "automatic work resumed"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        finish_statistics(&mut v, &ctx);
    }

    #[test]
    fn folder_statistics_a_new_request_after_cancel_counts_and_measures_afresh() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(40, StatisticsPolicy::Manual);
        let rows = v.statistics_candidates();
        start_request(&mut v, rows.clone(), &ctx);
        v.cancel_statistics_request();
        // Asked again before the canceled batch is collected: its rows are not taken as
        // already measured, and its late completion does not count toward this request.
        v.request_statistics(rows, &ctx);
        assert_eq!(v.statistics_request_progress(), Some((0, 40)));
        finish_statistics(&mut v, &ctx);
        assert!(v.statistics_request_progress().is_none());
        assert!(v.items.iter().all(|it| it.change_stats.is_some()));
    }

    #[test]
    fn folder_statistics_a_failed_recalculation_keeps_a_valid_value() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(2, StatisticsPolicy::Manual);
        let measured = Measured::test(FileStatistics::TwoWay(ChangeStats {
            unit: Unit::ExtractedLines,
            changed: 1,
            total: 8,
            blocks: Some(1),
            breakdown: None,
        }));
        v.items[0].change_stats = Some(measured.clone());
        // As a converted document's Recalculate reports: unsupported, the files unchanged.
        let results = vec![
            (
                0,
                v.items[0].clone(),
                Err(folder::StatisticsFailure::Unsupported),
            ),
            (
                1,
                v.items[1].clone(),
                Err(folder::StatisticsFailure::Unsupported),
            ),
        ];
        v.statistics_job = Some(Box::new(StatisticsJob {
            rows: vec![0, 1],
            manual: true,
            generation: v.statistics_generation,
            request: v.statistics_queue.request,
            ctx: ctx.clone(),
            abort: Arc::new(AtomicBool::new(false)),
            done: Arc::new(AtomicUsize::new(2)),
            handle: Some(std::thread::spawn(move || results)),
        }));
        finish_statistics(&mut v, &ctx);
        assert_eq!(v.items[0].change_stats, Some(measured));
        assert_eq!(v.statistics_failures[0], None);
        assert_eq!(
            v.statistics_failures[1],
            Some(folder::StatisticsFailure::Unsupported)
        );
    }

    #[test]
    fn folder_statistics_three_way_deletions_and_proven_sides_complete_folder_totals() {
        let metric = |changed| ChangeStats {
            unit: Unit::Lines,
            changed,
            total: 10,
            blocks: None,
            breakdown: None,
        };
        let mut items = vec![
            item("dir", true, [true; 3], CmpStatus::Different),
            // Changed on Right only: the scan proved Left equals Base.
            item("a.txt", false, [true; 3], CmpStatus::Different),
            // Deleted on Right, Base to Left measured on request.
            item("b.txt", false, [true, true, false], CmpStatus::Unique),
            // Unreadable, and only on Right: not part of Base to Left.
            item("c.txt", false, [false, false, true], CmpStatus::Error),
        ];
        for it in &mut items[1..] {
            it.parent = Some(0);
            it.size = [Some(10); 3];
        }
        items[1].diff_side = Some(2);
        let left = |items: &[DirItem]| {
            directory_statistics(items, true, CompareMethod::FullContents, 3, false)[0]
        };
        assert!(left(&items).is_none(), "b.txt not measured yet");
        items[2].change_stats = Some(Measured::test(FileStatistics::ThreeWay(Box::new(
            ThreeWayStats {
                left: Some(metric(5)),
                right: None,
                conflicts: None,
            },
        ))));
        assert_eq!(left(&items).unwrap().percent(), "25%");
        assert_eq!(
            three_way_metrics(&items[1], CompareMethod::FullContents).0,
            Some(ChangeStats::verified_equal())
        );
        assert!(three_way_metrics(&items[1], CompareMethod::Size)
            .0
            .is_none());
        assert!(
            directory_statistics(&items, true, CompareMethod::FullContents, 3, true)[0].is_none(),
            "the unreadable Right file still blocks Base to Right"
        );
    }

    #[test]
    fn folder_statistics_of_a_replaced_listing_are_never_published() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(4, StatisticsPolicy::Manual);
        let rows = v.statistics_candidates();
        start_request(&mut v, rows, &ctx);
        // As a new comparison or file operation does, before the batch is collected.
        v.invalidate_statistics();
        while v
            .statistics_job
            .as_ref()
            .is_some_and(|job| !job.handle.as_ref().is_some_and(JoinHandle::is_finished))
        {
            std::thread::sleep(Duration::from_millis(2));
        }
        v.poll_statistics();
        assert!(v.statistics_job.is_none());
        assert!(v.items.iter().all(|it| it.change_stats.is_none()));
    }

    #[test]
    fn folder_statistics_use_the_listed_comparison_options() {
        let (_dir, mut v) = statistics_view(1, StatisticsPolicy::Manual);
        // Chosen for the next comparison: the listed rows were still compared by contents.
        v.set_method(CompareMethod::Size);
        assert_eq!(v.statistics_method(), CompareMethod::FullContents);
        assert_eq!(v.statistics_candidates().len(), 1);
    }

    #[test]
    fn folder_statistics_of_the_cursor_row_are_told_in_the_status_bar() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(2, StatisticsPolicy::Manual);
        let mut cfg = Config::default();
        cfg.folder_columns.statistics_policy = StatisticsPolicy::Manual;
        v.rebuild_visible(&cfg);
        let file = v.visible.iter().position(|&i| !v.items[i].is_dir).unwrap();
        v.cursor = Some(file);
        let changes = tr("col.changes");
        v.update_cursor_statistics(&cfg);
        let detail = v.status_detail();
        assert!(
            detail.contains(&label_value(changes, tr("folder.stats_not_calculated"))),
            "{detail}"
        );
        let rows = v.statistics_candidates();
        v.request_statistics(rows, &ctx);
        v.update_cursor_statistics(&cfg);
        let detail = v.status_detail();
        assert!(
            detail.contains(&label_value(changes, tr("folder.stats_calculating")))
                || detail.contains(&label_value(changes, tr("folder.stats_queued"))),
            "{detail}"
        );
        // Results landing change what it says, with the listing not yet rebuilt.
        let list_gen = v.list_gen;
        finish_statistics(&mut v, &ctx);
        assert_eq!(v.list_gen, list_gen);
        v.update_cursor_statistics(&cfg);
        let detail = v.status_detail();
        assert!(detail.contains(&format!("{changes}: ")), "{detail}");
        assert!(
            detail.contains("50%") && detail.contains("(1/2)"),
            "{detail}"
        );
        // Hidden with the column.
        cfg.folder_columns.changes = false;
        v.update_cursor_statistics(&cfg);
        assert!(!v.status_detail().contains(&format!("{changes}: ")));
    }

    #[test]
    fn folder_statistics_without_folder_totals_keep_folders_of_matching_files() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir_all(root.join("sub")).unwrap();
        }
        std::fs::write(roots[0].join("sub/a.txt"), "same\nold\n").unwrap();
        std::fs::write(roots[1].join("sub/a.txt"), "same\nnew\n").unwrap();
        let mut cfg = Config::default();
        cfg.folder_columns.statistics_policy = StatisticsPolicy::Manual;
        let mut v = FolderView::new(
            roots.to_vec(),
            vec!["left".into(), "right".into()],
            Vec::new(),
            "",
            &[],
            &cfg,
        );
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(5));
            v.poll();
        }
        let rows = v.statistics_candidates();
        v.request_statistics(rows, &ctx);
        finish_statistics(&mut v, &ctx);
        let sub = v.items.iter().position(|it| it.is_dir).unwrap();
        v.rebuild_visible(&cfg);
        assert_eq!(
            v.row_metric(sub).map(ChangeStats::percent).as_deref(),
            Some("50%")
        );
        cfg.folder_columns.directory_changes = false;
        cfg.folder_columns.change_filter = ChangeFilter::Ten;
        v.rebuild_visible(&cfg);
        assert!(
            v.directory_stats.is_empty(),
            "no folder walk when totals are off"
        );
        assert!(v.row_metric(sub).is_none());
        let visible = v.visibility(&cfg);
        assert!(visible[sub], "the folder of a matching file stays listed");
        cfg.folder_columns.change_filter = ChangeFilter::Unknown;
        let visible = v.visibility(&cfg);
        assert!(
            !visible[sub],
            "a folder without a total is not an unknown file"
        );
    }

    #[test]
    fn folder_statistics_end_with_the_tab_and_never_outlive_a_copy() {
        let ctx = egui::Context::default();
        // Closing the tab mid-request stops its worker at the next file.
        let (_dir, mut v) = statistics_view(40, StatisticsPolicy::Manual);
        let rows = v.statistics_candidates();
        let abort = start_request(&mut v, rows, &ctx);
        drop(v);
        assert!(abort.load(Ordering::Relaxed));

        // A copy replaces the files measured: the request ends and late results are dropped.
        let (_dir, mut v) = statistics_view(40, StatisticsPolicy::Manual);
        let mut cfg = Config {
            confirm_operations: false,
            ..Config::default()
        };
        cfg.folder_columns.statistics_policy = StatisticsPolicy::Manual;
        let rows = v.statistics_candidates();
        let abort = start_request(&mut v, rows, &ctx);
        let generation = v.statistics_generation;
        let first = v.items.iter().position(|it| it.name == "000.txt").unwrap();
        v.selected = BTreeSet::from([first]);
        v.request_op_copy(0, 1, &cfg);
        assert!(abort.load(Ordering::Relaxed));
        assert_ne!(v.statistics_generation, generation);
        assert!(v.statistics_queue.rows.is_empty() && v.statistics_queue.total == 0);
        finish_statistics(&mut v, &ctx);
        while v.running.is_some() || v.file_job.is_some() {
            std::thread::sleep(Duration::from_millis(5));
            v.poll();
            v.poll_file_job();
        }
        let copied = v.items.iter().find(|it| it.name == "000.txt").unwrap();
        assert!(
            copied.change_stats.is_none() || copied.status == CmpStatus::Identical,
            "no magnitude of the replaced file survives: {:?}",
            copied.change_stats
        );

        // A refresh while a batch runs: the batch is dropped, the new listing starts unmeasured
        // and the request can be made again.
        let (_dir, mut v) = statistics_view(40, StatisticsPolicy::Manual);
        let rows = v.statistics_candidates();
        let abort = start_request(&mut v, rows, &ctx);
        let generation = v.statistics_generation;
        v.start_compare();
        assert!(abort.load(Ordering::Relaxed));
        assert_ne!(v.statistics_generation, generation);
        assert!(v.statistics_queue.rows.is_empty() && v.statistics_queue.total == 0);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(5));
            v.poll();
        }
        finish_statistics(&mut v, &ctx);
        assert!(v.items.iter().all(|it| it.change_stats.is_none()));
        v.request_statistics(v.statistics_candidates(), &ctx);
        finish_statistics(&mut v, &ctx);
        assert_eq!(
            v.items
                .iter()
                .filter(|it| !it.is_dir && it.change_stats.is_some())
                .count(),
            40
        );
    }

    #[test]
    fn folder_statistics_of_several_tabs_share_the_workers_and_all_finish() {
        let ctx = egui::Context::default();
        let mut views: Vec<_> = (0..6)
            .map(|_| statistics_view(20, StatisticsPolicy::Manual))
            .collect();
        for (_, v) in &mut views {
            v.request_statistics(v.statistics_candidates(), &ctx);
        }
        let started = Instant::now();
        while views
            .iter()
            .any(|(_, v)| v.statistics_job.is_some() || !v.statistics_queue.rows.is_empty())
        {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "never finished"
            );
            std::thread::sleep(Duration::from_millis(2));
            for (_, v) in &mut views {
                v.poll_statistics();
                v.pump_statistics(&ctx);
            }
        }
        for (_, v) in &views {
            assert!(v
                .items
                .iter()
                .filter(|it| !it.is_dir)
                .all(|it| it.change_stats.is_some()));
        }
    }

    #[test]
    fn folder_statistics_never_read_remote_or_metadata_listings() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(3, StatisticsPolicy::Visible);
        v.remote_sides = vec![false, true];
        v.request_statistics(v.statistics_candidates(), &ctx);
        assert!(v.statistics_job.is_none() && v.statistics_queue.rows.is_empty());
        let file = v.items.iter().position(|it| !it.is_dir).unwrap();
        let it = v.items[file].clone();
        assert_eq!(
            v.statistics_reason(&it, file, StatisticsPolicy::Visible),
            tr("folder.stats_remote")
        );
    }

    #[test]
    fn folder_statistics_keep_only_values_measured_under_the_listing() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(3, StatisticsPolicy::Manual);
        let files: Vec<usize> = (0..v.items.len()).filter(|&i| !v.items[i].is_dir).collect();
        assert!(files.iter().all(|&i| v.items[i].change_stats.is_none()));
        let basis = v.statistics_basis();
        // A calculation records itself, under the listing's method and options.
        let started = Instant::now();
        while v.start_statistics([files[0]], true, &ctx).is_none() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "no worker came free"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        finish_statistics(&mut v, &ctx);
        let calculated = v.items[files[0]].change_stats.clone().unwrap();
        assert_eq!(calculated.provenance.origin, Origin::Calculation);
        assert!(calculated.holds_for(&v.items[files[0]], basis));
        // Its tooltip says what measured it; a zero the verdict gives has only the method.
        let stats = calculated.stats.two_way().unwrap();
        let tip = change_tooltip(&v.items[files[0]], stats, CompareMethod::FullContents);
        assert!(
            tip.ends_with(&format!(
                "{} · {}",
                tr("method.full"),
                tr("folder.stats_origin_calculation")
            )),
            "{tip}"
        );
        let mut equal = v.items[files[1]].clone();
        equal.status = CmpStatus::Identical;
        let tip = change_tooltip(
            &equal,
            ChangeStats::verified_equal(),
            CompareMethod::FullContents,
        );
        assert!(tip.ends_with(tr("method.full")), "{tip}");
        // A batch whose values were measured under other options, or from other sides than
        // the rows list, publishes none of them.
        let other = Basis {
            options: basis.options ^ 1,
            ..basis
        };
        let results: Vec<StatisticsResult> = [
            (files[0], other, None),
            (files[1], other, None),
            (files[2], basis, Some(0)),
        ]
        .into_iter()
        .map(|(i, under, source)| {
            let item = v.items[i].clone();
            let stats = calculated.stats.clone();
            let measured = match source {
                Some(source) => under.measured_from(stats, source, Origin::Calculation),
                None => under.measured(stats, &item, Origin::Calculation),
            };
            (i, item, Ok(Arc::new(measured)))
        })
        .collect();
        v.statistics_job = Some(Box::new(StatisticsJob {
            rows: files.clone(),
            manual: true,
            generation: v.statistics_generation,
            request: v.statistics_queue.request,
            ctx: ctx.clone(),
            abort: Arc::new(AtomicBool::new(false)),
            done: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            handle: Some(std::thread::spawn(move || results)),
        }));
        finish_statistics(&mut v, &ctx);
        // Dropped: not a property of the file, so no failure either; a value already
        // measured stays.
        for &i in &files[1..] {
            assert!(v.items[i].change_stats.is_none());
            assert_eq!(v.statistics_failures[i], None);
        }
        assert_eq!(v.items[files[0]].change_stats, Some(calculated));
    }

    #[test]
    fn folder_statistics_take_in_results_at_most_every_quarter_second_while_more_come() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(40, StatisticsPolicy::Manual);
        let mut cfg = Config::default();
        cfg.folder_columns.statistics_policy = StatisticsPolicy::Manual;
        v.update_visible(&ctx, &cfg);
        let files: Vec<usize> = (0..v.items.len()).filter(|&i| !v.items[i].is_dir).collect();
        // Automatic batches, as the rows drawn start them: run to the end and landed.
        let land = |v: &mut FolderView, rows: &[usize]| {
            let started = Instant::now();
            while v.start_statistics(rows.to_vec(), false, &ctx).is_none() {
                assert!(
                    started.elapsed() < Duration::from_secs(60),
                    "no worker came free"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
            while v
                .statistics_job
                .as_ref()
                .is_some_and(|job| !job.handle.as_ref().unwrap().is_finished())
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            v.poll_statistics();
            assert!(v.statistics_job.is_none() && v.statistics_queue.rows.is_empty());
        };
        let base = v.list_gen;
        // A full batch: more will follow. Its results are the first, taken in at once.
        land(&mut v, &files[..STATISTICS_BATCH]);
        assert!(v.statistics_more);
        v.update_visible(&ctx, &cfg);
        assert_eq!(v.list_gen, base + 1, "the first results at once");
        // The next full batch within a quarter second waits, nothing running though it is,
        // and asks to be drawn again when it is due.
        land(&mut v, &files[STATISTICS_BATCH..2 * STATISTICS_BATCH]);
        v.statistics_published = Some(Instant::now());
        let waiting = egui::Context::default();
        let asked = waiting.has_requested_repaint();
        v.update_visible(&waiting, &cfg);
        assert_eq!(
            v.list_gen,
            base + 1,
            "the next within a quarter second waits"
        );
        assert!(v.statistics_publish.is_some());
        assert_ne!(v.totals_epoch, v.statistics_epoch);
        assert!(asked || waiting.has_requested_repaint());
        // Due: taken in.
        v.statistics_published = Some(Instant::now() - STATISTICS_PUBLISH_EVERY);
        v.update_visible(&ctx, &cfg);
        assert_eq!(v.list_gen, base + 2);
        assert_eq!(v.totals_epoch, v.statistics_epoch);
        // A short batch is the last: taken in at once, however recent the one before.
        land(&mut v, &files[2 * STATISTICS_BATCH..]);
        assert!(!v.statistics_more);
        v.statistics_published = Some(Instant::now());
        v.update_visible(&ctx, &cfg);
        assert_eq!(v.list_gen, base + 3);
        assert!(v.statistics_publish.is_none());
        assert!(files.iter().all(|&i| v.items[i].change_stats.is_some()));
        // A new listing starts afresh.
        v.invalidate_statistics();
        assert!(v.statistics_published.is_none() && !v.statistics_more);
    }

    #[test]
    fn folder_statistics_hold_a_sorted_list_still_under_the_pointer() {
        let ctx = egui::Context::default();
        let (_dir, mut v) = statistics_view(3, StatisticsPolicy::Manual);
        let mut cfg = Config::default();
        cfg.folder_columns.statistics_policy = StatisticsPolicy::Manual;
        v.sort = (Col::Changes, false);
        v.update_visible(&ctx, &cfg);
        let names = |v: &FolderView| -> Vec<String> {
            v.visible.iter().map(|&i| v.items[i].name.clone()).collect()
        };
        assert_eq!(names(&v), ["000.txt", "001.txt", "002.txt"]);
        for (i, changed) in [(0, 1), (1, 5), (2, 8)] {
            let file = v
                .items
                .iter()
                .position(|it| it.name == format!("00{i}.txt"));
            v.items[file.unwrap()].change_stats =
                Some(Measured::test(FileStatistics::TwoWay(ChangeStats {
                    unit: Unit::Lines,
                    changed,
                    total: 10,
                    blocks: Some(1),
                    breakdown: None,
                })));
        }
        // A batch lands while the pointer is over the list: the rows hold still, while the
        // folder totals follow.
        v.statistics_publish = Some(Instant::now());
        v.statistics_epoch += 1;
        v.list_hovered = true;
        v.update_visible(&ctx, &cfg);
        assert_eq!(names(&v), ["000.txt", "001.txt", "002.txt"]);
        assert_eq!(v.totals_epoch, v.statistics_epoch);
        // Once the results stop coming, they are sorted in.
        v.statistics_publish = Some(Instant::now() - STATISTICS_SETTLE);
        v.update_visible(&ctx, &cfg);
        assert_eq!(names(&v), ["002.txt", "001.txt", "000.txt"]);
        // Or at once when the pointer is elsewhere; another sort is never held.
        v.sort = (Col::Changes, true);
        v.view_key = None;
        v.update_visible(&ctx, &cfg);
        v.statistics_publish = Some(Instant::now());
        v.list_hovered = false;
        v.sort = (Col::Changes, false);
        v.update_visible(&ctx, &cfg);
        assert_eq!(names(&v), ["002.txt", "001.txt", "000.txt"]);
        v.sort = (Col::Name, true);
        v.list_hovered = true;
        v.statistics_publish = Some(Instant::now());
        v.update_visible(&ctx, &cfg);
        assert!(v.statistics_publish.is_none());
    }

    #[test]
    fn folder_statistics_sort_unknown_values_last_in_either_direction() {
        let (_dir, mut v) = statistics_view(5, StatisticsPolicy::Manual);
        let files: Vec<usize> = (0..v.items.len()).filter(|&i| !v.items[i].is_dir).collect();
        assert_eq!(files.len(), 5);
        let metric = |changed, total| {
            Some(Measured::test(FileStatistics::TwoWay(ChangeStats {
                unit: Unit::Lines,
                changed,
                total,
                blocks: Some(changed),
                breakdown: None,
            })))
        };
        // 000: 10%, 001: unknown, 002: 80%, 003: 1/3, 004: unknown.
        v.items[files[0]].change_stats = metric(1, 10);
        v.items[files[2]].change_stats = metric(8, 10);
        v.items[files[3]].change_stats = metric(1, 3);
        let names = |v: &FolderView| -> Vec<String> {
            let mut order = files.clone();
            order.sort_by(|&a, &b| v.cmp_items(a, b, &BTreeMap::new()));
            order.iter().map(|&i| v.items[i].name.clone()).collect()
        };
        v.sort = (Col::Changes, true);
        assert_eq!(
            names(&v),
            ["000.txt", "003.txt", "002.txt", "001.txt", "004.txt"]
        );
        v.sort = (Col::Changes, false);
        assert_eq!(
            names(&v),
            ["002.txt", "003.txt", "000.txt", "001.txt", "004.txt"]
        );
        // By count as well: unknown counts are neither zero nor first.
        v.sort = (Col::ChangeCount, false);
        assert_eq!(
            names(&v),
            ["002.txt", "000.txt", "003.txt", "001.txt", "004.txt"]
        );
        v.sort = (Col::ChangeCount, true);
        assert_eq!(&names(&v)[3..], ["001.txt", "004.txt"]);
    }

    #[test]
    fn folder_statistics_bar_segments_never_overflow_or_vanish() {
        let mut seed = 0x1234_5678_9abc_def1_u64;
        let mut next = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        for case in 0..2000 {
            let parts: Vec<u64> = (0..3).map(|_| next(4) * next(1000)).collect();
            let total = parts.iter().sum::<u64>() + next(5000);
            let width = 12.0 + next(120) as f32;
            let widths = bar_widths(&parts, total, width);
            assert!(
                widths.iter().sum::<f32>() <= width + 1e-3,
                "case {case}: {widths:?}"
            );
            for (&n, &w) in parts.iter().zip(&widths) {
                assert!(w >= 0.0, "case {case}");
                if total > 0 && n == 0 {
                    assert_eq!(w, 0.0, "case {case}: nothing drawn for nothing");
                }
                if total > 0 && n > 0 {
                    assert!(w >= 0.99, "case {case}: {parts:?} of {total} → {widths:?}");
                }
            }
        }
    }

    #[test]
    fn folder_statistics_explain_each_unmeasured_state() {
        let (_dir, v) = statistics_view(1, StatisticsPolicy::Manual);
        let reason = |it: &DirItem| v.statistics_reason(it, usize::MAX, StatisticsPolicy::Manual);
        let one_sided = item("a", false, [true, false, false], CmpStatus::Different);
        assert_eq!(reason(&one_sided), tr("folder.stats_one_sided"));
        let (_dir3, three) = {
            let dir = tempfile::tempdir().unwrap();
            let roots: Vec<_> = ["l", "b", "r"].iter().map(|s| dir.path().join(s)).collect();
            for root in &roots {
                std::fs::create_dir(root).unwrap();
            }
            let view = FolderView::new(
                roots,
                vec!["l".into(), "b".into(), "r".into()],
                Vec::new(),
                "",
                &[],
                &Config::default(),
            );
            (dir, view)
        };
        let no_base = item("a", false, [true, false, true], CmpStatus::Unique);
        assert_eq!(
            three.statistics_reason(&no_base, usize::MAX, StatisticsPolicy::Manual),
            tr("folder.stats_no_base")
        );
        let mut changed = item("a", false, [true, true, false], CmpStatus::Different);
        changed.size = [Some(10), Some(10), None];
        assert_eq!(reason(&changed), tr("folder.stats_not_calculated"));
        changed.size[1] = Some(u64::MAX);
        let over = reason(&changed);
        assert!(over.contains("50000"), "names the limit: {over}");
        changed.size[1] = None;
        assert_eq!(reason(&changed), tr("folder.stats_limit"), "size unknown");
        let error = item("a", false, [true, true, false], CmpStatus::Error);
        assert_eq!(reason(&error), tr("folder.stats_read_failed"));
        let reason = directory_reason(&v.items, 0, 2, CompareMethod::Size, true);
        assert!(reason.contains(tr(CompareMethod::Size.key())), "{reason}");
    }

    #[test]
    fn folder_statistics_directory_reason_counts_measured_files() {
        let mut items = vec![
            item("dir", true, [true, true, false], CmpStatus::Different),
            item("a", false, [true, true, false], CmpStatus::Different),
            item("b", false, [true, true, false], CmpStatus::Different),
            item("c", false, [true, true, false], CmpStatus::Error),
            item("empty", true, [true, true, false], CmpStatus::Identical),
        ];
        items[0].children = vec![1, 2, 3];
        for it in &mut items[1..4] {
            it.parent = Some(0);
        }
        items[1].change_stats = Some(Measured::test(FileStatistics::TwoWay(
            ChangeStats::verified_equal(),
        )));
        let reason = directory_reason(&items, 0, 2, CompareMethod::FullContents, true);
        assert!(reason.starts_with(&trf(
            "folder.stats_partial",
            &[("done", "1".into()), ("total", "2".into())]
        )));
        assert!(reason.contains(&trf("folder.stats_partial_failed", &[("n", "1".into())])));
        assert_eq!(
            directory_reason(&items, 4, 2, CompareMethod::FullContents, true),
            tr("folder.stats_no_files")
        );
        assert_eq!(
            directory_reason(&items, 0, 2, CompareMethod::FullContents, false),
            tr("folder.stats_dir_incomplete")
        );
    }

    #[test]
    fn folder_statistics_directory_conflicts_are_unknown_unless_every_file_is_known() {
        let three = |conflicts| {
            Some(Measured::test(FileStatistics::ThreeWay(Box::new(
                ThreeWayStats {
                    left: None,
                    right: None,
                    conflicts,
                },
            ))))
        };
        let mut items = vec![
            item("dir", true, [true; 3], CmpStatus::Different),
            item("a", false, [true; 3], CmpStatus::Different),
            item("b", false, [true; 3], CmpStatus::Different),
            item("same", false, [true; 3], CmpStatus::Identical),
            item("added", false, [true, false, false], CmpStatus::Different),
        ];
        for it in &mut items[1..] {
            it.parent = Some(0);
        }
        items[1].change_stats = three(Some(2));
        items[2].change_stats = three(Some(1));
        assert_eq!(directory_conflicts(&items, true)[0], Some(3));
        assert_eq!(directory_conflicts(&items, false)[0], None);
        items[2].change_stats = three(None);
        assert_eq!(
            directory_conflicts(&items, true)[0],
            None,
            "unknown is not zero"
        );
        items[2].change_stats = three(Some(1));
        items[4].exists = [true, false, true];
        assert_eq!(
            directory_conflicts(&items, true)[0],
            None,
            "added on both sides"
        );
    }

    #[test]
    fn folder_statistics_tiny_changes_stay_visible_without_overflowing() {
        assert_eq!(bar_widths(&[0], 100, 64.0), vec![0.0]);
        assert_eq!(bar_widths(&[1], 1_000_000, 64.0), vec![1.0]);
        assert_eq!(bar_widths(&[50], 100, 64.0), vec![32.0]);
        let parts = bar_widths(&[1, 1, 998], 1000, 64.0);
        assert!(parts.iter().all(|&w| w >= 0.99), "{parts:?}");
        assert!(parts.iter().sum::<f32>() <= 64.0 + 1e-3, "{parts:?}");
        assert_eq!(bar_widths(&[5], 0, 64.0), vec![0.0]);
    }

    #[test]
    fn folder_statistics_worker_permits_bound_concurrency_and_release_on_drop() {
        let count = AtomicUsize::new(0);
        let a = StatisticsPermit::try_acquire(&count, 2).unwrap();
        let b = StatisticsPermit::try_acquire(&count, 2).unwrap();
        assert!(StatisticsPermit::try_acquire(&count, 2).is_none());
        drop(a);
        let c = StatisticsPermit::try_acquire(&count, 2).unwrap();
        drop(b);
        drop(c);
        assert_eq!(count.load(Ordering::Acquire), 0);
    }

    /// In-memory aggregate only; separate from disk scan and interactive frame benchmarks.
    #[test]
    #[ignore = "manual timing benchmark"]
    fn folder_statistics_benchmark_large_tree() {
        for files in [10_000usize, 100_000] {
            let metric = Measured::test(FileStatistics::TwoWay(ChangeStats {
                unit: Unit::Lines,
                changed: 1,
                total: 10,
                blocks: Some(1),
                breakdown: None,
            }));
            let mut items = vec![item(
                "root",
                true,
                [true, true, false],
                CmpStatus::Different,
            )];
            for group in 0..files / 100 {
                let parent = items.len();
                let mut dir = item(
                    &format!("dir-{group}"),
                    true,
                    [true, true, false],
                    CmpStatus::Different,
                );
                dir.parent = Some(0);
                items.push(dir);
                for file in 0..100 {
                    let mut it = item(
                        &format!("f-{file}"),
                        false,
                        [true, true, false],
                        CmpStatus::Different,
                    );
                    it.parent = Some(parent);
                    it.size = [Some(100), Some(100), None];
                    it.change_stats = Some(metric.clone());
                    items.push(it);
                }
            }
            let mut times = Vec::new();
            for _ in 0..10 {
                let at = Instant::now();
                let stats =
                    directory_statistics(&items, true, CompareMethod::FullContents, 2, false);
                times.push(at.elapsed());
                assert_eq!(stats[0].unwrap().percent(), "10%");
                std::hint::black_box(stats);
            }
            times.sort();
            let temporary_bytes = items.len()
                * (std::mem::size_of::<DirectoryMagnitude>()
                    + std::mem::size_of::<Option<ChangeStats>>());
            println!(
                "{files} files: median {:.3} ms, max {:.3} ms; aggregate arrays {} bytes",
                times[5].as_secs_f64() * 1000.0,
                times[9].as_secs_f64() * 1000.0,
                temporary_bytes
            );
        }
    }

    #[test]
    fn folder_statistics_preferences_migrate_and_filter_exact_ratios() {
        use crate::config::FolderColumns;
        assert!(FolderColumns::default().changes);
        let saved: FolderColumns =
            serde_json::from_str(r#"{"result":true,"sizes":false}"#).unwrap();
        assert!(!saved.changes, "keep an existing layout");
        assert!(!saved.sizes);
        let metric = ChangeStats {
            unit: Unit::Lines,
            changed: 99,
            total: 1000,
            blocks: Some(1),
            breakdown: None,
        };
        assert!(ChangeFilter::Nonzero.matches(Some(metric)));
        assert!(!ChangeFilter::Ten.matches(Some(metric)));
        assert!(ChangeFilter::Unknown.matches(None));
        assert!(!ChangeFilter::Fifty.matches(None));
        let range = ChangeFilter::Range { min: 5, max: 10 };
        assert!(range.matches(Some(metric)));
        assert!(!ChangeFilter::Range { min: 10, max: 100 }.matches(Some(metric)));
        assert!(!range.matches(None));
        assert_eq!(
            serde_json::from_str::<ChangeFilter>(&serde_json::to_string(&range).unwrap()).unwrap(),
            range
        );
        assert!(ChangeFilter::Range { min: 0, max: 0 }.matches(Some(ChangeStats::verified_equal())));
        let inverted = ChangeFilter::Range { min: 10, max: 5 };
        assert!(
            inverted.matches(Some(metric)),
            "an inverted range keeps its bounds"
        );
        assert_eq!(inverted.label(), "5–10%");
    }

    #[test]
    fn paired_files_resolve_independently_and_a_missing_file_disables_the_pair() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let roots = dirs.map(|dir| (dir.path().to_owned(), dir));
        let left = roots[0].0.join("old.txt");
        let right = roots[1].0.join("new.txt");
        std::fs::write(&left, "old version").unwrap();
        std::fs::write(&right, "new version").unwrap();
        let paths: Vec<_> = roots.iter().map(|(path, _)| path.clone()).collect();
        let mut view = FolderView::new(
            paths,
            vec!["Left".into(), "Right".into()],
            Vec::new(),
            "",
            &[],
            &Config::default(),
        );
        while view.running.is_some() {
            std::thread::sleep(Duration::from_millis(2));
            view.poll();
        }
        let selected = (0..view.items.len()).collect();
        let pair = view.selected_pair(&selected).unwrap();
        assert_eq!(pair, ["old.txt", "new.txt"]);
        let Some(FolderAction::OpenPair { paths, .. }) = view.open_pair(&pair) else {
            panic!("the pair should open");
        };
        assert_eq!(paths, [left, right.clone()]);
        std::fs::remove_file(right).unwrap();
        assert!(view.open_pair(&pair).is_none());
    }

    #[test]
    fn counts_follow_what_is_listed() {
        let items = [
            // 3-way: on Left and Right, missing from Middle: differs, as the filters treat it.
            item("two.txt", false, [true, false, true], CmpStatus::Unique),
            item("left.txt", false, [true, false, false], CmpStatus::Unique),
            // Left over after Stop.
            item(
                "later.txt",
                false,
                [true, true, true],
                CmpStatus::NotCompared,
            ),
            // A folder on Left only that was not scanned.
            item("old", true, [true, false, false], CmpStatus::Unique),
            // A folder of a compare that is not recursive: listed, but not different.
            item("sub", true, [true, true, true], CmpStatus::NotCompared),
        ];
        let (_, total) = Tally::of(&items, 3);
        assert_eq!(total.different, 2);
        assert_eq!(total.only, [2, 0, 0]);
        assert_eq!((total.unknown, total.all()), (1, 5));
        assert_eq!(only_side(&items[0], 3), None);
        assert_eq!(only_side(&items[1], 3), Some(0));
    }

    #[test]
    fn results_sort_their_numbers_by_value() {
        use std::cmp::Ordering::*;
        assert_eq!(cmp_numeric("2 different", "10 different"), Less);
        assert_eq!(cmp_numeric("3 different · 1", "3 different · 01"), Equal);
        assert_eq!(cmp_numeric("Different", "Identical"), Less);
        assert_eq!(cmp_numeric("9", "9 · 2"), Less);
        assert_eq!(cmp_numeric("12 個不同", "3 個不同"), Greater);
    }

    #[test]
    fn the_newer_side_allows_for_the_time_tolerance() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut it = item("a.txt", false, [true, true, false], CmpStatus::Different);
        it.mtime = [Some(t), Some(t + Duration::from_secs(3600)), None];
        assert_eq!(newer_side(&it, 2, 2), Some(1));
        assert_eq!(newer_side(&it, 2, 3600), None);
    }

    #[test]
    fn saved_folder_rules_apply_to_initial_scan_refresh_and_reports() {
        use crate::core::review::{self, Capture};
        let source = tempfile::tempdir().unwrap();
        let roots: Vec<PathBuf> = ["left", "right"]
            .iter()
            .map(|p| source.path().join(p))
            .collect();
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        for (name, left, right) in [
            (
                "lines.txt",
                "timestamp=one\nkeep\n",
                "timestamp=two\nkeep\n",
            ),
            ("sub.txt", "value=123\n", "value=456\n"),
            (
                "blocks.txt",
                "begin\nold\nend\nkeep\n",
                "begin\nnew\nend\nkeep\n",
            ),
        ] {
            std::fs::write(roots[0].join(name), left).unwrap();
            std::fs::write(roots[1].join(name), right).unwrap();
        }
        let options = DiffOptions {
            line_filters_enabled: true,
            line_filters: vec!["^timestamp=".into()],
            substitutions_enabled: true,
            substitutions: vec![("value=\\d+".into(), "value=constant".into())],
            block_filters_enabled: true,
            block_filters: vec![("^begin$".into(), "^end$".into())],
            ..Default::default()
        };
        let folder = FolderOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &folder,
            dopts: &options,
            progress: &Progress::default(),
        }
        .run();
        assert!(items.iter().all(|i| i.status == CmpStatus::Identical));
        let output = tempfile::tempdir().unwrap();
        let path = output.path().join("rules.oxmreview");
        review::save(
            &path,
            Capture {
                roots: &roots,
                labels: &["Left".into(), "Right".into()],
                items: &items.iter().collect::<Vec<_>>(),
                options: &options,
                folder: &folder,
                filter: "*.txt",
                notes: &BTreeMap::new(),
            },
        )
        .unwrap();
        drop(source);
        let cfg = Config::default();
        let mut view = FolderView::from_review(review::load(&path).unwrap(), &cfg);
        let wait = |v: &mut FolderView| {
            let start = Instant::now();
            while v.running.is_some() {
                assert!(start.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(5));
                v.poll();
            }
        };
        wait(&mut view);
        assert_eq!(view.dopts, options);
        assert_eq!(view.items.len(), 3);
        assert!(view.items.iter().all(|i| i.status == CmpStatus::Identical));
        assert_eq!(view.diffs_source(&cfg).dopts, options);
        view.refresh(&cfg, &[]);
        wait(&mut view);
        assert_eq!(view.dopts, options);
        assert!(view.items.iter().all(|i| i.status == CmpStatus::Identical));
    }

    #[test]
    fn extracted_sides_are_read_only_in_all_differences() {
        let cfg = Config::default();
        let left = tempfile::tempdir().unwrap();
        let extracted = tempfile::tempdir().unwrap();
        std::fs::write(left.path().join("a.txt"), "x\n").unwrap();
        std::fs::write(extracted.path().join("a.txt"), "y\n").unwrap();
        let roots = vec![left.path().to_path_buf(), extracted.path().to_path_buf()];
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let mut v = FolderView::new(roots, display, vec![extracted], "", &[], &cfg);
        let wait = |v: &mut FolderView| {
            while v.running.is_some() {
                std::thread::sleep(Duration::from_millis(10));
                v.poll();
            }
        };
        wait(&mut v);
        assert_eq!(v.read_only, [false, true]);
        let src = v.diffs_source(&cfg);
        assert_eq!(src.read_only, [false, true]);
        assert_eq!(src.items.len(), 1);
        assert!(!src.stopped);
    }

    #[test]
    fn archive_sides_are_writable_and_save_repacks_them() {
        use std::io::Write;
        let cfg = Config::default();
        let left = tempfile::tempdir().unwrap();
        std::fs::write(left.path().join("a.txt"), "x\n").unwrap();

        let work = tempfile::tempdir().unwrap();
        let zip_path = work.path().join("right.zip");
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        zw.start_file("a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"y\n").unwrap();
        zw.finish().unwrap();

        let extracted = archive::extract_to_temp(&zip_path).unwrap();
        let roots = vec![left.path().to_path_buf(), extracted.path().to_path_buf()];
        let display = vec![
            left.path().display().to_string(),
            zip_path.display().to_string(),
        ];
        let mut v = FolderView::new(roots, display, vec![extracted], "", &[], &cfg);
        let wait = |v: &mut FolderView| {
            while v.running.is_some() {
                std::thread::sleep(Duration::from_millis(10));
                v.poll();
            }
        };
        wait(&mut v);

        // Unlike a non-archive extracted copy, this side is writable, and the real archive
        // file is tracked as its save target.
        assert_eq!(v.read_only, [false, false]);
        assert!(!v.is_archive_side(0));
        assert!(v.is_archive_side(1));
        assert!(!v.has_archive_changes());

        // Edit the extracted copy directly, as saving a file tab opened from it would.
        std::fs::write(v.roots[1].join("a.txt"), "edited\n").unwrap();
        v.mark_archive_dirty(1);
        assert!(v.has_archive_changes());
        assert_eq!(v.save_archives().1, Vec::<String>::new());
        assert!(!v.has_archive_changes());

        let after = archive::extract_to_temp(&zip_path).unwrap();
        assert_eq!(
            std::fs::read_to_string(after.path().join("a.txt")).unwrap(),
            "edited\n"
        );

        // A side fetched from a server is marked edited by what writes into it, and only it.
        v.set_remote_side(0);
        assert!(v.is_remote_side(0) && !v.is_remote_side(1));
        assert!(!v.has_remote_changes());
        v.mark_remote_dirty(1);
        assert!(!v.has_remote_changes());
        v.mark_archives_dirty();
        assert!(v.has_remote_changes());
        assert!(v.take_remote_dirty(0));
        assert!(!v.take_remote_dirty(0));
        assert!(!v.has_remote_changes());
    }

    /// A zip holding one `a.txt`, under `name` in `dir`, inside a zip of that name when
    /// `inside` is given, extracted.
    fn nested_zip(dir: &Path, name: &str, inside: &str) -> (PathBuf, tempfile::TempDir) {
        let mut inner = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        inner
            .start_file("a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut inner, b"old\n").unwrap();
        let outer = dir.join(name);
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&outer).unwrap());
        zw.start_file(inside, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zw, &inner.finish().unwrap().into_inner()).unwrap();
        zw.finish().unwrap();
        let outer_copy = archive::extract_to_temp(&outer).unwrap();
        (outer_copy.path().join(inside), outer_copy)
    }

    /// The archive side of a folder compare of `path` with an empty folder.
    fn archive_side(path: &Path, left: &Path, cfg: &Config) -> FolderView {
        let extracted = archive::extract_to_temp(path).unwrap();
        let roots = vec![left.to_path_buf(), extracted.path().to_path_buf()];
        let display = vec![left.display().to_string(), path.display().to_string()];
        FolderView::new(roots, display, vec![extracted], "", &[], cfg)
    }

    /// A signed package, and an archive inside an extracted signed package, can't be
    /// written back, so their sides open read-only.
    #[test]
    fn archives_that_cannot_be_written_back_open_read_only() {
        let cfg = Config::default();
        let left = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let apk = work.path().join("app.apk");
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&apk).unwrap());
        zw.start_file("classes.dex", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.finish().unwrap();
        let (nested, _outer) = nested_zip(work.path(), "outer.apk", "inner.zip");

        for path in [apk, nested] {
            let v = archive_side(&path, left.path(), &cfg);
            assert_eq!(v.read_only, [false, true], "{}", path.display());
            assert!(!v.is_archive_side(1));
        }
    }

    /// A `.tar.xz` side and a side of a zip inside an extracted zip can be edited; saving
    /// the nested one writes the outer zip too.
    #[test]
    fn a_tar_xz_and_a_nested_archive_open_editable() {
        let cfg = Config::default();
        let left = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let txz = work.path().join("a.tar.xz");
        let mut tar = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(3);
        h.set_mode(0o644);
        tar.append_data(&mut h, "a.txt", &b"abc"[..]).unwrap();
        let mut xz = Vec::new();
        lzma_rs::xz_compress(&mut tar.into_inner().unwrap().as_slice(), &mut xz).unwrap();
        std::fs::write(&txz, xz).unwrap();
        let mut v = archive_side(&txz, left.path(), &cfg);
        assert_eq!(v.read_only, [false, false]);
        assert!(v.is_archive_side(1));
        // Slow to compress, it is left for the app to write on another thread.
        std::fs::write(v.roots[1].join("a.txt"), "xz\n").unwrap();
        v.mark_archive_dirty(1);
        assert_eq!(v.save_archives(), (Vec::new(), Vec::new()));
        let slow = v.slow_archives();
        assert_eq!(slow.len(), 1);
        let (s, src, root) = slow.into_iter().next().unwrap();
        let written = archive::repack_all(&src, &root).map_err(|e| e.to_string());
        v.archive_repacked(s, written);
        assert!(!v.has_archive_changes());
        assert_eq!(v.take_written(), std::slice::from_ref(&txz));

        let (nested, _outer) = nested_zip(work.path(), "outer.zip", "inner.zip");
        let mut v = archive_side(&nested, left.path(), &cfg);
        assert_eq!(v.read_only, [false, false]);
        assert!(v.is_archive_side(1));
        std::fs::write(v.roots[1].join("a.txt"), "new\n").unwrap();
        v.mark_archive_dirty(1);
        let outer = work.path().join("outer.zip");
        assert_eq!(v.save_archives(), (vec![nested, outer.clone()], Vec::new()));
        assert_eq!(v.take_written().len(), 2);
        let outer_after = archive::extract_to_temp(&outer).unwrap();
        let inner_after = archive::extract_to_temp(&outer_after.path().join("inner.zip")).unwrap();
        assert_eq!(
            std::fs::read_to_string(inner_after.path().join("a.txt")).unwrap(),
            "new\n"
        );
    }

    #[test]
    fn reports_that_hide_folder_paths_hide_them_in_review_notes_too() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(a.path().join("a.txt"), "old\n").unwrap();
        std::fs::write(b.path().join("a.txt"), "new\n").unwrap();
        let mut cfg = Config::default();
        let roots = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        let right = b.path().display().to_string();
        v.notes
            .insert("a.txt".into(), format!("checked against {right}"));
        v.workspace.entries.insert(
            "a.txt".into(),
            crate::core::review_state::Decision {
                comment: "workspace decision metadata".into(),
                ..Default::default()
            },
        );
        cfg.report_hide_paths = true;
        for html in [
            v.report(ReportFormat::Html, &cfg),
            v.report_with_diffs_job(&cfg)(),
            v.slideshow_job(&cfg)(),
        ] {
            assert!(html.contains("checked against"));
            assert!(!html.contains(&right));
            assert!(!html.contains("review-summary"));
            assert!(!html.contains("workspace decision metadata"));
        }
        assert!(v
            .report(ReportFormat::Xml, &cfg)
            .contains("<review-summary"));
        cfg.report_hide_paths = false;
        assert!(v.slideshow_job(&cfg)().contains(&crate::core::report::esc(&right)));
    }

    #[test]
    fn a_comparison_that_breaks_off_shows_an_error() {
        let cfg = Config::default();
        let roots = ["samples/left", "samples/right"]
            .map(PathBuf::from)
            .to_vec();
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        v.running.take().unwrap().handle.join().unwrap();
        v.running = Some(Running {
            progress: Arc::new(Progress::live()),
            handle: std::thread::spawn(|| panic!("comparison broke off")),
            started: Instant::now(),
            started_at: std::time::SystemTime::now(),
            updated: Instant::now(),
        });
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        assert_eq!(v.outcome(), Outcome::Error);
        assert!(v.status_line().ends_with(tr("status.error")));
        assert!(v.diffs_source(&cfg).stopped);
    }

    #[test]
    fn steps_through_files_with_differences_in_display_order() {
        let cfg = Config::default();
        let roots = ["samples/left", "samples/right"]
            .map(PathBuf::from)
            .to_vec();
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        let order = v.display_order(&cfg, true);
        let differs: Vec<String> = order
            .iter()
            .map(|&i| &v.items[i])
            .filter(|it| !it.is_dir && it.status == CmpStatus::Different)
            .map(|it| it.rel_path())
            .collect();
        assert!(differs.len() >= 3, "{differs:?}");
        assert!(!differs.iter().any(|r| r == "same.txt"));
        assert!(!differs.iter().any(|r| r.ends_with("badge.png")));

        let mut walked = vec![differs[0].clone()];
        while let Some(i) = v.adjacent_different_file(&cfg, walked.last().unwrap(), true) {
            walked.push(v.items[i].rel_path());
        }
        assert_eq!(walked, differs);
        let mut back = vec![differs.last().unwrap().clone()];
        while let Some(i) = v.adjacent_different_file(&cfg, back.last().unwrap(), false) {
            back.push(v.items[i].rel_path());
        }
        back.reverse();
        assert_eq!(back, differs);

        let nested = order
            .iter()
            .copied()
            .find(|&i| v.items[i].parent.is_some() && !v.items[i].is_dir)
            .expect("a file inside a folder");
        let Some(FolderAction::OpenFiles { rel, .. }) = v.reveal_and_open(nested, &cfg) else {
            panic!("expected files to open");
        };
        assert_eq!(rel, v.items[nested].rel_path());
        assert_eq!(v.cursor.map(|c| v.visible[c]), Some(nested));
    }

    /// Next, previous, and first, with the file pane on, leave a file that is missing on a
    /// side without comparing it.
    #[test]
    fn stepping_from_a_file_missing_on_one_side_does_not_compare_it() {
        let dir = tempfile::tempdir().unwrap();
        for side in ["left", "right"] {
            std::fs::create_dir_all(dir.path().join(side)).unwrap();
        }
        for (side, text) in [("left", "x\n"), ("right", "y\n")] {
            for name in ["a.txt", "c.txt"] {
                std::fs::write(dir.path().join(side).join(name), text).unwrap();
            }
        }
        std::fs::write(dir.path().join("left").join("b.txt"), "only\n").unwrap();
        std::fs::write(dir.path().join("left").join("b.png"), "png").unwrap();
        std::fs::write(dir.path().join("left").join("pic.png"), b"\x89PNG\r\nleft").unwrap();
        std::fs::write(
            dir.path().join("right").join("pic.png"),
            b"\x89PNG\r\nright",
        )
        .unwrap();
        let roots = vec![dir.path().join("left"), dir.path().join("right")];
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let cfg = Config {
            folder_file_pane: true,
            ..Config::default()
        };
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        v.rebuild_visible(&cfg);
        let at = |v: &FolderView| v.cursor_item().map(|i| v.items[i].rel_path());
        let docked = |v: &FolderView| v.dock_land.map(|l| v.items[l.item].rel_path());
        let find =
            |v: &FolderView, rel: &str| v.items.iter().position(|it| it.rel_path() == rel).unwrap();
        let b = find(&v, "b.txt");
        assert!(v.dock_view(b, &cfg).is_none());
        assert_eq!(
            v.dock_note(b),
            trf("status.only", &[("side", tr("side.left").into())])
        );
        assert!(v.dock_view(find(&v, "b.png"), &cfg).is_none());
        // Corrupt image bytes fail to load as a preview (open the pair in a tab instead).
        let pic = find(&v, "pic.png");
        assert!(v.dock_view(pic, &cfg).is_none());

        v.select_rel("b.txt", &cfg);
        v.step_diff(true, &cfg);
        assert_eq!(at(&v).as_deref(), Some("c.txt"));
        assert_eq!(docked(&v).as_deref(), Some("c.txt"));

        v.select_rel("b.png", &cfg);
        v.step_diff(false, &cfg);
        assert_eq!(at(&v).as_deref(), Some("a.txt"));
        assert_eq!(docked(&v).as_deref(), Some("a.txt"));

        v.select_rel("b.txt", &cfg);
        v.edge_diff(true, &cfg);
        assert_eq!(at(&v).as_deref(), Some("a.txt"));
        assert_eq!(docked(&v).as_deref(), Some("a.txt"));
        // A docked compare remembers its drawer apart from the text tabs', in its shorter pane.
        let DockView::Text(text) = v.dock_view(find(&v, "a.txt"), &cfg).unwrap() else {
            panic!("expected a text preview");
        };
        let empty = || crate::core::text::TextDoc::from_text(None, "");
        let tab = TextView::new(vec![empty(), empty()], &cfg);
        assert_ne!(text.drawer_memory, tab.drawer_memory);
    }

    #[test]
    fn open_all_in_tabs_takes_the_files_the_list_shows_in_its_order() {
        use crate::core::review_state::{Decision, Standing, State};
        let dir = tempfile::tempdir().unwrap();
        for (side, text) in [("left", "x\n"), ("right", "y\n")] {
            for f in ["b.txt", "a.txt", "sub/c.txt"] {
                let path = dir.path().join(side).join(f);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            std::fs::write(dir.path().join(side).join("same.txt"), "s").unwrap();
        }
        let roots = vec![dir.path().join("left"), dir.path().join("right")];
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let cfg = Config::default();
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        v.rebuild_visible(&cfg);
        let listed = |v: &FolderView| -> Vec<String> {
            match v.diff_tabs_action(&cfg) {
                Some(FolderAction::OpenDiffTabs { files, more: _ }) => files
                    .into_iter()
                    .map(|f| match f {
                        FolderAction::OpenFiles { rel, .. } => rel,
                        _ => unreachable!(),
                    })
                    .collect(),
                _ => Vec::new(),
            }
        };
        // Folded folders' files too, in the order the list shows them; nothing identical.
        let mut all = listed(&v);
        let in_order = all.clone();
        all.sort();
        assert_eq!(all, ["a.txt", "b.txt", "sub/c.txt"]);
        let order: Vec<String> = v
            .display_order(&cfg, true)
            .into_iter()
            .map(|i| v.items[i].rel_path())
            .filter(|r| in_order.contains(r))
            .collect();
        assert_eq!(in_order, order);
        // Only those the review filter lists.
        for (rel, state) in [
            ("a.txt", State::NeedsAction),
            ("b.txt", State::Accepted),
            ("sub/c.txt", State::NeedsAction),
        ] {
            let decision = Decision {
                state,
                ..Default::default()
            };
            v.workspace.entries.insert(rel.into(), decision);
        }
        v.review_filter = Some(ReviewFilter::Standing(Standing::NeedsAction));
        v.rebuild_visible(&cfg);
        let mut needing = listed(&v);
        needing.sort();
        assert_eq!(needing, ["a.txt", "sub/c.txt"]);
    }

    #[test]
    fn open_all_in_tabs_honors_the_limit_and_zero_opens_every_listed_file() {
        let dir = tempfile::tempdir().unwrap();
        for (side, text) in [("left", "x\n"), ("right", "y\n")] {
            std::fs::create_dir_all(dir.path().join(side)).unwrap();
            for f in ["a.txt", "b.txt", "c.txt", "d.txt"] {
                std::fs::write(dir.path().join(side).join(f), text).unwrap();
            }
        }
        let roots = vec![dir.path().join("left"), dir.path().join("right")];
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let mut cfg = Config::default();
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        v.rebuild_visible(&cfg);
        let opened = |v: &FolderView, cfg: &Config| -> (usize, usize) {
            match v.diff_tabs_action(cfg) {
                Some(FolderAction::OpenDiffTabs { files, more }) => (files.len(), more),
                _ => (0, 0),
            }
        };
        assert_eq!(
            cfg.open_diff_tabs_limit,
            crate::config::OPEN_DIFF_TABS_DEFAULT
        );
        // The action lists every different file; the app opens at most the limit.
        assert_eq!(opened(&v, &cfg), (4, 0));
        cfg.open_diff_tabs_limit = 2;
        assert_eq!(opened(&v, &cfg), (4, 0));
        cfg.open_diff_tabs_limit = 0;
        assert_eq!(opened(&v, &cfg), (4, 0));
    }

    #[test]
    fn steps_between_files_as_listed_and_waits_for_the_docked_compare() {
        use crate::core::review_state::{Decision, Standing, State};
        let dir = tempfile::tempdir().unwrap();
        for (side, text) in [("left", "x\n"), ("right", "y\n")] {
            std::fs::create_dir_all(dir.path().join(side)).unwrap();
            for f in ["a.txt", "b.txt", "c.txt"] {
                std::fs::write(dir.path().join(side).join(f), text).unwrap();
            }
        }
        let roots = vec![dir.path().join("left"), dir.path().join("right")];
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let mut cfg = Config::default();
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        v.rebuild_visible(&cfg);
        let at = |v: &FolderView| v.cursor_item().map(|i| v.items[i].rel_path());

        // Without the docked compare, the keys select files.
        v.edge_diff(false, &cfg);
        assert_eq!(at(&v).as_deref(), Some("c.txt"));
        v.edge_diff(true, &cfg);
        assert_eq!(at(&v).as_deref(), Some("a.txt"));
        v.step_diff(true, &cfg);
        assert_eq!(at(&v).as_deref(), Some("b.txt"));
        v.step_diff(false, &cfg);
        v.step_diff(false, &cfg);
        assert_eq!(at(&v).as_deref(), Some("a.txt"));
        assert_eq!(v.take_notice(), Some("msg.no_prev_file"));
        assert!(v.dock_land.is_none());

        // Files the review filter leaves out are passed over.
        for (rel, state) in [
            ("a.txt", State::NeedsAction),
            ("b.txt", State::Accepted),
            ("c.txt", State::NeedsAction),
        ] {
            let decision = Decision {
                state,
                ..Default::default()
            };
            v.workspace.entries.insert(rel.into(), decision);
        }
        v.review_filter = Some(ReviewFilter::Standing(Standing::NeedsAction));
        v.rebuild_visible(&cfg);
        v.edge_diff(true, &cfg);
        v.step_diff(true, &cfg);
        assert_eq!(at(&v).as_deref(), Some("c.txt"));
        // from a file tab whose file the filter leaves out
        let rel = |i: Option<usize>| i.map(|i| v.items[i].rel_path());
        assert_eq!(
            rel(v.adjacent_different_file(&cfg, "b.txt", true)).as_deref(),
            Some("c.txt")
        );
        assert_eq!(
            rel(v.adjacent_different_file(&cfg, "b.txt", false)).as_deref(),
            Some("a.txt")
        );
        // the last file listed leaves the list: the cursor stays at its end
        v.workspace.entries.get_mut("c.txt").unwrap().state = State::Accepted;
        v.rebuild_visible(&cfg);
        assert_eq!(at(&v).as_deref(), Some("a.txt"));
        v.step_diff(true, &cfg);
        assert_eq!(v.take_notice(), Some("msg.no_next_file"));
        v.workspace.entries.get_mut("c.txt").unwrap().state = State::NeedsAction;
        v.review_filter = Some(ReviewFilter::Changed);
        v.rebuild_visible(&cfg);
        v.edge_diff(true, &cfg);
        assert_eq!(v.take_notice(), Some("msg.no_listed_different_files"));

        // While the docked compare loads a file, steps wait for it and are all kept, and First
        // or Last is where it opens.
        v.review_filter = None;
        v.rebuild_visible(&cfg);
        v.edge_diff(true, &cfg);
        let a = v.cursor_item().unwrap();
        cfg.folder_file_pane = true;
        v.step_diff(true, &cfg);
        assert_eq!(v.cursor_item(), Some(a));
        assert_eq!(v.dock_land, Some(Land::new(a, true)));
        v.step_diff(true, &cfg);
        v.step_diff(true, &cfg);
        v.step_diff(false, &cfg);
        assert_eq!(
            v.dock_land.map(|l| (l.at, l.steps)),
            Some((LandAt::First, 1))
        );
        v.edge_diff(false, &cfg);
        assert_eq!(v.dock_land, Some(Land::new(a, false)));
        v.edge_diff(true, &cfg);
        assert_eq!(v.dock_land, Some(Land::new(a, true)));
        assert_eq!(v.cursor_item(), Some(a));
    }

    #[test]
    fn steps_asked_for_while_the_docked_compare_loads_are_all_taken() {
        let dir = tempfile::tempdir().unwrap();
        let far = |v: [&str; 3]| v.join(&format!("\n{}", "same\n".repeat(12))) + "\n";
        let files = [
            ("a.txt", far(["1", "2", "3"]), far(["one", "two", "three"])),
            ("b.txt", "p\n".to_string(), "q\n".to_string()),
            ("c.txt", "r\n".to_string(), "s\n".to_string()),
        ];
        for (name, left, right) in &files {
            for (side, text) in [("left", left), ("right", right)] {
                std::fs::create_dir_all(dir.path().join(side)).unwrap();
                std::fs::write(dir.path().join(side).join(name), text).unwrap();
            }
        }
        let roots = vec![dir.path().join("left"), dir.path().join("right")];
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let cfg = Config {
            folder_file_pane: true,
            ..Config::default()
        };
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        v.rebuild_visible(&cfg);
        let ctx = egui::Context::default();
        let settle = |v: &mut FolderView| {
            let start = Instant::now();
            loop {
                v.update_dock(&ctx, &cfg);
                let loading = matches!(v.dock, Some((_, Dock::Waiting(_) | Dock::Loading(_))));
                if !loading && v.dock_land.is_none() {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "never docked");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let docked = |v: &FolderView| v.docked().map(|(rel, at)| (rel, at.map(|a| a + 1)));

        v.edge_diff(true, &cfg);
        v.step_diff(true, &cfg);
        v.step_diff(true, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v), Some(("a.txt".into(), Some(3))));
        assert_eq!(
            v.nav_label(&cfg).as_deref(),
            Some("File 1 / 3 · Difference 3 / 3")
        );
        v.step_diff(true, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v), Some(("b.txt".into(), Some(1))));
        // Back to the last difference of a.txt, then two steps on while it loads: past its
        // end to b.txt, and past the one difference of b.txt on to c.txt.
        v.step_diff(false, &cfg);
        v.step_diff(true, &cfg);
        v.step_diff(true, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v), Some(("c.txt".into(), Some(1))));
        assert_eq!(v.take_notice(), None);
        v.step_diff(false, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v), Some(("b.txt".into(), Some(1))));

        // A file that cannot be read stops the steps, to retry or skip it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let c = dir.path().join("left/c.txt");
            std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::File::open(&c).is_err() {
                v.step_diff(true, &cfg);
                settle(&mut v);
                assert!(matches!(v.dock, Some((_, Dock::Failed(_)))));
                assert_eq!(v.nav_label(&cfg).as_deref(), Some("File 3 / 3"));
                v.step_diff(true, &cfg);
                assert_eq!(v.take_notice(), Some("msg.no_next_file"));
                v.step_diff(false, &cfg);
                settle(&mut v);
                assert_eq!(docked(&v), Some(("b.txt".into(), Some(1))));
            }
            std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
    }

    #[test]
    fn next_conflict_goes_through_open_conflicts_of_the_files_both_sides_changed() {
        let dir = tempfile::tempdir().unwrap();
        let far = |v: [&str; 2]| v.join(&format!("\n{}", "same\n".repeat(12))) + "\n";
        // Left, middle, right. b.txt changed on both sides in different places merges
        // cleanly; c.txt changed on the left only.
        let files = [
            (
                "a.txt",
                [far(["L1", "L2"]), far(["1", "2"]), far(["R1", "R2"])],
            ),
            (
                "b.txt",
                [far(["L1", "2"]), far(["1", "2"]), far(["1", "R2"])],
            ),
            ("c.txt", ["L\n".into(), "m\n".into(), "m\n".into()]),
            ("d.txt", ["L\n".into(), "m\n".into(), "R\n".into()]),
        ];
        let sides = ["left", "middle", "right"];
        for (name, texts) in &files {
            for (side, text) in sides.iter().zip(texts) {
                std::fs::create_dir_all(dir.path().join(side)).unwrap();
                std::fs::write(dir.path().join(side).join(name), text).unwrap();
            }
        }
        let roots: Vec<PathBuf> = sides.iter().map(|s| dir.path().join(s)).collect();
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let cfg = Config {
            folder_file_pane: true,
            ..Config::default()
        };
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        v.rebuild_visible(&cfg);
        let ctx = egui::Context::default();
        let settle = |v: &mut FolderView| {
            let start = Instant::now();
            loop {
                v.update_dock(&ctx, &cfg);
                let loading = matches!(v.dock, Some((_, Dock::Waiting(_) | Dock::Loading(_))));
                if !loading && v.dock_land.is_none() {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "never docked");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let docked = |v: &FolderView| v.docked().map(|(rel, at)| (rel, at.map(|a| a + 1)));

        v.step_conflict(true, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v), Some(("a.txt".into(), Some(1))));
        v.step_conflict(true, &cfg);
        assert_eq!(docked(&v), Some(("a.txt".into(), Some(2))));
        // b.txt has no open conflict once loaded, so the step goes on to d.txt.
        v.step_conflict(true, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v), Some(("d.txt".into(), Some(1))));
        v.step_conflict(true, &cfg);
        assert_eq!(v.take_notice(), Some("msg.no_next_conflict_file"));
        assert_eq!(docked(&v), Some(("d.txt".into(), Some(1))));
        // Back to the last conflict of a.txt, and steps asked for while files load are taken.
        v.step_conflict(false, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v), Some(("a.txt".into(), Some(2))));
        v.step_conflict(false, &cfg);
        assert_eq!(docked(&v), Some(("a.txt".into(), Some(1))));
        v.step_conflict(false, &cfg);
        assert_eq!(v.take_notice(), Some("msg.no_prev_conflict_file"));
        // Next difference still stops at every changed file, c.txt too.
        v.step_diff(true, &cfg);
        v.step_diff(true, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v).map(|d| d.0), Some("b.txt".into()));
        // From the last conflict of a.txt, two steps while b.txt loads: b.txt has none, so the
        // first lands in d.txt and the second finds no file after it.
        v.step_conflict(false, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v), Some(("a.txt".into(), Some(2))));
        v.step_conflict(true, &cfg);
        v.step_conflict(true, &cfg);
        settle(&mut v);
        assert_eq!(docked(&v), Some(("d.txt".into(), Some(1))));
        assert_eq!(v.take_notice(), Some("msg.no_next_conflict_file"));
    }

    #[test]
    fn steps_through_every_kind_of_file_and_files_changed_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let far = |v: [&str; 3]| v.join(&format!("\n{}", "same\n".repeat(12))) + "\n";
        let png = |shade: u8| {
            use image::ImageEncoder;
            let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, shade, shade, 255]));
            let mut buf = Vec::new();
            image::codecs::png::PngEncoder::new(&mut buf)
                .write_image(img.as_raw(), 8, 8, image::ExtendedColorType::Rgba8)
                .unwrap();
            buf
        };
        let files: [(&str, Vec<u8>, Vec<u8>); 7] = [
            ("added.txt", b"a\n".to_vec(), b"a\nb\n".to_vec()),
            ("bin.dat", vec![0, 1, 2], vec![0, 1, 3]),
            ("img.png", png(1), png(2)),
            (
                "multi.txt",
                far(["1", "2", "3"]).into_bytes(),
                far(["one", "two", "three"]).into_bytes(),
            ),
            ("only-left.txt", b"x\n".to_vec(), Vec::new()),
            ("removed.txt", b"a\nb\n".to_vec(), b"a\n".to_vec()),
            ("same.txt", b"s\n".to_vec(), b"s\n".to_vec()),
        ];
        for side in ["left", "right"] {
            std::fs::create_dir_all(dir.path().join(side)).unwrap();
        }
        for (name, left, right) in &files {
            std::fs::write(dir.path().join("left").join(name), left).unwrap();
            if *name != "only-left.txt" {
                std::fs::write(dir.path().join("right").join(name), right).unwrap();
            }
        }
        let roots = vec![dir.path().join("left"), dir.path().join("right")];
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let cfg = Config {
            folder_file_pane: true,
            ..Config::default()
        };
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        v.rebuild_visible(&cfg);
        let ctx = egui::Context::default();
        let settle = |v: &mut FolderView| {
            let start = Instant::now();
            loop {
                v.update_dock(&ctx, &cfg);
                let loading = matches!(v.dock, Some((_, Dock::Waiting(_) | Dock::Loading(_))));
                if !loading && v.dock_land.is_none() {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "never docked");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let at = |v: &FolderView| {
            let rel = v.cursor_item().map(|i| v.items[i].rel_path()).unwrap();
            (rel, v.docked().and_then(|d| d.1).map(|a| a + 1))
        };
        let walk = |v: &mut FolderView| {
            let mut walked = Vec::new();
            let first = v.edge_different_file(&cfg, true).unwrap();
            v.step_to(first, true, &cfg);
            loop {
                settle(v);
                walked.push(at(v));
                v.step_diff(true, &cfg);
                if let Some(notice) = v.take_notice() {
                    assert_eq!(notice, "msg.no_next_file");
                    return walked;
                }
                assert!(walked.len() < 20, "{walked:?}");
            }
        };
        let s = |rel: &str, n: Option<usize>| (rel.to_string(), n);
        assert_eq!(
            walk(&mut v),
            [
                s("added.txt", Some(1)),
                s("bin.dat", Some(1)),
                s("img.png", Some(1)),
                s("multi.txt", Some(1)),
                s("multi.txt", Some(2)),
                s("multi.txt", Some(3)),
                s("removed.txt", Some(1)),
            ]
        );
        // A compare stopped part way says so at the end of what it listed.
        v.stopped = true;
        v.step_diff(true, &cfg);
        assert_eq!(v.take_notice(), Some("msg.no_more_files_stopped"));
        v.stopped = false;

        // Since the compare, multi.txt became the same on both sides: it shows no differences,
        // and the step goes on to removed.txt. only-left.txt is still passed over.
        let right_multi = dir.path().join("right/multi.txt");
        std::fs::copy(&right_multi, dir.path().join("left/multi.txt")).unwrap();
        std::fs::remove_file(dir.path().join("left/only-left.txt")).unwrap();
        let walked = walk(&mut v);
        assert_eq!(walked.len(), 5, "{walked:?}");
        assert_eq!(
            walked[3..],
            [s("multi.txt", None), s("removed.txt", Some(1)),]
        );
        // A docked file changed while shown is loaded again at the same difference.
        assert_eq!(
            v.nav_label(&cfg).as_deref(),
            Some("File 5 / 5 · Difference 1 / 1")
        );
        let same = "same\n".repeat(12);
        std::fs::write(
            dir.path().join("left/removed.txt"),
            format!("a\nb\n{same}c\n"),
        )
        .unwrap();
        std::fs::write(dir.path().join("right/removed.txt"), format!("a\n{same}")).unwrap();
        std::thread::sleep(DOCK_RECHECK + Duration::from_millis(100));
        settle(&mut v);
        assert_eq!(
            v.nav_label(&cfg).as_deref(),
            Some("File 5 / 5 · Difference 1 / 2")
        );
    }

    #[test]
    fn selects_by_name_docks_text_files_and_copies_to_a_folder() {
        let cfg = Config::default();
        let roots = ["samples/left", "samples/right"]
            .map(PathBuf::from)
            .to_vec();
        let display = roots.iter().map(|r| r.display().to_string()).collect();
        let mut v = FolderView::new(roots, display, Vec::new(), "", &[], &cfg);
        while v.running.is_some() {
            std::thread::sleep(Duration::from_millis(10));
            v.poll();
        }
        v.rebuild_visible(&cfg);
        v.select_matching("*.CSV; same.*", &cfg);
        let names: Vec<&str> = v
            .selected
            .iter()
            .map(|&i| v.items[i].name.as_str())
            .collect();
        assert_eq!(names.len(), 3, "{names:?}");
        for name in ["data.csv", "offsets.csv", "same.txt"] {
            assert!(names.contains(&name), "{names:?}");
        }

        let find = |name: &str| v.items.iter().position(|it| it.name == name).unwrap();
        let DockView::Text(docked) = v.dock_view(find("data.csv"), &cfg).expect("a text compare")
        else {
            panic!("expected a text preview");
        };
        assert_eq!(docked.n(), 2);
        assert!(!docked.keys_enabled);
        assert!(matches!(
            v.dock_view(find("blob.bin"), &cfg),
            Some(DockView::Binary(_))
        ));
        assert!(matches!(
            v.dock_view(find("picture.png"), &cfg),
            Some(DockView::Image(_))
        ));

        let dest = tempfile::tempdir().unwrap();
        v.copy_to_folder(1, dest.path());
        while v.poll_file_job() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(dest.path().join("data.csv").is_file());
        assert!(dest.path().join("same.txt").is_file());

        let mut tree = cfg.clone();
        tree.tree_mode = true;
        v.expanded.clear();
        v.rebuild_visible(&tree);
        let nested = (0..v.items.len())
            .find(|&i| v.items[i].parent.is_some() && !v.items[i].is_dir)
            .unwrap();
        assert!(!v.visible.contains(&nested));
        let name = v.items[nested].name.clone();
        v.select_matching(&name, &tree);
        assert!(v.selected.contains(&nested));
        assert!(v.visible.contains(&nested));

        v.read_only[0] = true;
        v.selected = BTreeSet::from([nested]);
        v.request_op_copy(1, 0, &cfg);
        v.request_op(OpKind::Delete { side: Some(0) }, &cfg);
        assert!(v.confirm.is_none());
        let Some(FolderAction::OpenFiles {
            read_only,
            descriptions,
            ..
        }) = v.open_action(nested, None)
        else {
            panic!("a file opens");
        };
        assert_eq!(read_only, [true, false]);
        let rel = v.items[nested].rel_path();
        assert!(descriptions[0]
            .as_deref()
            .is_some_and(|d| d.ends_with(&rel)));
        assert!(descriptions[1].is_none());
        v.read_only[0] = false;

        v.confirm = Some(PendingOp {
            kind: OpKind::Delete { side: None },
            targets: vec![nested],
        });
        v.merge_plan = Some(folder_merge::Plan::default());
        assert!(v.has_dialog());

        let stats = v.statistics();
        let get = |key: &'static str| stats.iter().find(|(k, _)| k == tr(key)).unwrap().1.clone();
        // Every identical file of the samples is counted, whatever the samples hold.
        let identical = v
            .items
            .iter()
            .filter(|it| !it.is_dir && it.status == CmpStatus::Identical)
            .count();
        assert!(identical >= 1);
        assert_eq!(get("stats.identical"), identical.to_string());

        v.start_compare();
        assert!(!v.has_dialog());
    }
}
