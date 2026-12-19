//! Folder compare view.

use crate::config::Config;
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

pub enum FolderAction {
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

enum MenuCmd {
    Open(usize, Option<FileKind>),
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
    /// Open Baselines and focus potential-impact findings for this file.
    Investigate(usize),
}

/// How many items a file operation changed, and its errors.
type OpResult = (usize, Vec<String>);

/// How often a running comparison refreshes the list with what it has found so far, at most.
const UPDATE_INTERVAL: Duration = Duration::from_millis(250);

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
    snapshot_options: Option<DiffOptions>,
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
    total: Tally,
    view_key: Option<(bool, bool, bool, [bool; 3])>,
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
    if widgets::menu_check(ui, c.compact_sizes, tr("view.compact_sizes"), "")
        .on_hover_text(tr("view.compact_sizes_tip"))
        .clicked()
    {
        c.compact_sizes = !c.compact_sizes;
    }
}

/// The heading of a column of the folder list.
fn column_heading(col: Col, n: usize) -> String {
    match col {
        Col::Name => tr("col.name").into(),
        Col::Folder => tr("col.folder").into(),
        Col::Result => tr("col.result").into(),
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
type DockLoad = Result<Option<DockView>, String>;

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

/// How the docked compare should open `it`: the same kinds a tab would use. Convertible
/// documents (via the unpacker) stay text; image only when every present side is an image
/// (a mixed pair falls back to binary so `ImageView::load` does not fail on a non-image side).
fn dock_kind(it: &DirItem, roots: &[PathBuf], opts: &DiffOptions) -> FileKind {
    let paths: Vec<PathBuf> = roots.iter().map(|r| it.path(r)).collect();
    if paths.iter().any(|p| unpacker::find(opts, p).is_some()) {
        return FileKind::Text;
    }
    let mut saw_image = false;
    let mut saw_non_image = false;
    let mut saw_binary = false;
    for p in &paths {
        match text::detect_kind(p) {
            FileKind::Image => saw_image = true,
            FileKind::Binary => {
                saw_binary = true;
                saw_non_image = true;
            }
            FileKind::Text | FileKind::Web => saw_non_image = true,
        }
    }
    if saw_image && !saw_non_image {
        FileKind::Image
    } else if saw_binary || it.binary || (saw_image && saw_non_image) {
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
fn load_dock_view(it: &DirItem, roots: &[PathBuf], cfg: &Config, dopts: &DiffOptions) -> DockLoad {
    let n = roots.len();
    if !may_dock(it, n) {
        return Ok(None);
    }
    let paths: Vec<PathBuf> = roots.iter().map(|r| it.path(r)).collect();
    let cfg = Config {
        diff: dopts.clone(),
        ..cfg.clone()
    };
    let mut view = match dock_kind(it, roots, dopts) {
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
            let docs = load_dock_docs(it, roots, dopts)?;
            let mut v = TextView::new(docs, &cfg);
            v.keys_enabled = false;
            v.preview = true;
            // Its drawer, in a shorter pane, is remembered apart from the text tabs'.
            v.drawer_memory = "docked_text_drawer";
            DockView::Text(Box::new(v))
        }
    };
    view.lock_preview();
    Ok(Some(view))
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
            snapshot_options,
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
            );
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
            self.dopts = options.clone();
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
        self.baseline_panel.invalidate();
        self.merge_verification.clear_validation();
        self.review_checked = false;
        self.review_fingerprints = None;
        if let Some(r) = &self.running {
            r.progress.abort.store(true, Ordering::Relaxed);
        }
        let progress = Arc::new(Progress::live());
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
        let matches = |it: &DirItem| it.name.to_lowercase().contains(&query);
        let mut vis = vec![false; self.items.len()];
        for i in (0..self.items.len()).rev() {
            let it = &self.items[i];
            vis[i] = if it.is_dir && !it.children.is_empty() {
                it.children.iter().any(|&c| vis[c])
                    || if query.is_empty() {
                        self.shown(it, cfg) && it.status != CmpStatus::Identical
                    } else {
                        self.shown(it, cfg) && matches(it)
                    }
            } else {
                self.shown(it, cfg) && (query.is_empty() || matches(it))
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
        let hidden = match self.sort.0 {
            Col::Name | Col::Folder => false,
            Col::Result => !fc.result,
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
        self.list_gen += 1;
        (self.tallies, self.total) = Tally::of(&self.items, self.n());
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
            .position(|it| it.name == name && it.rel_dir == dir);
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
            self.rebuild_visible(cfg);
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
            snapshot_options: self.snapshot_options.clone().map(Box::new),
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
            let r = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .hint_text("*.c; *.h")
                    .desired_width(f32::INFINITY),
            );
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
            let r = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .hint_text("oxidemerge:v1:file:…")
                    .desired_width(f32::INFINITY),
            );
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
        load_dock_view(&self.items[i], &self.roots, cfg, &self.dopts)
            .ok()
            .flatten()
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
                let (cfg, dopts) = (cfg.clone(), self.dopts.clone());
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(load_dock_view(&it, &roots, &cfg, &dopts));
                });
                Some(Dock::Loading(rx))
            }
            Dock::Loading(rx) => match rx.try_recv() {
                Ok(Ok(mut view)) => {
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
                            v.freeze_options(opts.clone());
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
            report::generate(
                &items,
                &self.report_roots(cfg),
                format,
                self.used_rules(),
                &self.report_redact(cfg),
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
        report::FolderReportInfo {
            method: Some(self.fopts.method),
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
            snapshot_options: self.snapshot_options.clone(),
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
                        let field = ui.add(
                            egui::TextEdit::singleline(edit)
                                .font(FontId::monospace(theme::size::small()))
                                .margin(Margin {
                                    left: 8,
                                    right: 48,
                                    top: 5,
                                    bottom: 5,
                                })
                                .desired_width(f32::INFINITY),
                        );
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
            ui.label(tr("workspace.reviewer"));
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut decision.reviewer)
                        .char_limit(64)
                        .desired_width(f32::INFINITY),
                )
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
            .changed();
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut decision.rationale)
                    .hint_text(tr("workspace.rationale"))
                    .char_limit(4096)
                    .desired_width(f32::INFINITY),
            )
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
        let captured = self.baseline_panel.ui(
            ui_for(FolderPanel::Baselines),
            &self.roots,
            &self.dopts,
            &self.filter_spec,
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
        let was_running = self.running.is_some();
        self.poll();
        // Before the header, whose chips show the counts worked out with the list.
        self.update_visible(ui.ctx(), cfg);
        self.nav_text = self.nav_label(cfg);
        widgets::remember_open(
            ui,
            "folder_drawer",
            &mut self.drawer_open,
            &mut self.drawer_seen,
        );
        let (refresh, header_action) = self.header_bar(ui, cfg, named);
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
        for (k, col) in shown[..sized].iter().enumerate() {
            let heading = match col {
                Col::Size(_) | Col::SideModified(_) => column_heading(*col, n),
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
            let w = &mut widths[k].0;
            *w = w.max((heading + pad).ceil());
            if matches!(col, Col::SideModified(_)) {
                *w = w.max(time_w);
            }
        }
        // A list too narrow for them starts them narrower, in steps of an eighth, each step
        // keeping its own column state, so every column stays in view. Modified prefers to keep
        // the "newer" badge: other columns shrink first; only a tight list drops the badge.
        let need = widths.iter().map(|w| w.0).sum::<f32>();
        let fixed = 40.0
            + ui.spacing().scroll.allocated_width()
            + ui.spacing().item_spacing.x * (widths.len() + 2) as f32;
        let budget = list_rect.width() - fixed;
        let mod_preferred = modified.map(|i| widths[i].0).unwrap_or(0.0);
        let others = need - mod_preferred;
        let (eighths, modified_width) = if let Some(_i) = modified {
            let badge_step = (3_u8..=8)
                .rev()
                .find(|&step| others * (step as f32 / 8.0) + date_w <= budget);
            if let Some(step) = badge_step {
                (step, Some((date_w, true)))
            } else {
                let step = (3_u8..=8)
                    .rev()
                    .find(|&step| {
                        let scale = step as f32 / 8.0;
                        let extra = (time_w - mod_preferred * scale).max(0.0);
                        need * scale + extra <= budget
                    })
                    .unwrap_or(3);
                let scale = step as f32 / 8.0;
                let minimum = (mod_preferred * scale).max(time_w);
                (step, Some((minimum, false)))
            }
        } else {
            let step = (3_u8..=8)
                .rev()
                .find(|&step| need * (step as f32 / 8.0) <= budget)
                .unwrap_or(3);
            (step, None)
        };
        let scale = eighths as f32 / 8.0;
        // The header strip is painted under the table: each cell is clipped to its own rect,
        // which would leave the gaps between columns in the view color.
        let strip = ui.painter().add(egui::Shape::Noop);
        let half_gap = 0.5 * ui.spacing().item_spacing.y;
        let mut head = egui::Rect::NOTHING;
        theme::list_states(ui.visuals_mut(), &pal);
        let mut table = TableBuilder::new(ui)
            // No taller than the room left, which a large preview below can make less than
            // the default 200 pt the list would otherwise run over it with.
            .min_scrolled_height(0.0)
            .id_salt(self.id.with((
                folder_col,
                eighths,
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
        for (i, (width, least)) in widths.into_iter().enumerate() {
            let width = modified_width
                .filter(|_| Some(i) == modified)
                .map_or(width * scale, |(width, _)| width);
            table = table.column(Column::initial(width).at_least(least.min(width)).clip(true));
        }
        table = table.column(Column::remainder().at_least(40.0).clip(true));
        if let Some(r) = self.scroll_to.take() {
            table = table.scroll_to_row(r, None);
        }
        let cols: Vec<(Col, String)> = shown.iter().map(|&c| (c, column_heading(c, n))).collect();

        let sort = self.sort;
        let tolerance = self.fopts.time_tolerance_secs;
        let tallies = &self.tallies;
        let items = &self.items;
        let visible = &self.visible;
        let selected = &self.selected;
        let expanded = &self.expanded;
        let searching = !self.search.trim().is_empty();
        let tree = cfg.tree_mode;
        table
            .header(row_h, |mut header| {
                for (col, label) in &cols {
                    header.col(|ui| {
                        head = head.union(ui.max_rect());
                        let sorted = sort.0 == *col;
                        let color = if sorted { pal.text } else { pal.text_dim };
                        let text = egui::RichText::new(label.as_str())
                            .font(theme::semibold(theme::size::small()))
                            .color(color);
                        let response = ui.add(egui::Button::new(text).frame(false).truncate());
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
                    });
                }
            })
            .body(|mut body| {
                // Rows scrolled under the headings are cut off there, and so are their outlines.
                let body_clip = body.ui_mut().clip_rect();
                body.rows(row_h, visible.len(), |mut row| {
                    let vi = row.index();
                    let idx = visible[vi];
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
                                            txt(it.rel_dir.clone()).color(pal.text_dim),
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
                MenuCmd::Investigate(i) => {
                    let path = self.items[i].rel_path();
                    self.drawer_open = true;
                    self.drawer_tab = FolderPanel::Baselines;
                    self.baseline_panel.investigate_path(path);
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, is_dir: bool, exists: [bool; 3], status: CmpStatus) -> DirItem {
        DirItem {
            rel_dir: String::new(),
            name: name.into(),
            is_dir,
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
        }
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
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.contains(&"data.csv") && names.contains(&"same.txt"));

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
