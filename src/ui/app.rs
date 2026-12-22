//! Main application window: menus, tabs, dialogs and command dispatch.

use crate::config::{
    clamp_vertical_tab_width, Config, SessionTab, TabLayoutMode, TextLayout, ThemeMode, Workspace,
    VERTICAL_TAB_MAX, VERTICAL_TAB_MIN,
};
use crate::core::archive;
use crate::core::conflict;
use crate::core::diff::{DiffAlgorithm, DiffOptions, InlineMode, WhitespaceMode};
use crate::core::filter::{self, FileFilter, FltFilter, FLT_PREFIX};
use crate::core::folder::CompareMethod;
use crate::core::patch::{self, PatchStyle};
use crate::core::project::{self, Project};
use crate::core::recovery;
use crate::core::remote;
use crate::core::remote_sync;
use crate::core::report::{self, side_name, ReportDetail, ReportFormat};
use crate::core::rules::{self, RuleDraft, RuleKind, RuleSet};
use crate::core::saved::{self, SavedCompare};
use crate::core::text::{self, FileKind, TextDoc};
use crate::core::unpacker::{self, Unpacker};
use crate::core::vcs;
use crate::core::web;
use crate::i18n::{self, tr, tr_en, trf};
use crate::ui::binary_view::BinaryView;
use crate::ui::commands::{self, Cmd, Scope, BINDINGS};
use crate::ui::diffs_view::DiffsView;
use crate::ui::file_dialog::Ask;
use crate::ui::folder_view::{FolderAction, FolderView};
use crate::ui::image_view::ImageView;
use crate::ui::palette::{Entry as PaletteEntry, Outcome as PaletteOutcome, Palette};
use crate::ui::text_view::TextView;
use crate::ui::theme_editor::ThemeEditor;
use crate::ui::theme_file::{CustomTheme, Imported};
use crate::ui::theme_import;
use crate::ui::web_view::WebView;
use crate::ui::widgets::{self, pal, Icon, Outcome};
use crate::ui::{about, fonts, help, tabs, theme};
use egui::{vec2, Align, Align2, FontId, Key, Layout, Margin, Sense, Stroke};
use std::path::{Path, PathBuf};

#[derive(Clone, Default)]
pub struct OpenRequest {
    pub paths: Vec<PathBuf>,
    pub descriptions: Vec<Option<String>>,
    pub read_only: Vec<bool>,
    pub missing: Vec<bool>,
    pub kind: Option<FileKind>,
    pub recursive: Option<bool>,
    pub filter: Option<String>,
    pub method: Option<CompareMethod>,
    pub output: Option<PathBuf>,
    /// Not added to the recent comparisons (opened from a folder compare, or a restored session).
    pub skip_recent: bool,
    /// Added to the recent comparisons as this instead of the paths, which are temporary
    /// copies: two revisions, say, to capture again.
    pub recent: Option<Vec<String>>,
    /// With [`Self::recent`] of two revisions: the commits they resolved to, kept on the tab
    /// so a project or workspace saved from it compares the very same again.
    pub pins: [Option<String>; 2],
    /// Compare the single path with how it was in this Git revision.
    pub git_rev: Option<String>,
    /// Compare rules file to use instead of the one of the options ("" = none).
    pub rules: Option<String>,
    pub snapshot_options: Option<Box<DiffOptions>>,
    /// How a table compare matches records.
    pub table: Option<crate::core::table_match::TableMatch>,
    pub file_pairs: Vec<[String; 2]>,
    /// Loads and compares on this thread even when the files are large, so that the tab is
    /// there when the call returns: for callers that go on to use it (a restored session or
    /// recovery snapshot, which put state back into the tab).
    pub wait: bool,
}

pub enum Content {
    Folder(FolderView),
    RemoteFolder(Box<super::remote_folder::RemoteFolder>),
    Text(TextView),
    Binary(BinaryView),
    Image(ImageView),
    Web(WebView),
    Diffs(DiffsView),
}

impl Content {
    /// The view that receives commands: what a web page tab currently shows, otherwise itself.
    fn view(&self) -> &Content {
        match self {
            Content::Web(WebView {
                inner: Some(inner), ..
            }) => inner,
            other => other,
        }
    }

    fn view_mut(&mut self) -> &mut Content {
        match self {
            Content::Web(WebView {
                inner: Some(inner), ..
            }) => inner,
            other => other,
        }
    }

    fn status_line(&self) -> String {
        match self {
            Content::Folder(v) => v.status_line(),
            Content::RemoteFolder(v) => v.status_line(),
            Content::Text(v) => v.status_line(),
            Content::Binary(v) => v.status_line(),
            Content::Image(v) => v.status_line(),
            Content::Web(v) => v.status_line(v.inner.as_deref().map(Content::status_line)),
            Content::Diffs(v) => v.status_line(),
        }
    }

    /// The status line without what the view's own toolbar already shows.
    fn status_bar_line(&self) -> String {
        match self {
            Content::Folder(v) => v.status_detail(),
            Content::Text(v) => v.status_detail(),
            Content::Web(v) => v.status_line(v.inner.as_deref().map(Content::status_bar_line)),
            Content::Image(v) => v.status_bar_line(),
            other => other.status_line(),
        }
    }

    fn outcome(&self) -> Option<Outcome> {
        match self {
            Content::Folder(v) => Some(v.outcome()),
            Content::RemoteFolder(_) => None,
            Content::Text(v) => Some(v.outcome()),
            Content::Binary(v) => Some(v.outcome()),
            Content::Image(v) => Some(v.outcome()),
            Content::Web(v) => v.outcome(v.inner.as_deref().and_then(Content::outcome)),
            Content::Diffs(v) => Some(v.outcome()),
        }
    }

    /// Drops layout, texture and other caches that can be rebuilt when the tab is drawn again.
    /// Keeps documents, diffs, undo, scroll, caret and other navigation/edit state.
    fn release_recomputable_caches(&mut self) {
        match self {
            Content::Folder(v) => v.release_recomputable_caches(),
            Content::Text(v) => v.release_recomputable_caches(),
            Content::Binary(v) => v.release_recomputable_caches(),
            Content::Image(v) => v.release_recomputable_caches(),
            Content::Web(v) => {
                if let Some(inner) = v.inner.as_mut() {
                    inner.release_recomputable_caches();
                }
            }
            Content::Diffs(v) => v.release_recomputable_caches(),
            Content::RemoteFolder(_) => {}
        }
    }
}

pub struct Tab {
    /// Stays the same while the tab lives, wherever it moves in the tab strip.
    pub id: u64,
    pub content: Content,
    /// Paths used to open this tab (for "compare as" re-opening).
    pub source: Vec<PathBuf>,
    /// User-provided labels, including view types without editable pane headers.
    descriptions: Vec<Option<String>>,
    /// The folder compare this tab was opened from, for moving on to its next or previous file.
    origin: Option<Origin>,
    /// The folder compare and item this tab was opened from, where it has no [`Origin`] to
    /// step on with (the folder compare of an archive in it): so that opening the item again
    /// comes back to this tab.
    folder_item: Option<(u64, String)>,
    live_folder_origin: Option<(u64, String)>,
    /// Temporary copies of sides (a Git revision, extracted archives, a file or folder fetched
    /// over SFTP), deleted with the last tab showing them: the folder compare and the files
    /// opened from it.
    temps: Vec<std::sync::Arc<tempfile::TempDir>>,
    /// Left out of the recovery snapshot, at the user's request (see [`recovery`]).
    no_recovery: bool,
    /// Kept first among the tabs, with a pin in place of its close button, and left open by
    /// *Close others*, *Close tabs to the right* and *Close all*.
    pinned: bool,
    /// For a tab of recovered text whose files could not be opened: those files, so its text
    /// is kept in this run's snapshot, as theirs, while it has unsaved edits.
    recovered: Option<SessionTab>,
    /// The connection and remote path of a side staged from [`remote::fetch`], one slot per
    /// `source`, for *Save* to write it back to; `None` for a side opened any other way.
    remote: Vec<Option<RemoteFile>>,
    /// For a compare with a revision: the working file or folder, and the revision its
    /// temporary copy (the first of `source`) is of. A project saved from the tab names these
    /// rather than the copy, which is gone with the tab.
    revision: Option<(PathBuf, String)>,
    /// The recent comparison this tab shows when its sides are temporary copies (two
    /// revisions), so that choosing it again comes back to this tab.
    recent: Option<Vec<String>>,
    /// With `recent` of two revisions: the commits they resolved to, kept by a project or a
    /// workspace saved from this tab so it compares the very same again.
    pins: [Option<String>; 2],
}

/// A tab's side backed by a file or folder fetched over SFTP or FTP: enough to write it back
/// on *Save*, kept only in memory, for as long as its tab is open.
#[derive(Clone)]
struct RemoteFile {
    conn: remote::RemoteConnection,
    /// The file's or folder's path on the server.
    remote_path: String,
    /// For a folder, what it held as fetched or last saved, to write back only what changed
    /// since (see [`remote_sync`]); `None` for a file.
    manifest: Option<remote::Manifest>,
    /// How the file was on the server when fetched or last uploaded, so an upload does not
    /// write over a change someone else made there meanwhile.
    stamp: Option<remote::RemoteStamp>,
    /// A hash of the local file's bytes as last fetched or uploaded, so a save that touches
    /// another side of the same tab does not upload this one again with nothing new to send.
    sent: Option<u64>,
    /// Saved here but not on the server yet (the upload failed, was stopped, or is under way):
    /// the tab counts as modified, so closing it asks first and *Save* tries again.
    pending: bool,
}

/// A hash of the file at `path`'s bytes, to tell whether it changed since it was last sent.
fn file_hash(path: &Path) -> Option<u64> {
    remote::file_hash(path)
}

/// A file or folder side to upload to the server it was fetched from.
struct UploadJob {
    tab: u64,
    side: usize,
    conn: remote::RemoteConnection,
    local: PathBuf,
    remote_path: String,
    expected: Option<remote::RemoteStamp>,
    /// For a file, the hash of what the server had as fetched or last uploaded (see
    /// [`remote::upload`]).
    sent: Option<u64>,
    /// For a folder, what the server's folder held as fetched or last saved.
    manifest: Option<remote::Manifest>,
    hash: u64,
    /// The temporary folder `local` is in, kept until the upload is done even if its tab
    /// closes meanwhile.
    _keep: Vec<std::sync::Arc<tempfile::TempDir>>,
}

/// How an [`UploadJob`] ended.
struct UploadDone {
    tab: u64,
    side: usize,
    hash: u64,
    label: String,
    result: anyhow::Result<Uploaded>,
}

/// What an [`UploadJob`] wrote.
enum Uploaded {
    /// A file, now as its stamp says on the server.
    File(crate::core::remote_stage::Saved),
    /// What changed in a folder, as far as it could be written.
    Folder(remote_sync::Saved),
}

/// Uploads under way on another thread, one after the other.
struct UploadRun {
    rx: std::sync::mpsc::Receiver<UploadDone>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// What is being uploaded, as shown.
    names: String,
    /// What to do once every upload succeeded: close the tab, or the program, that asked to
    /// save first.
    then: Option<Prompt>,
    /// Whether more tabs wait to be asked about closing after `then`.
    queued: bool,
    errors: Vec<String>,
}

/// An archive slow to compress to write back with [`archive::repack_all`] on another thread:
/// the folder tab and side it is extracted on (`None` for one from a closed tab), the
/// archive file, and the folder it was extracted to.
struct Repack {
    side: Option<(u64, usize)>,
    archive: PathBuf,
    root: PathBuf,
}

/// How writing back a [`Repack`] went: its side, and the archive files written or why not.
type Repacked = (Option<(u64, usize)>, Result<Vec<PathBuf>, String>);

/// Archives slow to compress being written back on another thread, one after the other,
/// before the sides that saving them touched are uploaded.
struct RepackRun {
    rx: std::sync::mpsc::Receiver<Repacked>,
    /// What is being written, as shown.
    names: String,
    done: Vec<Repacked>,
    /// Asked for while these were under way, started once they are done.
    later: Vec<Repack>,
    /// The tabs to upload once done (see [`OxideMergeApp::queue_uploads`]).
    up: Vec<u64>,
    /// What to do once every archive was written and uploaded (see [`UploadRun::then`]).
    then: Option<Prompt>,
    queued: bool,
    /// The temporary folders the archives were extracted to, kept until they are written
    /// even if their tabs close meanwhile.
    _keep: Vec<std::sync::Arc<tempfile::TempDir>>,
}

/// *Reload from server* under way on another thread: each side fetched again, and how.
struct ReloadRun {
    tab: u64,
    rx: std::sync::mpsc::Receiver<(usize, anyhow::Result<remote::Staged>)>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// What is being fetched, as shown.
    names: String,
    done: Vec<(usize, anyhow::Result<remote::Staged>)>,
    /// The temporary folders the sides are in, kept until the fetch is done even if the tab
    /// closes meanwhile.
    _keep: Vec<std::sync::Arc<tempfile::TempDir>>,
}

/// A side of a tab to fetch again: side, connection, path on the server, local copy, the
/// entries of the folder chosen to fetch when only those were (see [`remote::fetch_selected`]),
/// the filter it was fetched with, and whether it was fetched without subfolders.
type ReloadSide = (
    usize,
    remote::RemoteConnection,
    String,
    PathBuf,
    Vec<String>,
    Option<String>,
    bool,
);

/// The sides of `tab` that came from a server and are still read from it (not moved to a local
/// path of their own by *Save As*).
fn reload_sides(tab: &Tab) -> Vec<ReloadSide> {
    let paths = tab.paths();
    tab.remote
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let r = r.as_ref()?;
            let local = paths.get(i).filter(|p| tab.source.get(i) == Some(*p))?;
            let chosen = (r.manifest.as_ref()).map_or_else(Vec::new, |m| m.chosen.clone());
            let filter = r.manifest.as_ref().and_then(|m| m.filter.clone());
            let shallow = r.manifest.as_ref().is_some_and(|m| m.shallow);
            Some((
                i,
                r.conn.clone(),
                r.remote_path.clone(),
                local.clone(),
                chosen,
                filter,
                shallow,
            ))
        })
        .collect()
}

/// A fetch that stopped at a server whose key is not trusted yet, waiting for the user to check
/// its fingerprint.
struct HostPrompt {
    host: remote::UnknownHost,
    target: RemoteTarget,
    conn: remote::RemoteConnection,
    remote_path: String,
    /// The paths to fetch after `remote_path`, for [`RemoteTarget::Selected`].
    also: Vec<String>,
    dialog: Option<RemoteDialog>,
    /// Stopped listing the server's folders for `dialog` (see [`RemoteBrowse`]), not fetching:
    /// trusting the server lists `remote_path` again instead.
    browse: bool,
}

/// A fetch staged by the remote connection dialog, waiting to be claimed by the tab it ends up
/// opening in (matched on the local path it was staged to, by [`OxideMergeApp::push_tab`]).
struct PendingRemote {
    local: PathBuf,
    temp: std::sync::Arc<tempfile::TempDir>,
    file: RemoteFile,
    list_folder: bool,
}

#[derive(Clone)]
struct Origin {
    /// Id of the folder compare tab.
    folder: u64,
    /// Relative path of the item in that folder compare.
    rel: String,
    /// Each side's root as it was in the folder compare when this tab was opened from it,
    /// and the archive file to repack it into, for a side that was an archive side. Used to
    /// save this tab's archive even after the folder tab it came from was closed, when there
    /// is no live `FolderView` left to ask; `archives[s]` is `None` for a plain folder side.
    roots: Vec<PathBuf>,
    archives: Vec<Option<PathBuf>>,
}

impl Tab {
    /// The two revisions this tab compares, if it does.
    fn revisions(&self) -> Option<crate::core::revisions::Request> {
        crate::core::revisions::Request::from_recent(self.recent.as_deref()?)
    }

    fn project(&self) -> Option<Project> {
        if self.source.len() < 2 && self.revision.is_none() && self.revisions().is_none() {
            return None;
        }
        let mut proj = Project {
            paths: self
                .source
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
            descriptions: self.descriptions.clone(),
            ..Default::default()
        };
        match &self.content {
            Content::Folder(v) => {
                let (recursive, method) = v.scan_settings();
                proj.read_only = v.read_only.clone();
                proj.filter = Some(v.filter_spec.clone());
                proj.recursive = Some(recursive);
                proj.method = Some(method);
                proj.rules = Some(v.rules.clone());
                proj.file_pairs = v.file_pairs.clone();
            }
            Content::Text(v) => {
                proj.paths = v
                    .panes
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        p.doc
                            .path
                            .as_ref()
                            .unwrap_or(&self.source[i])
                            .display()
                            .to_string()
                    })
                    .collect();
                proj.descriptions = v.panes.iter().map(|p| p.doc.description.clone()).collect();
                proj.read_only = v.panes.iter().map(|p| p.doc.read_only).collect();
                proj.kind = Some(kind_name(FileKind::Text).into());
                proj.rules = v.rules.clone();
                proj.table = Some(v.table_match.clone()).filter(|m| m.by_key());
            }
            Content::Binary(v) => {
                proj.kind = Some(kind_name(FileKind::Binary).into());
                proj.read_only = v.read_only.clone();
            }
            Content::Image(v) => {
                proj.kind = Some(kind_name(FileKind::Image).into());
                proj.descriptions = v.descriptions.clone();
                proj.read_only = v.read_only.clone();
            }
            Content::Web(v) => {
                proj.kind = Some(kind_name(FileKind::Web).into());
                proj.read_only = vec![true; v.urls.len()];
            }
            Content::Diffs(_) | Content::RemoteFolder(_) => return None,
        }
        // The working side and its revision, read again when the project is opened, rather
        // than the revision's temporary copy.
        if let Some((work, rev)) = &self.revision {
            proj.paths = vec![work.display().to_string()];
            proj.descriptions = Vec::new();
            proj.read_only = Vec::new();
            proj.rev = Some(rev.clone());
        }
        // Two revisions: the path and what to capture of it, not the copies.
        if let Some(req) = self.revisions() {
            proj.paths = vec![req.path.display().to_string()];
            proj.descriptions = Vec::new();
            proj.read_only = Vec::new();
            proj.kind = None;
            proj.revisions = Some(project::ProjectRevisions::of(&req, &self.pins));
        }
        Some(proj)
    }

    /// The temporary copies files opened from this tab need kept: its own and the extracted
    /// archives its folder compare shows.
    fn shown_temps(&self) -> Vec<std::sync::Arc<tempfile::TempDir>> {
        let mut temps = self.temps.clone();
        match self.content.view() {
            Content::Folder(v) => temps.extend(v.temps().iter().cloned()),
            Content::Diffs(v) => temps.extend(v.temps().iter().cloned()),
            _ => {}
        }
        temps
    }

    /// The files the tab compares: where its text files are now (after Save As), otherwise
    /// what it was opened with.
    fn paths(&self) -> Vec<PathBuf> {
        if let Content::Text(v) = self.content.view() {
            if let Some(paths) = v.panes.iter().map(|p| p.doc.path.clone()).collect() {
                return paths;
            }
        }
        self.source.clone()
    }

    fn title(&self) -> String {
        match &self.content {
            Content::Folder(v) => v.title(),
            Content::RemoteFolder(v) => v.title(),
            Content::Text(v) => v.title(),
            Content::Binary(v) => v.title(),
            Content::Image(v) => v.title(),
            Content::Web(v) => v.title(),
            Content::Diffs(v) => v.title(),
        }
    }

    fn icon(&self) -> Icon {
        match &self.content {
            Content::Folder(_) | Content::RemoteFolder(_) => Icon::Folder,
            Content::Text(_) => Icon::Text,
            Content::Binary(_) => Icon::Binary,
            Content::Image(_) => Icon::Image,
            Content::Web(_) => Icon::Globe,
            Content::Diffs(_) => Icon::Compare,
        }
    }

    fn is_modified(&self) -> bool {
        if self.remote.iter().flatten().any(|f| f.pending) {
            return true;
        }
        match &self.content {
            Content::Folder(v) => v.has_archive_changes() || v.has_remote_changes(),
            Content::Web(_) | Content::RemoteFolder(_) => false,
            Content::Text(v) => v.is_modified(),
            Content::Binary(v) => v.is_modified(),
            Content::Image(v) => v.is_modified(),
            Content::Diffs(v) => v.is_modified(),
        }
    }

    fn status_line(&self) -> String {
        self.content.status_line()
    }

    /// Saves changes; for a folder compare, repacks every archive side with pending edits
    /// back into its archive file (see [`App::mark_origin_folder_dirty`]), but for those slow
    /// to repack, which [`OxideMergeApp::after_save`] writes on another thread.
    fn save(&mut self) -> anyhow::Result<()> {
        match &mut self.content {
            Content::Folder(v) => match v.save_archives().1 {
                errors if errors.is_empty() => Ok(()),
                errors => anyhow::bail!("{}", errors.join("\n")),
            },
            Content::Web(_) | Content::RemoteFolder(_) => Ok(()),
            // Same path as Ctrl+S: merge overwrite / draft confirms are not skipped.
            Content::Text(v) => {
                v.save_command()?;
                anyhow::ensure!(!v.merge_confirm_pending(), "{}", tr("merge.confirm_needed"));
                Ok(())
            }
            Content::Binary(v) => v.save(),
            Content::Image(v) => v.save(),
            Content::Diffs(v) => v.save_modified(),
        }
    }
}

fn content_ui(
    content: &mut Content,
    ui: &mut egui::Ui,
    cfg: &Config,
    colors: &theme::Colors,
    named: &[FltFilter],
) -> Option<FolderAction> {
    match content {
        Content::Text(v) => {
            let options = cfg.comparison_options();
            match v.options_for(&options) {
                Some(o) => v.set_options(&o),
                None => v.set_options(&options),
            }
            v.ui(ui, cfg, colors);
            None
        }
        Content::Binary(v) => {
            v.ui(ui, cfg, colors);
            None
        }
        Content::Image(v) => {
            v.ui(ui, cfg, colors);
            None
        }
        Content::Folder(v) => v.ui(ui, cfg, colors, named),
        Content::RemoteFolder(_) => None,
        Content::Diffs(v) => {
            v.ui(ui, cfg, colors);
            v.open_request.take()
        }
        Content::Web(v) => {
            v.header(ui, cfg, named);
            if let Some(f) = &mut v.formatted {
                f.ui(ui, colors, cfg.location_lane());
            }
            v.inner
                .as_deref_mut()
                .and_then(|c| content_ui(c, ui, cfg, colors, named))
        }
    }
}

/// What a command palette entry does.
#[derive(Clone)]
enum PaletteAction {
    Cmd(Cmd),
    Compare(Vec<String>),
    Settings(OptTab),
    Theme(ThemeMode),
    Toggle(ConfigFlag),
    Inline,
}

/// Selects one on/off setting.
type ConfigFlag = fn(&mut Config) -> &mut bool;

/// Labels of the file manager integration: add, remove, added, removed.
pub const SHELL_KEYS: [&str; 4] = if cfg!(windows) {
    [
        "menu.shell_register",
        "menu.shell_unregister",
        "msg.shell_registered",
        "msg.shell_unregistered",
    ]
} else if cfg!(target_os = "macos") {
    [
        "menu.finder_register",
        "menu.finder_unregister",
        "msg.finder_registered",
        "msg.finder_unregistered",
    ]
} else {
    [
        "menu.fm_register",
        "menu.fm_unregister",
        "msg.fm_registered",
        "msg.fm_unregistered",
    ]
};

/// Menu labels without the trailing ellipsis or colon.
pub(crate) fn plain(label: &str) -> String {
    label.trim_end_matches(['.', '…', ':', '：']).to_string()
}

struct OpenDialog {
    paths: [String; 3],
    /// Whether this stands for the start page's own fields, submitted there, rather than
    /// being a dialog the user opened: it goes away again if connecting for it is cancelled.
    from_start: bool,
    three_way: bool,
    filter: String,
    recursive: bool,
    method: CompareMethod,
    /// Compare rules file to compare with ("" = none).
    rules: String,
    /// The names of the rules files there were when the dialog opened.
    rule_names: Vec<String>,
    kind: Option<FileKind>,
    read_only: [bool; 3],
}

#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
enum OptTab {
    General,
    Theme,
    Compare,
    Rules,
    Folder,
    Media,
    Plugins,
}

impl OptTab {
    const ALL: [(OptTab, Icon, &'static str); 6] = [
        (OptTab::General, Icon::Settings, "opt.tab_general"),
        (OptTab::Compare, Icon::Compare, "opt.tab_compare"),
        (OptTab::Rules, Icon::Check, "opt.rules"),
        (OptTab::Folder, Icon::Folder, "opt.tab_folder"),
        (OptTab::Media, Icon::Image, "opt.tab_media"),
        (OptTab::Plugins, Icon::Bolt, "opt.tab_plugins"),
    ];
}

/// Sample text of the code font in Options: letters that look alike in some fonts, and
/// brackets and an arrow.
const FONT_PREVIEW: &str = "The quick brown fox  0O 1lI {}[] =>";

/// How wide OK and Cancel are, with the gap `dialog_footer` puts between them. The font scale
/// sits in a column that ends on the dialog's right edge, the same edge those buttons are set
/// against, so on a short page the slider has to stop short of them.
/// Width of the fields of the remote connect and sign-in dialogs: as wide as the dialog lets
/// them be ([`widgets::field_width`] stops them at its right edge). A field with a button after
/// it, and the host with its port, take that width together, so their right edges line up.
const REMOTE_FIELD: f32 = f32::INFINITY;

/// Height of the Options dialog's title row and footer at the classic interface size, besides
/// the dialog's margins: what is left of the window is the most its pages may take.
const OPTIONS_CHROME: f32 = 108.0;

/// Width of the fields of the Add rule dialog, at most.
const RULE_FIELD: f32 = 440.0;

/// Room an icon button takes after a field on its row.
fn icon_trailing(ui: &egui::Ui) -> f32 {
    widgets::icon_button_size(ui).x + ui.spacing().item_spacing.x
}

fn dialog_actions_width(ui: &egui::Ui) -> f32 {
    let text = |label: &str, font: FontId, min: f32| {
        let w = ui.fonts_mut(|f| {
            f.layout_no_wrap(label.to_string(), font, egui::Color32::WHITE)
                .size()
                .x
        });
        // `paint_button` adds 20 beside the label, and the buttons are at least `min` wide.
        (w + 20.0).max(min)
    };
    let ok = text(tr("btn.ok"), theme::semibold(theme::size::body()), 96.0);
    let cancel = text(
        tr("btn.cancel"),
        FontId::proportional(theme::size::body()),
        88.0,
    );
    ok + 8.0 + cancel
}

/// The interface and code fonts of Options, under a heading: each with what it is used for, its
/// family, size and a reset, and a sample of the code font in a box like the code views.
fn font_settings(ui: &mut egui::Ui, c: &mut Config) {
    use crate::config::FontChoice;
    use crate::ui::system_fonts;
    widgets::dialog_subheading(ui, tr("opt.fonts"));
    for (id, key, desc, choice, system, mono, range) in [
        (
            "ui_font",
            "opt.ui_font",
            "opt.ui_font_desc",
            &mut c.ui_font,
            system_fonts::ui(),
            false,
            FontChoice::UI_SIZES,
        ),
        (
            "code_font",
            "opt.code_font",
            "opt.code_font_desc",
            &mut c.code_font,
            system_fonts::code(),
            true,
            FontChoice::SIZES,
        ),
    ] {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(key));
            ui.label(
                egui::RichText::new(tr(desc))
                    .size(theme::size::caption())
                    .color(pal(ui).text_dim),
            );
        });
        let name = tr(key);
        ui.horizontal_wrapped(|ui| {
            // As tall as the reset button from the start, so the family, the size and the
            // reset are centered on one line rather than the button growing below it.
            let row = widgets::icon_button_size(ui).y;
            ui.set_min_height(row);
            ui.set_row_height(row);
            // Room for the size and the reset beside the family, in narrow windows too; wide
            // enough otherwise for names such as "System (Microsoft JhengHei UI)" in full.
            let size_width = font_size_width(ui);
            let button = 30.0 + 2.0 * ui.spacing().button_padding.x.min(4.0) + 6.0;
            let width = (ui.available_width() - size_width - button - 16.0).clamp(90.0, 320.0);
            font_family_pick(ui, id, name, choice, system, mono, width);
            widgets::button_row(ui, |ui| {
                font_size_field(ui, id, name, choice, system, &range);
                if widgets::icon_button_enabled(
                    ui,
                    *choice != crate::config::FontChoice::default(),
                    Icon::Undo,
                    tr("opt.font_reset"),
                )
                .clicked()
                {
                    *choice = crate::config::FontChoice::default();
                }
            });
        });
        // The same size as a scale of the desktop's, a stop at a time.
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(tr("opt.font_scale"))
                    .size(theme::size::caption())
                    .color(pal(ui).text_dim),
            );
            let min_scale = if id == "ui_font" {
                FontChoice::UI_MIN_SCALE
            } else {
                FontChoice::CODE_MIN_SCALE
            };
            let decimal = scale_decimal();
            let stops = FontChoice::scale_stops(system, &range, min_scale);
            let labels: Vec<String> = stops
                .iter()
                .map(|&i| FontChoice::format_scale(FontChoice::SCALES[i], decimal))
                .collect();
            let values: Vec<String> = stops
                .iter()
                .map(|&i| {
                    let scale = FontChoice::format_scale(FontChoice::SCALES[i], decimal);
                    let mut pt = points(f64::from(FontChoice::scale_size(system, i, &range)));
                    if decimal == ',' {
                        pt = pt.replace('.', ",");
                    }
                    format!("{scale} ({pt} pt)")
                })
                .collect();
            // A little past the buttons, so the slider and a button never meet. The slider
            // widens itself when the stop labels would otherwise overlap.
            let width = (ui.available_width() - dialog_actions_width(ui) - 8.0).max(0.0);
            if let Some(stop) = widgets::stop_slider(
                ui,
                &format!("{} \u{2013} {}", tr(key), tr("opt.font_scale")),
                &labels,
                &values,
                choice.scale_at(system, &range, min_scale),
                choice.scale_stop(system, &range, min_scale),
                width,
            ) {
                choice.set_scale(system, stop, &range, min_scale);
            }
        });
        ui.add_space(theme::space::SM as f32);
    }
    let p = pal(ui);
    egui::Frame::new()
        .fill(theme::colors(ui.visuals().dark_mode).text_background)
        .stroke(egui::Stroke::new(1.0_f32, p.border))
        .corner_radius(theme::radius::MD)
        .inner_margin(egui::Margin::symmetric(
            theme::space::CONTROL,
            theme::space::SM,
        ))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::horizontal()
                .id_salt("font_preview")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(FONT_PREVIEW)
                            .font(egui::FontId::monospace(c.code_px()))
                            .color(p.text),
                    );
                });
        })
        .response
        .on_hover_text(tr("opt.font_preview_tip"));
}

/// The family of a font in Options: the desktop's first, then the installed ones, those that
/// are fixed-width first when `mono`. A screen reader calls it `name`.
fn font_family_pick(
    ui: &mut egui::Ui,
    id: &str,
    name: &str,
    choice: &mut crate::config::FontChoice,
    system: &crate::ui::system_fonts::SystemFont,
    mono: bool,
    width: f32,
) {
    let system_name = if system.label.is_empty() {
        tr("opt.font_system").to_string()
    } else {
        format!("{} ({})", tr("opt.font_system"), system.label)
    };
    let selected = if choice.family.is_empty() {
        system_name.clone()
    } else {
        choice.family.clone()
    };
    // A width of its own, which the name of the family is cut to when longer.
    let height = ui.spacing().interact_size.y;
    ui.allocate_ui(egui::vec2(width, height), |ui| {
        egui::ComboBox::from_id_salt(id)
            .icon(widgets::combo_chevron)
            .selected_text(&selected)
            .width(width)
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                let search_id = egui::Id::unique((id, "font_search"));
                let mut search = ui
                    .data(|d| d.get_temp::<String>(search_id))
                    .unwrap_or_default();
                ui.add(
                    egui::TextEdit::singleline(&mut search)
                        .hint_text(tr("folder.search_hint"))
                        .desired_width(width),
                )
                .accessible_name(tr("folder.search_hint"));
                let query = search.trim().to_lowercase();
                if widgets::combo_value(ui, &mut choice.family, String::new(), &system_name)
                    .clicked()
                {
                    search.clear();
                    ui.close();
                }
                widgets::pick_sep(ui);
                // The installed fonts may still be being read: the list waits for them, not
                // the window.
                let Some(families) = crate::ui::system_fonts::families_if_ready() else {
                    ui.add_enabled(false, egui::Label::new(tr("opt.font_loading")));
                    ui.data_mut(|d| d.insert_temp(search_id, search));
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                };
                let matches = |f: &&crate::ui::system_fonts::Family| {
                    query.is_empty() || f.name.to_lowercase().contains(&query)
                };
                let first = families.iter().filter(|f| !mono || f.mono).filter(matches);
                let rest = families.iter().filter(|f| mono && !f.mono).filter(matches);
                // Wide enough for the longest name, measured once: the list may hold
                // thousands, all laid out each frame it is open.
                // Again when the interface's font changes, which the width of a sample shows
                // whatever changed in it, or when the installed fonts are read again.
                let sample = widgets::combo_width(ui, ["Wide Font Sample 0123"]).to_bits();
                let generation = crate::ui::system_fonts::generation();
                let width_id = egui::Id::unique((id, "font_list_width", sample, generation));
                let list_width = ui.data(|d| d.get_temp::<f32>(width_id)).unwrap_or_else(|| {
                    let w = widgets::combo_width(ui, families.iter().map(|f| f.name.as_str()));
                    ui.data_mut(|d| d.insert_temp(width_id, w));
                    w
                });
                ui.set_min_width(list_width);
                let mut found = false;
                for f in first.chain(rest) {
                    found = true;
                    // A name is copied only once picked.
                    if widgets::combo_option(ui, choice.family == f.name, &f.name).clicked() {
                        choice.family.clone_from(&f.name);
                        search.clear();
                        ui.close();
                    }
                }
                if !found {
                    ui.label(tr("palette.no_results"));
                }
                ui.data_mut(|d| d.insert_temp(search_id, search));
            })
            .response
            .accessible_name(name)
            .on_hover_text(format!("{}\n{}", tr("opt.font_family_tip"), selected));
    });
}

/// A size in points, without decimals when whole, and with two on a quarter point, such as
/// Windows' 9.75-point interface font, which one decimal would show as 9.8.
fn points(n: f64) -> String {
    let quarters = n * 4.0;
    if n.fract().abs() < 0.05 {
        format!("{n:.0}")
    } else if (quarters - quarters.round()).abs() < 1e-3 && quarters.round() % 2.0 != 0.0 {
        format!("{n:.2}")
    } else {
        format!("{n:.1}")
    }
}

/// Decimal mark for scale labels: a comma in languages that write sizes that way.
fn scale_decimal() -> char {
    match i18n::current_language() {
        "de" | "es" | "fr" | "it" | "pt-BR" | "ru" => ',',
        _ => '.',
    }
}

/// Width of the size box of Options: room for "88.8" in the interface font, whatever its size.
fn size_field_width(ui: &egui::Ui) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let digits = ui.fonts_mut(|f| {
        f.layout_no_wrap("88.8".into(), font, egui::Color32::WHITE)
            .size()
            .x
    });
    digits + 2.0 * ui.spacing().button_padding.x + 8.0
}

/// Width of the size of a font in Options: its box, and "pt · System" beside it, the longest
/// it says.
fn font_size_width(ui: &egui::Ui) -> f32 {
    let text = format!("pt · {}", tr("opt.font_size_system"));
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text_width = ui.fonts_mut(|f| f.layout_no_wrap(text, font, egui::Color32::WHITE).size().x);
    size_field_width(ui) + 2.0 * ui.spacing().item_spacing.x + text_width
}

/// The size of a font in Options: typed in points, and taken when the box is left or Enter
/// is pressed (Escape keeps the size it had). While the font follows the desktop's size, the
/// word saying so is shown after it, dimmed. A screen reader calls it the size of `name`.
fn font_size_field(
    ui: &mut egui::Ui,
    id: &str,
    name: &str,
    choice: &mut crate::config::FontChoice,
    system: &crate::ui::system_fonts::SystemFont,
    range: &std::ops::RangeInclusive<f32>,
) {
    use crate::config::FontChoice;
    let edit_id = egui::Id::unique((id, "size"));
    let text_id = edit_id.with("text");
    let size = choice.size_in(system, range);
    let shown = points(f64::from(size));
    // What is being typed lasts while the box has focus; otherwise it shows the size used.
    let mut text = if ui.memory(|m| m.has_focus(edit_id)) {
        ui.data(|d| d.get_temp::<String>(text_id))
            .unwrap_or_else(|| shown.clone())
    } else {
        shown
    };
    let resp = ui
        .add(
            egui::TextEdit::singleline(&mut text)
                .id(edit_id)
                .desired_width(size_field_width(ui))
                .align(egui::Align2::CENTER_CENTER),
        )
        .accessible_name(format!("{name} \u{2013} {}", tr("col.size")))
        .on_hover_text(trf(
            "opt.font_size_tip",
            &[
                ("min", points(f64::from(*range.start()))),
                ("max", points(f64::from(*range.end()))),
            ],
        ));
    if resp.has_focus() {
        ui.data_mut(|d| d.insert_temp(text_id, text.clone()));
    }
    if resp.lost_focus() {
        let kept = ui.input(|i| i.key_pressed(egui::Key::Escape));
        match FontChoice::typed_size(&text, range) {
            Some(typed) if !kept && (typed - size).abs() >= 0.05 => choice.size = typed,
            _ => {}
        }
        ui.data_mut(|d| d.remove::<String>(text_id));
    }
    ui.label("pt");
    if choice.size <= 0.0 {
        ui.label(
            egui::RichText::new(format!("· {}", tr("opt.font_size_system")))
                .color(pal(ui).text_dim),
        );
    }
}

/// Every setting shown in the Options dialog, by the tab that holds it, for search.
const OPT_INDEX: &[(OptTab, &str)] = &[
    (OptTab::General, "menu.language"),
    (OptTab::General, "view.theme"),
    (OptTab::General, "theme.edit"),
    (OptTab::General, "theme.kde"),
    (OptTab::General, "opt.fonts"),
    (OptTab::General, "opt.ui_font"),
    (OptTab::General, "opt.code_font"),
    (OptTab::General, "opt.tab_size"),
    (OptTab::General, "tab.layout"),
    (OptTab::General, "tab.layout_horizontal"),
    (OptTab::General, "tab.layout_vertical"),
    (OptTab::General, "tab.width"),
    (OptTab::General, "view.layout"),
    (OptTab::General, "view.layout_compact"),
    (OptTab::General, "view.layout_aligned"),
    (OptTab::General, "view.line_numbers"),
    (OptTab::General, "view.location_pane"),
    (OptTab::General, "view.whitespace"),
    (OptTab::General, "view.syntax"),
    (OptTab::General, "opt.high_contrast"),
    (OptTab::General, "opt.reduce_motion"),
    (OptTab::General, "opt.compact"),
    (OptTab::General, "cmd.collapse_unchanged"),
    (OptTab::General, "cmd.word_wrap"),
    (OptTab::General, "opt.backup_on_save"),
    (OptTab::General, "opt.recycle_bin"),
    (OptTab::General, "opt.confirm_ops"),
    (OptTab::General, "opt.restore_session"),
    (OptTab::General, "opt.recovery"),
    (OptTab::Compare, "opt.whitespace"),
    (OptTab::Compare, "opt.ws_compare"),
    (OptTab::Compare, "opt.ws_change"),
    (OptTab::Compare, "opt.ws_all"),
    (OptTab::Compare, "opt.ignore_blank"),
    (OptTab::Compare, "opt.ignore_case"),
    (OptTab::Compare, "opt.ignore_eol"),
    (OptTab::Compare, "opt.ignore_numbers"),
    (OptTab::Compare, "opt.ignore_comments"),
    (OptTab::Compare, "opt.prettify"),
    (OptTab::Compare, "opt.ignore_codepage"),
    (OptTab::Compare, "opt.detect_moved"),
    (OptTab::Compare, "opt.algorithm"),
    (OptTab::Compare, "opt.inline"),
    (OptTab::Compare, "opt.numeric_tolerance"),
    (OptTab::Rules, "opt.rules"),
    (OptTab::Rules, "rules.lines"),
    (OptTab::Rules, "rules.substitutions"),
    (OptTab::Rules, "rules.blocks"),
    (OptTab::Folder, "label.method"),
    (OptTab::Folder, "label.recursive"),
    (OptTab::Folder, "opt.unique_subfolders"),
    (OptTab::Folder, "opt.skip_hidden"),
    (OptTab::Folder, "opt.structured_equal"),
    (OptTab::Folder, "opt.time_tolerance"),
    (OptTab::Folder, "opt.threads"),
    (OptTab::Folder, "opt.open_diff_tabs_limit"),
    (OptTab::Media, "img.threshold"),
    (OptTab::Media, "img.block_size"),
    (OptTab::Media, "img.block_size_auto"),
    (OptTab::Media, "img.align_rows"),
    (OptTab::Media, "opt.bytes_per_line"),
    (OptTab::Plugins, "opt.extract_documents"),
    (OptTab::Plugins, "opt.unpackers_hint"),
    (OptTab::Plugins, "opt.pattern"),
    (OptTab::Plugins, "opt.command"),
];

/// `a => b` lines, as edited in the options dialog.
fn arrow_pairs(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(a, b)| format!("{a} => {b}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reads `a => b` lines like [`parse_arrow_pairs`], except that a line left as [`arrow_pairs`]
/// wrote it is the pair it was written from, whose patterns may hold " => " themselves.
fn edited_pairs(text: &str, old: &[(String, String)]) -> Vec<(String, String)> {
    text.lines()
        .flat_map(|l| {
            old.iter()
                .find(|(a, b)| format!("{a} => {b}") == l)
                .cloned()
                .map_or_else(|| parse_arrow_pairs(l), |p| vec![p])
        })
        .collect()
}

/// Lines (1-based) of `a => b` text that are not read as one pair: without an arrow, or with
/// more than one " => ".
fn unclear_arrow_lines(text: &str, old: &[(String, String)], both: bool) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .filter(|(_, l)| !old.iter().any(|(a, b)| format!("{a} => {b}") == *l))
        .filter(|(_, l)| {
            let pair = parse_arrow_pairs(l);
            let empty = pair
                .first()
                .is_none_or(|(a, b)| a.is_empty() || (both && b.is_empty()));
            empty || l.matches(" => ").count() > 1
        })
        .map(|(i, _)| i + 1)
        .collect()
}

/// Warns about the lines [`unclear_arrow_lines`] finds.
fn arrow_warning(ui: &mut egui::Ui, lines: &[usize]) {
    if lines.is_empty() {
        return;
    }
    let lines = lines
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    ui.label(
        egui::RichText::new(trf("rules.unclear_lines", &[("lines", lines)]))
            .small()
            .color(pal(ui).warning),
    );
}

/// Reads `a => b` lines. The spaced arrow is looked for first, so a pattern may hold `=>`; spaces
/// around the patterns are kept, as they are part of them.
fn parse_arrow_pairs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            l.split_once(" => ")
                .or_else(|| {
                    // "a =>" or "=> b": the space on the arrow's side goes with the arrow.
                    let (a, b) = l.split_once("=>")?;
                    Some((
                        a.strip_suffix(' ').unwrap_or(a),
                        b.strip_prefix(' ').unwrap_or(b),
                    ))
                })
                .map(|(a, b)| (a.to_string(), b.to_string()))
        })
        .filter(|(a, _)| !a.is_empty())
        .collect()
}

/// A warning naming the first of `patterns` that is not a valid regular expression; such
/// patterns are left out of the compare.
fn regex_warning(ui: &mut egui::Ui, patterns: impl IntoIterator<Item = String>) {
    thread_local! {
        static VALID: std::cell::RefCell<std::collections::HashMap<String, bool>> = Default::default();
    }
    let valid = |p: &String| {
        VALID.with_borrow_mut(|known| {
            if known.len() > 512 {
                known.clear();
            }
            *known
                .entry(p.clone())
                .or_insert_with(|| regex::Regex::new(p).is_ok())
        })
    };
    let bad = patterns.into_iter().find(|p| !p.is_empty() && !valid(p));
    if let Some(bad) = bad {
        ui.label(
            egui::RichText::new(trf("opt.invalid_regex", &[("pattern", bad)]))
                .small()
                .color(pal(ui).danger),
        );
    }
}

/// Saves the rules file being edited in the options; false, with the reason shown, when it
/// cannot be.
fn save_rule_edit(d: &mut OptionsDialog) -> bool {
    let Some(e) = &d.rule_edit else {
        return true;
    };
    let dir = e
        .original
        .as_ref()
        .and_then(|o| o.path.parent().map(Path::to_path_buf))
        .or_else(rules::dir);
    let Some(dir) = dir else {
        d.rule_error = Some(tr("msg.no_config").into());
        return false;
    };
    if e.unclear() {
        d.rule_error = Some(tr("rules.fix_unclear").into());
        return false;
    }
    let set = e.to_set(&dir);
    let old = e.original.clone();
    let renamed = old.as_ref().filter(|o| o.path != set.path);
    // A new case of the name is the same file where names ignore case (macOS, Windows), unless
    // the folder lists a file of exactly that name.
    let listed = |p: &Path| {
        let name = p.file_name();
        p.parent()
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .is_some_and(|rd| {
                rd.flatten()
                    .any(|e| Some(e.file_name().as_os_str()) == name)
            })
    };
    let same_name = rules::same_name;
    let recased = renamed.is_some_and(|o| same_name(&o.name, &set.name)) && !listed(&set.path);
    // Names that differ in case only would be two files where names keep their case (Linux),
    // of which the list shows one.
    let taken = d
        .rule_sets
        .iter()
        .any(|s| same_name(&s.name, &set.name) && !old.as_ref().is_some_and(|o| o.path == s.path));
    if (old.is_none() || renamed.is_some()) && (taken || (!recased && set.path.exists())) {
        d.rule_error = Some(trf("rules.exists", &[("name", set.name.clone())]));
        return false;
    }
    let moved = match renamed {
        Some(o) if recased => std::fs::rename(&o.path, &set.path).map(|()| Some(o)),
        _ => Ok(None),
    };
    let saved = moved.and_then(|moved| {
        set.save().inspect_err(|_| {
            // The file goes back to its name, which the editor still knows it by.
            if let Some(o) = moved {
                let _ = std::fs::rename(&set.path, &o.path);
            }
        })
    });
    if let Err(err) = saved {
        d.rule_error = Some(err.to_string());
        return false;
    }
    let mut left = None;
    if let Some(o) = renamed {
        if !recased {
            if let Err(err) = std::fs::remove_file(&o.path) {
                let file = o.path.display().to_string();
                left = Some(format!(
                    "{}: {err}",
                    trf("msg.cannot_delete", &[("file", file)])
                ));
            }
        }
        if rules::picks(&d.cfg.rules, o, &d.rule_sets) {
            d.cfg.rules = set.name.clone();
        }
        d.rules_renamed.push((o.clone(), set.name.clone()));
    }
    d.rule_edit = None;
    d.rule_error = left;
    d.rule_discard = false;
    d.rule_sets = rules::list();
    d.rules_touched = true;
    true
}

/// Whether the rules file being edited may be left: unchanged, or left once already since its
/// changes were shown to be unsaved.
fn may_leave_rule_edit(d: &mut OptionsDialog) -> bool {
    if d.rule_discard || !d.rule_edit.as_ref().is_some_and(RuleEdit::changed) {
        d.rule_discard = false;
        return true;
    }
    d.rule_discard = true;
    d.tab = OptTab::Rules;
    d.rule_error = Some(tr("rules.unsaved_edit").into());
    false
}

/// Imports rules files into the rules folder; what happened, and whether some failed.
fn import_rules(files: &[PathBuf]) -> (String, bool) {
    let Some(dir) = rules::dir() else {
        return (tr("msg.no_config").into(), true);
    };
    let dirs = rules::dirs();
    // Preview first: refuse a write when nothing would be added or already present
    // (every file failed schema/parse), and surface rename-on-conflict names via import.
    let preview = rules::preview_import(&dir, files, &dirs);
    if preview.added.is_empty() && preview.present.is_empty() {
        return copied_rules(&preview, "rules.imported");
    }
    copied_rules(&rules::import_into(&dir, files, &dirs), "rules.imported")
}

/// What copying rules files did, the copies named with `added_key`; and whether some failed.
fn copied_rules(done: &rules::Imported, added_key: &'static str) -> (String, bool) {
    let mut parts = Vec::new();
    for (key, names) in [
        (added_key, &done.added),
        ("rules.present", &done.present),
        ("rules.not_rules", &done.failed),
        ("rules.not_saved", &done.unsaved),
    ] {
        if !names.is_empty() {
            parts.push(trf(key, &[("names", names.join(", "))]));
        }
    }
    let failed = !done.failed.is_empty() || !done.unsaved.is_empty();
    (parts.join(" · "), failed)
}

/// The compare rules files in the options: which one is used by default, and editing them.
fn rules_options(ui: &mut egui::Ui, d: &mut OptionsDialog) {
    widgets::dialog_hint(ui, tr("opt.rules_hint"));
    widgets::dialog_hint(ui, tr("rules.persistence_hint"));
    let mut edit: Option<Option<RuleSet>> = None;
    let mut delete: Option<RuleSet> = None;
    let mut duplicate: Option<RuleSet> = None;
    let mut import: Vec<PathBuf> = Vec::new();
    // `Some(None)` exports every rules file.
    let mut export: Option<Option<RuleSet>> = None;
    // Long names and descriptions wrap or are shortened, rather than widening the dialog
    // past a small window.
    // The name and the description share what Edit / Duplicate / Delete leave (long locales).
    let text_width = ((ui.available_width() - 280.0) / 2.0).clamp(80.0, 200.0);
    egui::Grid::new("rules_grid")
        .num_columns(5)
        .max_col_width(text_width)
        .striped(true)
        .show(ui, |ui| {
            if widgets::radio(ui, d.cfg.rules.is_empty(), tr("rules.none")).clicked() {
                d.cfg.rules.clear();
            }
            ui.end_row();
            for set in &d.rule_sets {
                let on = rules::picks(&d.cfg.rules, set, &d.rule_sets);
                if widgets::radio(ui, on, &set.name)
                    .on_hover_text(set.path.display().to_string())
                    .clicked()
                {
                    d.cfg.rules = set.name.clone();
                }
                let about = if set.description.is_empty() {
                    trf("rules.count", &[("n", set.count().to_string())])
                } else {
                    set.description.clone()
                };
                ui.add(
                    egui::Label::new(egui::RichText::new(about).small().color(pal(ui).text_dim))
                        .truncate(),
                );
                let editing = d
                    .rule_edit
                    .as_ref()
                    .and_then(|e| e.original.as_ref())
                    .is_some_and(|o| o.path == set.path);
                // Small buttons inside the list, as the Filters dialog's are.
                if widgets::compact_toggle_button(ui, editing, tr("btn.edit")).clicked() {
                    edit = Some(Some(set.clone()));
                }
                if widgets::compact_button(ui, tr("rules.duplicate")).clicked() {
                    duplicate = Some(set.clone());
                }
                let confirming = d.rule_delete.as_deref() == Some(set.name.as_str());
                let label = tr(if confirming {
                    "rules.confirm_delete"
                } else {
                    "cmd.delete"
                });
                if widgets::compact_button(ui, label).clicked() {
                    if confirming {
                        delete = Some(set.clone());
                    } else {
                        d.rule_delete = Some(set.name.clone());
                    }
                }
                ui.end_row();
            }
        });
    // Wrapped, as the labels are long in some languages: one row would widen the dialog past
    // a small window.
    ui.horizontal_wrapped(|ui| {
        // The same buttons as the Filters dialog's row of actions.
        if widgets::bar_secondary_button(ui, tr("rules.new")).clicked() {
            edit = Some(None);
        }
        if widgets::bar_secondary_button(ui, tr("rules.open_folder")).clicked() {
            if let Some(dir) = rules::dir() {
                d.rule_error = open_folder(&dir).err();
            }
        }
        if widgets::bar_secondary_button(ui, tr("filters.reload")).clicked() {
            d.rule_sets = rules::list();
        }
        ui.separator();
        if widgets::bar_secondary_button(ui, tr("rules.import")).clicked() {
            let files = rfd::FileDialog::new()
                .set_title(tr("rules.import"))
                .add_filter(tr("rules.file_type"), &[rules::EXT])
                .ask_files();
            if let Some(files) = files {
                import = files;
            }
        }
        // A plain disabled button when there is nothing to export: a disabled menu needs a
        // nested layout, which a wrapped row squeezes into a narrow column.
        if d.rule_sets.is_empty() {
            widgets::bar_secondary_button_enabled(ui, false, tr("rules.export"));
        } else {
            let export_button = widgets::bar_secondary_button(ui, tr("rules.export"));
            egui::Popup::menu(&export_button).show(|ui| {
                widgets::menu_setup(ui);
                widgets::menu_scroll(ui, |ui| {
                    for set in &d.rule_sets {
                        if ui.button(&set.name).clicked() {
                            export = Some(Some(set.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button(tr("rules.export_all")).clicked() {
                        export = Some(None);
                        ui.close();
                    }
                });
            });
        }
    });
    // Another action disarms a delete waiting to be confirmed, and replaces an earlier note.
    if edit.is_some() || duplicate.is_some() || !import.is_empty() || export.is_some() {
        d.rule_delete = None;
        d.rule_note = None;
    }
    if let Some(set) = duplicate {
        let copy = set.duplicate();
        match copy.save() {
            Ok(()) => {
                d.cfg.rules = copy.name.clone();
                d.rule_sets = rules::list();
                d.rule_note = Some(trf("rules.duplicated", &[("name", copy.name.clone())]));
                d.rule_error = None;
                d.rules_touched = true;
            }
            Err(e) => {
                d.rule_error = Some(e.to_string());
                d.rule_note = None;
            }
        }
    }
    if !import.is_empty() {
        let (msg, failed) = import_rules(&import);
        if failed {
            (d.rule_error, d.rule_note) = (Some(msg), None);
        } else {
            (d.rule_error, d.rule_note) = (None, Some(msg));
        }
        d.rule_sets = rules::list();
        d.rules_touched = true;
    }
    match export {
        Some(Some(set)) => {
            let path = rfd::FileDialog::new()
                .set_title(tr("rules.export"))
                .add_filter(tr("rules.file_type"), &[rules::EXT])
                .set_file_name(format!("{}.{}", set.name, rules::EXT))
                .ask_save();
            if let Some(path) = path {
                match rules::export_to(&set, &path) {
                    Ok(()) => {
                        d.rule_note =
                            Some(trf("msg.saved", &[("file", path.display().to_string())]));
                        d.rule_error = None;
                    }
                    Err(e) => d.rule_error = Some(e.to_string()),
                }
            }
        }
        Some(None) => {
            let dir = rfd::FileDialog::new()
                .set_title(tr("rules.export_all"))
                .ask_folder();
            if let Some(dir) = dir {
                let done = rules::export_all(&d.rule_sets, &dir);
                let (mut msg, failed) = copied_rules(&done, "rules.exported");
                if done.present.is_empty() && !failed {
                    msg = trf(
                        "rules.exported_all",
                        &[
                            ("n", done.added.len().to_string()),
                            ("folder", dir.display().to_string()),
                        ],
                    );
                }
                if failed {
                    (d.rule_error, d.rule_note) = (Some(msg), None);
                } else {
                    (d.rule_error, d.rule_note) = (None, Some(msg));
                }
            }
        }
        None => {}
    }
    if let Some(set) = delete {
        d.rule_delete = None;
        match std::fs::remove_file(&set.path) {
            Ok(()) => {
                if rules::picks(&d.cfg.rules, &set, &d.rule_sets) {
                    d.cfg.rules.clear();
                }
                let path = d
                    .rule_edit
                    .as_ref()
                    .and_then(|e| e.original.as_ref())
                    .map(|o| &o.path);
                if path == Some(&set.path) {
                    d.rule_edit = None;
                }
                d.rule_sets = rules::list();
                d.rules_touched = true;
                d.rules_renamed.push((set, String::new()));
            }
            Err(e) => d.rule_error = Some(e.to_string()),
        }
    }
    if edit.is_some() && d.rule_edit.as_ref().is_some_and(RuleEdit::changed) {
        d.rule_error = Some(tr("rules.editing").into());
        edit = None;
    }
    let started = edit.is_some();
    if let Some(original) = edit {
        let mut name = tr("rules.new_name").to_string();
        let mut k = 2;
        while d.rule_sets.iter().any(|s| rules::same_name(&s.name, &name)) {
            name = format!("{} {k}", tr("rules.new_name"));
            k += 1;
        }
        d.rule_edit = Some(RuleEdit::new(original, &name));
        d.rule_error = None;
        d.rule_discard = false;
    }
    let mut save = false;
    let mut cancel = false;
    let mut edited = false;
    if let Some(e) = &mut d.rule_edit {
        ui.add_space(theme::space::SM as f32);
        let editor = egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::Grid::new("rule_edit_grid")
                .num_columns(2)
                .spacing([theme::space::MD as f32, theme::space::SM as f32])
                .show(ui, |ui| {
                    let caption = ui.label(tr("col.name")).id;
                    ui.horizontal(|ui| {
                        edited |= ui
                            .add(egui::TextEdit::singleline(&mut e.name).desired_width(320.0))
                            .labelled_by(caption)
                            .changed();
                        let saved = rules::file_name(&e.name);
                        if saved != e.name.trim() {
                            ui.label(
                                egui::RichText::new(trf("rules.saved_as", &[("name", saved)]))
                                    .size(theme::size::small())
                                    .color(pal(ui).warning),
                            );
                        }
                    });
                    ui.end_row();
                    let caption = ui.label(tr("filters.desc")).id;
                    edited |= ui
                        .add(
                            egui::TextEdit::singleline(&mut e.description)
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(caption)
                        .changed();
                    ui.end_row();
                });
            let list = |ui: &mut egui::Ui,
                        title: &'static str,
                        hint: &'static str,
                        text: &mut String,
                        rows| {
                widgets::dialog_subheading(ui, tr(title));
                widgets::dialog_hint(ui, tr(hint));
                ui.add(
                    egui::TextEdit::multiline(text)
                        .code_editor()
                        .desired_rows(rows)
                        .desired_width(f32::INFINITY),
                )
                .accessible_name(tr(title))
                .changed()
            };
            edited |= list(ui, "rules.lines", "opt.line_filters_hint", &mut e.lines, 3);
            regex_warning(ui, e.lines.lines().map(String::from));
            edited |= list(
                ui,
                "rules.substitutions",
                "opt.substitutions_hint",
                &mut e.substitutions,
                3,
            );
            let old_subs: Vec<(String, String)> = e
                .original
                .iter()
                .flat_map(|o| &o.substitutions)
                .map(|s| (s.find.clone(), s.replace.clone()))
                .collect();
            regex_warning(
                ui,
                edited_pairs(&e.substitutions, &old_subs)
                    .into_iter()
                    .map(|(a, _)| a),
            );
            arrow_warning(ui, &unclear_arrow_lines(&e.substitutions, &old_subs, false));
            edited |= list(
                ui,
                "rules.blocks",
                "opt.block_filters_hint",
                &mut e.blocks,
                2,
            );
            let old_blocks: Vec<(String, String)> = e
                .original
                .iter()
                .flat_map(|o| &o.ignore_blocks)
                .map(|b| (b.start.clone(), b.end.clone()))
                .collect();
            regex_warning(
                ui,
                edited_pairs(&e.blocks, &old_blocks)
                    .into_iter()
                    .flat_map(|(a, b)| [a, b]),
            );
            arrow_warning(ui, &unclear_arrow_lines(&e.blocks, &old_blocks, true));
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, tr("rules.save")).clicked() {
                    save = true;
                }
                if widgets::secondary_button(ui, tr("btn.cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if started {
            editor.response.scroll_to_me(Some(Align::Min));
        }
    }
    if edited {
        // The changes shown to be unsaved are not these anymore.
        d.rule_discard = false;
        d.rule_note = None;
    }
    if let Some(err) = &d.rule_error {
        ui.label(
            egui::RichText::new(err.as_str())
                .small()
                .color(pal(ui).danger),
        );
    }
    if let Some(note) = &d.rule_note {
        ui.label(
            egui::RichText::new(note.as_str())
                .small()
                .color(pal(ui).success),
        );
    }
    if save {
        save_rule_edit(d);
    }
    if cancel && may_leave_rule_edit(d) {
        d.rule_edit = None;
        d.rule_error = None;
    }
}

/// Tip / description keys searched alongside the setting title.
const OPT_SEARCH_EXTRA: &[(&str, &str)] = &[
    ("opt.ignore_eol", "opt.ignore_eol"),
    ("opt.extract_documents", "opt.extract_documents_hint"),
    ("opt.highlight_limit", "opt.highlight_limit_tip"),
    ("opt.recovery", "opt.recovery_tip"),
    ("opt.recovery_keep", "opt.recovery_keep_tip"),
    ("opt.open_diff_tabs_limit", "opt.open_diff_tabs_limit_tip"),
    ("theme.kde", "theme.kde_tip"),
    ("theme.edit", "theme.edit_tip"),
    ("tab.layout_horizontal", "tab.layout_horizontal_desc"),
    ("tab.layout_vertical", "tab.layout_vertical_desc"),
    ("view.layout_compact", "view.layout_help"),
    ("view.layout_aligned", "view.layout_help"),
    ("opt.unpackers_hint", "opt.unpackers_hint"),
];

/// Settings whose label or tip contains `query` (case-insensitive), with the tab that holds them.
fn search_options(query: &str) -> Vec<(OptTab, String)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let tip_of = |key: &str| -> String {
        OPT_SEARCH_EXTRA
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, tip)| tr(tip).to_lowercase())
            .unwrap_or_default()
    };
    OPT_INDEX
        .iter()
        .map(|&(t, key)| {
            let label = tr(key).trim_end_matches([':', '.', '…']).to_string();
            (t, label, key)
        })
        .filter(|(_, label, key)| {
            label.to_lowercase().contains(&q)
                || tip_of(key).contains(&q)
                || key.to_lowercase().contains(&q)
        })
        .map(|(t, label, _)| (t, label))
        .collect()
}

struct OptionsDialog {
    /// The saved appearance before Options started previewing changes.
    original_dark_mode: bool,
    cfg: Config,
    tab: OptTab,
    search: String,
    rule_sets: Vec<RuleSet>,
    rule_edit: Option<RuleEdit>,
    /// Rules file waiting for a second click on Delete.
    rule_delete: Option<String>,
    rule_error: Option<String>,
    /// Whether leaving the rules file being edited was refused once, its changes being unsaved.
    rule_discard: bool,
    /// What the last import or export did.
    rule_note: Option<String>,
    /// Whether rules files were saved or deleted.
    rules_touched: bool,
    /// Rules files renamed, with their new names, or deleted ("").
    rules_renamed: Vec<(RuleSet, String)>,
    /// The editor shown in the dedicated Theme editor dialog.
    theme: Option<ThemeEditor>,
    /// The Options tab and draft to restore when the editor was opened from Options.
    theme_return: Option<(OptTab, Config)>,
}

/// A compare rules file being edited in the options, its lists as text.
struct RuleEdit {
    /// The file as it was; none for a new one.
    original: Option<RuleSet>,
    name: String,
    description: String,
    lines: String,
    substitutions: String,
    blocks: String,
    /// The texts as the editor opened with them.
    start: [String; 5],
}

impl RuleEdit {
    fn new(original: Option<RuleSet>, name: &str) -> RuleEdit {
        let set = original.clone().unwrap_or_default();
        let pairs = |v: Vec<(String, String)>| arrow_pairs(&v);
        let mut edit = RuleEdit {
            name: original
                .as_ref()
                .map_or(name.to_string(), |s| s.name.clone()),
            description: set.description.clone(),
            lines: set.ignore_lines.join("\n"),
            substitutions: pairs(
                set.substitutions
                    .iter()
                    .map(|s| (s.find.clone(), s.replace.clone()))
                    .collect(),
            ),
            blocks: pairs(
                set.ignore_blocks
                    .iter()
                    .map(|b| (b.start.clone(), b.end.clone()))
                    .collect(),
            ),
            original,
            start: Default::default(),
        };
        edit.start = edit.texts();
        edit
    }

    fn texts(&self) -> [String; 5] {
        [
            self.name.clone(),
            self.description.clone(),
            self.lines.clone(),
            self.substitutions.clone(),
            self.blocks.clone(),
        ]
    }

    fn changed(&self) -> bool {
        self.texts() != self.start
    }

    /// Whether some `a => b` line is not read as one rule.
    fn unclear(&self) -> bool {
        let old = self.original.clone().unwrap_or_default();
        let subs: Vec<(String, String)> = old
            .substitutions
            .into_iter()
            .map(|s| (s.find, s.replace))
            .collect();
        let blocks: Vec<(String, String)> = old
            .ignore_blocks
            .into_iter()
            .map(|b| (b.start, b.end))
            .collect();
        !unclear_arrow_lines(&self.substitutions, &subs, false).is_empty()
            || !unclear_arrow_lines(&self.blocks, &blocks, true).is_empty()
    }

    /// The edited rules, as a file in `dir` unless it keeps the name it had.
    fn to_set(&self, dir: &Path) -> RuleSet {
        let mut set = RuleSet::new(dir, &self.name);
        // A file whose name is not one made for a new file (say "a:b") keeps it while unchanged.
        if let Some(o) = self
            .original
            .as_ref()
            .filter(|o| o.name == set.name || o.name == self.name.trim())
        {
            set.name = o.name.clone();
            set.path = o.path.clone();
        }
        set.description = self.description.trim().to_string();
        set.ignore_lines = self
            .lines
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(String::from)
            .collect();
        let old = self.original.clone().unwrap_or_default();
        let subs: Vec<(String, String)> = old
            .substitutions
            .into_iter()
            .map(|s| (s.find, s.replace))
            .collect();
        set.substitutions = edited_pairs(&self.substitutions, &subs)
            .into_iter()
            .map(|(find, replace)| rules::Substitution { find, replace })
            .collect();
        let blocks: Vec<(String, String)> = old
            .ignore_blocks
            .into_iter()
            .map(|b| (b.start, b.end))
            .collect();
        set.ignore_blocks = edited_pairs(&self.blocks, &blocks)
            .into_iter()
            .filter(|(_, end)| !end.is_empty())
            .map(|(start, end)| rules::Block { start, end })
            .collect();
        // Keep optional compare options from the file; the text editor does not edit them.
        set.compare = self.original.as_ref().and_then(|o| o.compare.clone());
        set
    }
}

/// Adding a rule picked in a compare to a compare rules file.
struct RuleDialog {
    /// Tab the rule was picked in.
    tab: u64,
    draft: RuleDraft,
    names: Vec<String>,
    /// Rules file to add to (a name or path); a new one when there is no such file.
    target: String,
}

fn open_folder(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    crate::ui::folder_view::system_open(dir)
}

/// Line or item counts of the active compare.
struct StatsDialog {
    columns: Vec<String>,
    rows: Vec<(String, Vec<String>)>,
}

/// Tools → Comparison diagnostics: key/value explanation for the active text compare.
struct DiagnosticsDialog {
    rows: Vec<(String, String)>,
    summary: String,
}

type CommitsRx = std::sync::mpsc::Receiver<Vec<(String, String)>>;

/// A log of recent revisions being read on another thread. Dropping it (when a newer path's log
/// replaces it, or the dialog closes) stops its `svn` or `hg` process.
struct LogJob {
    path: String,
    rx: CommitsRx,
    started: std::time::Instant,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for LogJob {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// What the revision dialog does about its list on this frame.
#[derive(Debug, PartialEq)]
enum LogStep {
    /// Nothing to start.
    Idle,
    /// Look again after this long: typing has not paused yet, or an earlier path's log is
    /// still let finish.
    WaitFor(std::time::Duration),
    /// Start this path's log, stopping an earlier path's that is still running.
    Start,
}

/// `pending`: the list is not for the typed path and no log for it runs. `typing`: how long
/// the path has stayed the same. `running`: how long an earlier path's log has run, if one does.
fn log_step(
    pending: bool,
    typing: std::time::Duration,
    running: Option<std::time::Duration>,
) -> LogStep {
    if !pending {
        return LogStep::Idle;
    }
    if typing < GIT_LOG_DELAY {
        return LogStep::WaitFor(GIT_LOG_DELAY - typing);
    }
    match running {
        // let it finish for a while rather than piling up `svn log`s on a slow server
        Some(ran) if ran < STALE_LOG => LogStep::WaitFor(STALE_LOG - ran),
        _ => LogStep::Start,
    }
}

struct GitDialog {
    path: String,
    rev: String,
    /// Recent commits of `commits_for`: short hash and subject.
    commits: Vec<(String, String)>,
    commits_for: String,
    /// Recent revisions being read.
    commits_job: Option<LogJob>,
    /// The path as last typed and when, so `git log` waits until typing pauses.
    typed: (String, std::time::Instant),
    /// Example revisions for the system holding the typed path, found on another thread when
    /// the path changes, since that looks through every parent folder (slow on a network share).
    rev_hint: &'static str,
    /// The path `rev_hint` was found for.
    hint_for: String,
    /// The hint being found, and the path it is for: one at a time, once typing pauses.
    hint_job: Option<(String, std::sync::mpsc::Receiver<&'static str>)>,
}

/// Which path field a remote connection dialog started from, and so which one its fetch fills
/// in once it is done.
#[derive(Clone, Copy)]
enum RemoteTarget {
    /// A side of the start page's compare form.
    Start(usize),
    /// A side of the Open dialog.
    Open(usize),
    /// A typed SFTP address to resolve before resuming a submitted comparison.
    Compare(usize),
    /// No field: what was selected in the chooser's list, compared with each other once
    /// fetched.
    Selected,
}

/// How the remote connection dialog signs in. FTP has only a password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SignIn {
    Password,
    /// A private key file and its passphrase.
    Key,
    /// The keys `ssh-agent` holds, and those of `~/.ssh/config` or `~/.ssh/id_*`.
    Agent,
}

/// *File → Compare over SFTP or FTP*: a protocol, a server, a user name, how to sign in, and
/// the file or folder to fetch from it.
struct RemoteDialog {
    target: RemoteTarget,
    protocol: remote::Protocol,
    host: String,
    port: String,
    port_given: bool,
    user: String,
    sign_in: SignIn,
    password: String,
    show_password: bool,
    key_path: String,
    passphrase: String,
    remote_path: String,
    list_folder: bool,
    /// The server's folders and files, shown to pick `remote_path` from.
    browse: Option<RemoteBrowse>,
    /// Whether what the chooser's *OK* takes is fetched at once: it was opened by *Connect*
    /// with no remote path named, rather than by the folder button to fill the path in.
    fetch_chosen: bool,
    /// Whether the dialog has just opened, and still has to put the keyboard in the first
    /// field left to fill in.
    focus: bool,
    /// Why the dialog is shown though it was not asked for, as the key of its words: signing
    /// in to a typed address without it did not work.
    note: Option<&'static str>,
    /// A proxy to connect through, and its password when the URL has a user.
    proxy: String,
    proxy_password: String,
    /// FTP in active mode.
    active: bool,
    /// FTPS: a client certificate, and its key when not in the same file.
    client_cert: String,
    client_key: String,
}

impl RemoteDialog {
    fn new(target: RemoteTarget) -> Self {
        Self {
            target,
            protocol: remote::Protocol::Sftp,
            host: String::new(),
            port: "22".to_string(),
            port_given: false,
            user: String::new(),
            sign_in: SignIn::Password,
            password: String::new(),
            show_password: false,
            key_path: String::new(),
            passphrase: String::new(),
            remote_path: String::new(),
            list_folder: false,
            browse: None,
            fetch_chosen: false,
            focus: true,
            note: None,
            proxy: String::new(),
            proxy_password: String::new(),
            active: false,
            client_cert: String::new(),
            client_key: String::new(),
        }
    }

    /// Takes apart an address typed or pasted into the host field, `sftp://ann@host:2222/path`
    /// or `ann@host`, into the fields it names; whether it was one.
    fn split_host(&mut self) -> bool {
        let mut text = self.host.trim().to_string();
        if text.contains("://") {
            use crate::core::remote_url;
            let parsed = remote_url::parse_input(&text);
            remote::wipe(&mut text);
            let Ok((url, password)) = parsed else {
                return false;
            };
            if url.protocol != self.protocol {
                self.set_protocol(url.protocol);
            }
            remote::wipe(&mut self.host);
            self.host = url.host;
            self.port = url.port.to_string();
            self.port_given = url.port_given;
            if let Some(user) = url.user {
                self.user = user;
            }
            if url.path != "." {
                self.remote_path = url.path;
            }
            if let Some(password) = password.filter(|p| !p.is_empty()) {
                remote::wipe(&mut self.password);
                self.password = password;
                self.sign_in = SignIn::Password;
            }
            return true;
        }
        match text.split_once('@') {
            Some((user, host)) if !user.is_empty() && !host.is_empty() && !host.contains('@') => {
                self.user = user.to_string();
                self.host = host.to_string();
                true
            }
            _ => false,
        }
    }

    /// The proxy the field names, if any.
    fn proxy(&self) -> anyhow::Result<Option<crate::core::net::Proxy>> {
        if self.proxy.trim().is_empty() {
            return Ok(None);
        }
        let mut proxy = crate::core::net::Proxy::parse(&self.proxy)?;
        if !self.proxy_password.is_empty() {
            proxy.password = Some(self.proxy_password.clone());
        }
        Ok(Some(proxy))
    }

    /// Moves a password typed into the proxy URL to its own field, where it is not shown and is
    /// wiped with the dialog.
    fn hide_proxy_password(&mut self) {
        let Ok(mut proxy) = crate::core::net::Proxy::parse(&self.proxy) else {
            return;
        };
        let Some(mut password) = proxy.password.take() else {
            return;
        };
        if self.proxy_password.is_empty() {
            self.proxy_password = password;
        } else {
            remote::wipe(&mut password);
        }
        let mut typed = std::mem::replace(&mut self.proxy, proxy.url());
        remote::wipe(&mut typed);
    }

    /// The connection the fields describe, once every one it needs is filled in. A user name
    /// is optional over SFTP, where `~/.ssh/config` or the local user's name stands in.
    fn conn(&self) -> Option<remote::RemoteConnection> {
        let port = self.port.trim().parse().ok()?;
        let sign_in = self.sign_in();
        if self.host.trim().is_empty()
            || (self.user.trim().is_empty() && self.protocol.is_ftp())
            || (sign_in == SignIn::Key && self.key_path.trim().is_empty())
        {
            return None;
        }
        let tls = matches!(
            self.protocol,
            remote::Protocol::Ftps | remote::Protocol::FtpsImplicit
        );
        let file =
            |text: &str| (tls && !text.trim().is_empty()).then(|| PathBuf::from(text.trim()));
        let options = remote::ConnOptions {
            proxy: self.proxy().ok()?,
            active: self.protocol.is_ftp() && self.active,
            client_cert: file(&self.client_cert),
            client_key: file(&self.client_key).filter(|_| !self.client_cert.trim().is_empty()),
            in_place: false,
            port_given: self.port_given,
        };
        let auth = match sign_in {
            SignIn::Key => remote::Auth::Key {
                path: PathBuf::from(self.key_path.trim()),
                passphrase: self.passphrase.clone(),
            },
            SignIn::Agent => remote::Auth::Agent,
            SignIn::Password => remote::Auth::Password(self.password.clone()),
        };
        Some(remote::RemoteConnection {
            protocol: self.protocol,
            host: self.host.trim().to_string(),
            port,
            user: self.user.trim().to_string(),
            auth,
            options,
        })
    }

    /// How the dialog signs in: as chosen over SFTP, and always with a password over FTP.
    fn sign_in(&self) -> SignIn {
        if self.protocol.is_ftp() {
            SignIn::Password
        } else {
            self.sign_in
        }
    }

    /// Fills the fields in from a server connected to before. What was typed as a password or
    /// passphrase was for another server, so it is wiped; the remote path stays.
    fn fill(&mut self, r: &crate::config::RecentRemote) {
        self.protocol = remote::Protocol::from_scheme(&r.protocol).unwrap_or_default();
        self.port_given = false;
        self.host = r.host.clone();
        self.port = if r.port.trim().is_empty() {
            self.protocol.default_port().to_string()
        } else {
            r.port.clone()
        };
        self.user = r.user.clone();
        self.sign_in = match r.sign_in.as_str() {
            "key" => SignIn::Key,
            "agent" => SignIn::Agent,
            _ => SignIn::Password,
        };
        self.key_path = r.key_path.clone();
        remote::wipe(&mut self.password);
        self.show_password = false;
        remote::wipe(&mut self.passphrase);
        remote::wipe(&mut self.proxy_password);
        self.proxy = r.proxy.clone();
        self.active = r.active;
        self.client_cert = r.client_cert.clone();
        self.client_key = r.client_key.clone();
        self.browse = None;
    }

    /// The server among `recent` the fields name, if any.
    fn recent(&self, recent: &[crate::config::RecentRemote]) -> Option<usize> {
        recent.iter().position(|r| {
            r.protocol == self.protocol.scheme()
                && r.host.eq_ignore_ascii_case(self.host.trim())
                && r.port == self.port.trim()
                && r.user == self.user.trim()
        })
    }

    /// Switches to `protocol`, and to its usual port unless another was typed.
    fn set_protocol(&mut self, protocol: remote::Protocol) {
        self.show_password = false;
        self.port_given = false;
        let port = self.port.trim();
        if port.is_empty() || port == self.protocol.default_port().to_string() {
            self.port = protocol.default_port().to_string();
        }
        self.protocol = protocol;
    }
}

impl Drop for RemoteDialog {
    fn drop(&mut self) {
        remote::wipe(&mut self.password);
        remote::wipe(&mut self.passphrase);
        remote::wipe(&mut self.proxy_password);
        remote::wipe(&mut self.proxy);
    }
}

/// The remote connection dialog's less common settings, folded away until opened: a proxy,
/// FTP's active mode, an FTPS client certificate, and a word on `~/.ssh/config` for SFTP.
fn remote_advanced(ui: &mut egui::Ui, d: &mut RemoteDialog) {
    let set = !d.proxy.trim().is_empty() || d.active || !d.client_cert.trim().is_empty();
    egui::CollapsingHeader::new(tr("label.remote_advanced"))
        .icon(widgets::collapse_chevron)
        .id_salt("remote_advanced")
        .default_open(set)
        .show(ui, |ui| {
            egui::Grid::new("remote_advanced_grid")
                .num_columns(2)
                .spacing(widgets::FORM_SPACING)
                .show(ui, |ui| {
                    let caption = ui.label(tr("label.remote_proxy")).id;
                    let field = ui
                        .add(
                            egui::TextEdit::singleline(&mut d.proxy)
                                .hint_text("socks5://host:1080")
                                .desired_width(260.0),
                        )
                        .labelled_by(caption);
                    if field.lost_focus() {
                        d.hide_proxy_password();
                    }
                    ui.end_row();
                    if !d.proxy.trim().is_empty() {
                        let caption = ui.label(tr("label.remote_proxy_password")).id;
                        ui.add(
                            egui::TextEdit::singleline(&mut d.proxy_password)
                                .password(true)
                                .desired_width(220.0),
                        )
                        .labelled_by(caption);
                        ui.end_row();
                        if let Err(e) = d.proxy() {
                            ui.label("");
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("{e:#}"))
                                        .color(ui.visuals().error_fg_color),
                                )
                                .wrap(),
                            );
                            ui.end_row();
                        }
                    }
                    if d.protocol.is_ftp() {
                        ui.label("");
                        widgets::checkbox(ui, &mut d.active, tr("label.remote_active"))
                            .on_hover_text(tr("msg.remote_active_hint"));
                        ui.end_row();
                    }
                    if matches!(
                        d.protocol,
                        remote::Protocol::Ftps | remote::Protocol::FtpsImplicit
                    ) {
                        for (label, path) in [
                            ("label.remote_client_cert", &mut d.client_cert),
                            ("label.remote_client_key", &mut d.client_key),
                        ] {
                            let caption = ui.label(tr(label)).id;
                            widgets::button_row(ui, |ui| {
                                ui.add(egui::TextEdit::singleline(path).desired_width(260.0))
                                    .labelled_by(caption);
                                if widgets::icon_button(ui, Icon::File, tr("btn.browse_file"))
                                    .clicked()
                                {
                                    if let Some(p) = rfd::FileDialog::new().ask_file() {
                                        *path = p.display().to_string();
                                    }
                                }
                            });
                            ui.end_row();
                        }
                    }
                });
            if !d.protocol.is_ftp() {
                ui.weak(tr("msg.remote_ssh_config_hint"));
            }
        });
}

/// `protocol` as the remote connection dialog lists it.
fn protocol_name(protocol: remote::Protocol) -> &'static str {
    tr(protocol_key(protocol))
}

/// The key of the words for `protocol`.
fn protocol_key(protocol: remote::Protocol) -> &'static str {
    match protocol {
        remote::Protocol::Sftp => "label.protocol_sftp",
        remote::Protocol::Ftps => "label.protocol_ftps",
        remote::Protocol::FtpsImplicit => "label.protocol_ftps_implicit",
        remote::Protocol::Ftp => "label.protocol_ftp",
    }
}

/// Whether `a` and `b` connect to the same server the same way, as the same user, signed in
/// the same way.
fn same_conn(a: &remote::RemoteConnection, b: &remote::RemoteConnection) -> bool {
    a.protocol == b.protocol
        && a.host == b.host
        && a.port == b.port
        && a.user == b.user
        && a.options == b.options
        && match (&a.auth, &b.auth) {
            (remote::Auth::Password(x), remote::Auth::Password(y)) => x == y,
            (remote::Auth::Agent, remote::Auth::Agent) => true,
            (
                remote::Auth::Key {
                    path: p,
                    passphrase: x,
                },
                remote::Auth::Key {
                    path: q,
                    passphrase: y,
                },
            ) => p == q && x == y,
            _ => false,
        }
}

/// The remote connection dialog's list of a folder on the server, to pick the remote path from
/// instead of typing it. Its connection stays open while the list is shown.
struct RemoteBrowse {
    browser: remote::Browser,
    /// What `browser` connects with: changing any of the dialog's fields closes the list.
    conn: remote::RemoteConnection,
    /// The path last asked for.
    asked: String,
    listing: Option<remote::Listing>,
    /// Whether `asked` is being listed.
    loading: bool,
    error: Option<String>,
    /// The path field when `asked` was asked for: its listing fills the field in only if the
    /// user did not change it meanwhile (picking a file, say).
    field: String,
    /// The path field when the chooser opened, put back if it is cancelled.
    before: String,
    /// The folders opened in place under the one listed, by path.
    open: std::collections::HashSet<String>,
    /// What each folder opened in place holds, once the server listed it, or why it could not.
    children: std::collections::HashMap<String, Result<remote::Listing, String>>,
    /// The folder opened in place being listed, and those to list after it: one at a time,
    /// over the one connection.
    expanding: Option<String>,
    queue: std::collections::VecDeque<String>,
    /// What the list shows: the entries of `listing` and, under each folder opened in place,
    /// its own. Made again whenever any of those change.
    rows: Vec<RemoteTreeRow>,
    /// Why the last click on the list did nothing, said over it until the next one.
    note: Option<String>,
    /// The paths of the entries selected, to compare with each other.
    selection: std::collections::BTreeSet<String>,
    /// The row a Shift-click or a Shift-arrow selects from.
    anchor: Option<usize>,
    /// The row of `rows` the keyboard is on.
    cursor: Option<usize>,
    /// Whether the list still has to scroll to bring `cursor` into view.
    reveal: bool,
    /// How far down the list is scrolled, and how tall the part of it in view is, as of the
    /// last frame: what `reveal` scrolls from.
    offset: f32,
    view_height: f32,
}

impl RemoteBrowse {
    fn start(conn: remote::RemoteConnection, path: &str) -> Self {
        let mut b = Self {
            browser: remote::Browser::start(conn.clone()),
            conn,
            asked: String::new(),
            listing: None,
            loading: false,
            error: None,
            field: String::new(),
            before: path.to_string(),
            open: Default::default(),
            children: Default::default(),
            expanding: None,
            queue: Default::default(),
            rows: Vec::new(),
            note: None,
            selection: Default::default(),
            anchor: None,
            cursor: None,
            reveal: false,
            offset: 0.0,
            view_height: 0.0,
        };
        b.list(path, path);
        b
    }

    fn list(&mut self, path: &str, field: &str) {
        self.asked = path.to_string();
        self.field = field.to_string();
        self.loading = true;
        // Folders being opened in place belong to the tree this listing replaces.
        self.expanding = None;
        self.queue.clear();
        self.browser.list(path);
    }

    /// Shows `listing`, from its top, or from the file it was asked for, with no folder
    /// opened in place.
    fn show(&mut self, listing: remote::Listing) {
        self.cursor = listing
            .file
            .as_ref()
            .and_then(|file| listing.entries.iter().position(|e| &e.name == file));
        self.reveal = self.cursor.is_some();
        self.offset = 0.0;
        self.error = None;
        self.open.clear();
        self.children.clear();
        // Folders opened in the list this one replaces, while it was on its way.
        self.queue.clear();
        self.expanding = None;
        self.selection.clear();
        if let (Some(file), Some(_)) = (&listing.file, self.cursor) {
            self.selection.insert(remote::join(&listing.path, file));
        }
        self.anchor = self.cursor;
        self.listing = Some(listing);
        self.retree();
    }

    /// Whether the server is being asked for a folder: the one shown, or one opened in place.
    fn busy(&self) -> bool {
        self.loading || self.expanding.is_some()
    }

    /// Makes `rows` again, keeping the keyboard and the start of a range on the entries they
    /// were on, where those are still shown.
    fn retree(&mut self) {
        let path_at = |rows: &[RemoteTreeRow], at: Option<usize>| {
            at.and_then(|i| rows.get(i))
                .filter(|r| r.entry().is_some())
                .map(|r| r.path.clone())
        };
        let (cursor, anchor) = (
            path_at(&self.rows, self.cursor),
            path_at(&self.rows, self.anchor),
        );
        let mut rows = Vec::new();
        if let Some(l) = &self.listing {
            remote_tree_rows(l, &l.path, 0, &self.open, &self.children, &mut rows);
        }
        let find = |path: Option<String>| {
            let path = path?;
            rows.iter()
                .position(|r| r.entry().is_some() && r.path == path)
        };
        (self.cursor, self.anchor) = (find(cursor), find(anchor));
        self.rows = rows;
    }

    /// Opens the folder `path` in place, asking the server for what it holds the first time
    /// (or again, if that failed), or closes it. Entries ticked inside a folder closed stay
    /// ticked, and are shown so again when it is opened.
    fn toggle(&mut self, path: &str) {
        if self.open.remove(path) {
            self.queue.retain(|p| p != path);
        } else {
            self.open.insert(path.to_string());
            if !matches!(self.children.get(path), Some(Ok(_))) {
                self.children.remove(path);
                if self.expanding.as_deref() != Some(path) && !self.queue.iter().any(|p| p == path)
                {
                    self.queue.push_back(path.to_string());
                }
            }
        }
        self.retree();
        self.pump();
    }

    /// Asks the server for the next folder opened in place, once it is done with the last.
    fn pump(&mut self) {
        if self.busy() {
            return;
        }
        if let Some(path) = self.queue.pop_front() {
            self.browser.list(&path);
            self.expanding = Some(path);
        }
    }

    /// Takes in what the server listed for `path`, a folder opened in place.
    fn expanded(&mut self, path: String, listed: anyhow::Result<remote::Listing>) {
        let listed = match listed {
            // A path that is no folder lists the folder it is in instead: not what was asked.
            Ok(l) if l.file.is_none() && remote::normalize(&l.path) == remote::normalize(&path) => {
                Ok(l)
            }
            Ok(_) => Err(tr("status.error").to_string()),
            Err(e) => Err(format!("{e:#}")),
        };
        if self.open.contains(&path) || listed.is_ok() {
            self.children.insert(path, listed);
        }
        self.retree();
        self.pump();
    }

    /// The entries selected, in the order the list shows them, then those in folders closed:
    /// their paths and what they are.
    fn chosen(&self) -> Vec<(String, remote::EntryKind)> {
        let mut chosen: Vec<(String, remote::EntryKind)> = (self.rows.iter())
            .filter_map(|r| Some((r.path.clone(), r.entry()?.kind)))
            .filter(|(path, _)| self.selection.contains(path))
            .collect();
        for path in &self.selection {
            if !chosen.iter().any(|(p, _)| p == path) {
                if let Some(kind) = self.kind_of(path) {
                    chosen.push((path.clone(), kind));
                }
            }
        }
        chosen
    }

    /// What the entry at `path` is, as the listing of the folder it is in says.
    fn kind_of(&self, path: &str) -> Option<remote::EntryKind> {
        let (folder, name) = path.rsplit_once('/')?;
        let listing = match self.listing.as_ref() {
            Some(l) if l.path.trim_end_matches('/') == folder => l,
            _ => self.children.get(folder)?.as_ref().ok()?,
        };
        (listing.entries.iter())
            .find(|e| e.name == name)
            .map(|e| e.kind)
    }

    /// The deepest folder all the entries selected are in, and their paths relative to it, in
    /// the order the list shows them: what a copy of only them is rooted at, to compare with
    /// the folder that holds the same names elsewhere. Entries ticked in `FreeRTOS-Kernel`,
    /// opened in place from the home folder, give `…/FreeRTOS-Kernel`, not the home folder.
    fn ticked(&self) -> Option<(String, Vec<String>)> {
        let chosen = self.chosen();
        let parents: Vec<Vec<&str>> = (chosen.iter())
            .map(|(path, _)| {
                let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
                parts.pop();
                parts
            })
            .collect();
        let first = parents.first()?;
        let depth = (0..first.len())
            .take_while(|&i| parents.iter().all(|p| p.get(i) == first.get(i)))
            .count();
        let base = format!("/{}", first[..depth].join("/"));
        let rels = (chosen.iter())
            .map(|(path, _)| {
                let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
                parts[depth..].join("/")
            })
            .collect();
        Some((base, rels))
    }

    /// Selects only the entry of row `at`, which a range then starts from.
    fn select_only(&mut self, at: usize) {
        self.selection.clear();
        if let Some(row) = self.rows.get(at).filter(|r| r.entry().is_some()) {
            self.selection.insert(row.path.clone());
        }
        self.anchor = Some(at);
    }

    /// Selects the entries from the row a range starts at to row `to`, and no others.
    fn select_range(&mut self, to: usize) {
        let from = self.anchor.unwrap_or(to);
        self.anchor = Some(from);
        self.selection = self.rows[from.min(to)..=from.max(to).min(self.rows.len() - 1)]
            .iter()
            .filter(|r| r.entry().is_some())
            .map(|r| r.path.clone())
            .collect();
    }

    /// Selects the entry of row `at` if it is not selected, and the other way round.
    ///
    /// A folder ticked takes all it holds with it, shown ticked too, those listed later
    /// included. Taking out an entry of a ticked folder unticks that folder and ticks instead
    /// what else is beside the entry, at each level down to it.
    fn select_toggle(&mut self, at: usize) {
        let Some(path) = (self.rows.get(at))
            .filter(|r| r.entry().is_some())
            .map(|r| r.path.clone())
        else {
            return;
        };
        self.anchor = Some(at);
        if self.selection.remove(&path) {
            return;
        }
        // A folder of more entries than are listed cannot be ticked but for one: those not
        // listed would be left out unseen. The folder is to be unticked as a whole.
        if let Some(outer) = self.ticked_folder_of(&path) {
            let truncated =
                |folder: &String| matches!(self.children.get(folder), Some(Ok(l)) if l.truncated);
            let mut on_the_way = vec![outer.clone()];
            on_the_way.extend(
                (path.char_indices())
                    .filter(|(i, c)| *c == '/' && *i > outer.len())
                    .map(|(i, _)| path[..i].to_string()),
            );
            if on_the_way.iter().any(truncated) {
                self.note = Some(trf(
                    "msg.remote_untick_truncated",
                    &[(
                        "name",
                        outer.rsplit('/').next().unwrap_or_default().to_string(),
                    )],
                ));
                return;
            }
        }
        let Some(outer) = self.ticked_folder_of(&path) else {
            // Ticked, with what is inside it ticked through it, not each on its own.
            let inside = format!("{path}/");
            self.selection.retain(|p| !p.starts_with(&inside));
            self.selection.insert(path);
            return;
        };
        self.selection.remove(&outer);
        // Down from the folder ticked to the entry: what else each folder on the way holds.
        let mut folder = outer;
        while folder != path {
            let Some(Ok(listing)) = self.children.get(&folder) else {
                break;
            };
            let next = (listing.entries.iter())
                .map(|e| remote::join(&folder, &e.name))
                .find(|child| path == *child || path.starts_with(&format!("{child}/")));
            for e in &listing.entries {
                let child = remote::join(&folder, &e.name);
                if Some(&child) != next.as_ref() {
                    self.selection.insert(child);
                }
            }
            match next {
                Some(next) => folder = next,
                None => break,
            }
        }
    }

    /// The folder ticked that `path` is inside, if any.
    fn ticked_folder_of(&self, path: &str) -> Option<String> {
        (path.char_indices())
            .filter(|(_, c)| *c == '/')
            .map(|(i, _)| &path[..i])
            .find(|folder| self.selection.contains(*folder))
            .map(str::to_string)
    }

    /// Whether `path` is shown ticked: it is, or a folder it is in is.
    fn is_ticked(&self, path: &str) -> bool {
        self.selection.contains(path) || self.ticked_folder_of(path).is_some()
    }

    /// What the remote path becomes once an entry was taken out of the selection or added to
    /// it: the one entry left selected, or the folder shown when none is. With several
    /// selected it stays as it is, as they are compared, not taken as a path.
    fn path_of_selection(&self) -> Option<String> {
        let mut selected = self.selection.iter();
        match (selected.next(), selected.next()) {
            (None, _) => self.listing.as_ref().map(|l| l.path.clone()),
            (Some(only), None) => Some(only.clone()),
            _ => None,
        }
    }

    /// The row with an entry nearest to `at`, looking down the list first if `down`.
    fn entry_near(&self, at: usize, down: bool) -> Option<usize> {
        let is_entry = |i: &usize| self.rows[*i].entry().is_some();
        let below = || (at..self.rows.len()).find(is_entry);
        let above = || {
            (0..=at.min(self.rows.len().checked_sub(1)?))
                .rev()
                .find(is_entry)
        };
        if down {
            below().or_else(above)
        } else {
            above().or_else(below)
        }
    }
}

/// One row of the remote chooser's list: an entry of the folder shown or of a folder opened
/// in place under it, or a line saying how such a folder is.
struct RemoteTreeRow {
    /// How many folders opened in place it is inside.
    depth: usize,
    /// The entry's path on the server; for a line about a folder, that folder's.
    path: String,
    what: RemoteRowKind,
}

enum RemoteRowKind {
    Entry(remote::RemoteEntry),
    /// The folder opened in place is still being listed.
    Loading,
    /// It has nothing in it.
    Empty,
    /// It could not be listed, and why.
    Failed(String),
    /// It has more entries than are shown (see [`remote::MAX_BROWSE_ENTRIES`]).
    Truncated,
}

impl RemoteTreeRow {
    fn entry(&self) -> Option<&remote::RemoteEntry> {
        match &self.what {
            RemoteRowKind::Entry(e) => Some(e),
            _ => None,
        }
    }
}

/// Adds to `rows` the entries of `listing`, the folder at `base`, and under each folder opened
/// in place (`open`) what `children` has of it.
fn remote_tree_rows(
    listing: &remote::Listing,
    base: &str,
    depth: usize,
    open: &std::collections::HashSet<String>,
    children: &std::collections::HashMap<String, Result<remote::Listing, String>>,
    rows: &mut Vec<RemoteTreeRow>,
) {
    for e in &listing.entries {
        let path = remote::join(base, &e.name);
        rows.push(RemoteTreeRow {
            depth,
            path: path.clone(),
            what: RemoteRowKind::Entry(e.clone()),
        });
        if e.kind != remote::EntryKind::Dir || !open.contains(&path) {
            continue;
        }
        let note = match children.get(&path) {
            Some(Ok(inside)) if !inside.entries.is_empty() => {
                remote_tree_rows(inside, &path, depth + 1, open, children, rows);
                continue;
            }
            Some(Ok(_)) => RemoteRowKind::Empty,
            Some(Err(e)) => RemoteRowKind::Failed(e.clone()),
            None => RemoteRowKind::Loading,
        };
        rows.push(RemoteTreeRow {
            depth: depth + 1,
            path,
            what: note,
        });
    }
    if listing.truncated {
        rows.push(RemoteTreeRow {
            depth,
            path: base.to_string(),
            what: RemoteRowKind::Truncated,
        });
    }
}

/// How to use the remote chooser's list, naming the key that adds to a selection as this
/// system does: Cmd on macOS, where the translations say Ctrl (German *Strg*).
fn remote_browse_hint() -> String {
    let hint = tr("msg.remote_browse_hint");
    if cfg!(target_os = "macos") {
        hint.replace("Ctrl", "Cmd").replace("Strg", "Cmd")
    } else {
        hint.to_string()
    }
}

/// Why what is selected in the remote chooser cannot be compared, as the key of its words:
/// a comparison takes two or three files, or two or three folders. A link not looked up may
/// be either, and is found out when it is fetched.
fn remote_selection_problem(kinds: &[remote::EntryKind]) -> Option<&'static str> {
    let has = |kind| kinds.contains(&kind);
    if kinds.len() < 2 {
        Some("msg.remote_select_few")
    } else if kinds.len() > 3 {
        Some("msg.remote_select_many")
    } else if has(remote::EntryKind::File) && has(remote::EntryKind::Dir) {
        Some("msg.remote_select_mixed")
    } else {
        None
    }
}

/// What the remote chooser was asked for in one frame.
#[derive(Default)]
struct BrowseAsk {
    /// A folder to list.
    go: Option<String>,
    /// What the remote path becomes: a file picked, or the folder shown.
    pick: Option<String>,
    /// A file to fetch straight away.
    fetch: Option<String>,
    /// The paths selected, to fetch and compare with each other.
    compare: Option<Vec<String>>,
    /// The folder shown, and the entries ticked in it (relative to it, any number): fetched
    /// together as a copy of that folder holding only them, for the path field.
    items: Option<(String, Vec<String>)>,
    /// Closes the chooser, keeping the remote path chosen.
    accept: bool,
    /// Closes the chooser, putting the remote path back as it was.
    cancel: bool,
}

/// The chooser's size: the same whatever is listed, and smaller only in a small window.
fn remote_chooser_size(ctx: &egui::Context) -> egui::Vec2 {
    let room = ctx.content_rect().size() - vec2(64.0, 96.0);
    vec2(
        room.x.clamp(320.0, REMOTE_CHOOSER_SIZE.x),
        room.y.clamp(260.0, REMOTE_CHOOSER_SIZE.y),
    )
}

/// The size of the remote chooser in a window with room for it (width matches [`widgets::dialog_size::WIDE`]).
const REMOTE_CHOOSER_SIZE: egui::Vec2 = vec2(widgets::dialog_size::WIDE, 520.0);
/// The height of one entry of the remote chooser's list.
fn remote_row_height() -> f32 {
    28.0 + crate::ui::theme::grow()
}
/// How far an entry of a folder opened in place is set in from that folder.
const REMOTE_INDENT: f32 = 16.0;
/// How wide the check box at the left of each entry of the remote chooser is.
const REMOTE_TICK: f32 = 24.0;

/// The folders `path` is in, outermost first, each with its name: `/home/ann` gives
/// `("", "/")`, `("home", "/home")` and `("ann", "/home/ann")`.
fn remote_crumbs(path: &str) -> Vec<(String, String)> {
    let mut crumbs = vec![(String::new(), "/".to_string())];
    let mut full = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        full.push('/');
        full.push_str(part);
        crumbs.push((part.to_string(), full.clone()));
    }
    crumbs
}

/// One entry of the remote chooser's list, as wide as the list: a check box, an icon, the
/// name, cut short if it is too long, and a file's size at the right. It is set in by
/// `depth`, the folders opened in place it is inside; a folder (`open` is whether it is
/// opened in place) has an arrow before its icon that opens and closes it. `cursor` is
/// whether the keyboard is on it. Returns the row's response, the arrow's and the check
/// box's, which is ticked when the entry is `selected`.
fn remote_row(
    ui: &mut egui::Ui,
    entry: &remote::RemoteEntry,
    depth: usize,
    open: Option<bool>,
    selected: bool,
    cursor: bool,
) -> RemoteRowResponse {
    let p = pal(ui);
    let indent = depth as f32 * REMOTE_INDENT;
    // Not a stop for Tab: the arrow keys go through the list as a whole.
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), remote_row_height()),
        Sense::CLICK,
    );
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, &entry.name)
    });
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            p.item_selected
        } else if resp.is_pointer_button_down_on() {
            p.item_pressed
        } else if resp.hovered() {
            p.item_hover
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, theme::radius::SM, fill);
        if cursor && !selected {
            ui.painter().rect_stroke(
                rect.shrink(0.5),
                theme::radius::SM,
                Stroke::new(1.0_f32, p.accent),
                egui::StrokeKind::Inside,
            );
        }
        let (icon, tint) = match entry.kind {
            remote::EntryKind::Dir => (Icon::Folder, p.folder_icon),
            remote::EntryKind::File => (Icon::File, p.text_dim),
            remote::EntryKind::Link => (Icon::ChevronRight, p.text_dim),
        };
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(
                rect.left() + indent + REMOTE_TICK + 22.0 + theme::icon_px(16.0) / 2.0,
                rect.center().y,
            ),
            egui::Vec2::splat(theme::icon_px(16.0)),
        );
        crate::ui::icons::paint(ui.painter(), icon_rect, icon, tint);
        let mut right = rect.right() - 10.0;
        if entry.kind == remote::EntryKind::File {
            let size = ui.painter().layout_no_wrap(
                report::fmt_size(Some(entry.size)),
                FontId::proportional(theme::size::small()),
                p.text_dim,
            );
            right -= size.size().x;
            ui.painter().galley(
                egui::pos2(right, rect.center().y - size.size().y / 2.0),
                size,
                p.text_dim,
            );
            right -= 12.0;
        }
        let left = rect.left() + indent + REMOTE_TICK + 30.0 + theme::icon_px(16.0);
        let name = egui::WidgetText::from(entry.name.as_str()).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (right - left).max(24.0),
            FontId::proportional(theme::size::body()),
        );
        ui.painter().galley(
            egui::pos2(left, rect.center().y - name.size().y / 2.0),
            name,
            p.text,
        );
    }
    // The arrow is a widget of its own, over the row, so that a click on it is not one on
    // the row.
    let arrow = open.map(|open| {
        let at = egui::Rect::from_center_size(
            egui::pos2(rect.left() + indent + REMOTE_TICK + 12.0, rect.center().y),
            egui::Vec2::splat(18.0),
        );
        let (icon, key) = if open {
            (Icon::Next, "folder.collapse")
        } else {
            (Icon::ChevronRight, "folder.expand")
        };
        let name = trf(key, &[("name", entry.name.clone())]);
        let arrow = ui.interact(at, resp.id.with("arrow"), Sense::CLICK);
        arrow.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        if ui.is_rect_visible(at) {
            if arrow.hovered() {
                ui.painter()
                    .rect_filled(at, theme::radius::SM, p.item_hover);
            }
            crate::ui::icons::paint(ui.painter(), at.shrink(3.0), icon, p.text_dim);
        }
        arrow.on_hover_text(name)
    });
    // The check box, a widget of its own over the row too, at the left of the list so that
    // ticked entries line up whatever folder they are in.
    let tick = {
        let at = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            egui::Vec2::splat(20.0),
        );
        let name = trf("label.remote_tick", &[("name", entry.name.clone())]);
        let tick = ui.interact(at, resp.id.with("tick"), Sense::CLICK);
        tick.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::CheckBox, true, selected, &name)
        });
        if ui.is_rect_visible(at) {
            let boxed = at.shrink(3.0);
            let (fill, stroke) = if selected {
                (p.accent, p.accent)
            } else if tick.hovered() {
                (p.control_hover, p.text_dim)
            } else {
                (p.view_background, p.border)
            };
            ui.painter().rect_filled(boxed, theme::radius::SM, fill);
            ui.painter().rect_stroke(
                boxed,
                theme::radius::SM,
                Stroke::new(1.0_f32, stroke),
                egui::StrokeKind::Inside,
            );
            if selected {
                let mark = boxed.shrink(2.0);
                crate::ui::icons::paint(ui.painter(), mark, Icon::Check, p.accent_text);
            }
        }
        tick
    };
    RemoteRowResponse {
        row: resp.on_hover_cursor(egui::CursorIcon::PointingHand),
        arrow,
        tick,
    }
}

/// What [`remote_row`] responds with.
struct RemoteRowResponse {
    row: egui::Response,
    arrow: Option<egui::Response>,
    tick: egui::Response,
}

/// What a listing under way is doing, and how far it is: connecting to the server or listing
/// the folder, then the entries received so far and the seconds it has taken.
fn remote_browse_progress(b: &RemoteBrowse) -> (String, String) {
    let status = b.browser.status();
    let stage = if status.connected {
        let path = if b.asked.trim().is_empty() {
            "~"
        } else {
            b.asked.as_str()
        };
        trf("msg.remote_listing", &[("path", path.to_string())])
    } else {
        let server = remote::label(&b.conn, "/");
        let server = server.trim_end_matches('/').to_string();
        trf("msg.remote_connecting", &[("server", server)])
    };
    let seconds = format!("{} s", status.elapsed.as_secs());
    let detail = if status.listed > 0 {
        let entries = trf(
            "remote_compare.entries",
            &[("count", status.listed.to_string())],
        );
        format!("{entries}  ·  {seconds}")
    } else {
        seconds
    };
    (stage, detail)
}

/// A message in the middle of the remote chooser's list, where there is nothing to list: an
/// icon or a spinner, `text`, and what `more` adds below.
fn remote_notice(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    text: &str,
    color: egui::Color32,
    more: impl FnOnce(&mut egui::Ui),
) {
    egui::ScrollArea::vertical()
        .id_salt("remote_notice")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mark = match icon {
                Some(icon) => widgets::StateMark::Icon(icon),
                None => widgets::StateMark::Spinner,
            };
            widgets::empty_state(ui, mark, text, None, color, more);
        });
}

/// The chooser of the remote connection dialog: the server's folders and files, to pick
/// `remote_path` from. It takes the dialog's place while it is shown, always at the same size,
/// with the list scrolling inside it. `keys` is whether the keyboard is the chooser's (not a
/// window's above it).
fn remote_chooser(
    ctx: &egui::Context,
    b: &mut RemoteBrowse,
    remote_path: &str,
    keys: bool,
) -> BrowseAsk {
    let mut ask = BrowseAsk::default();
    let size = remote_chooser_size(ctx);
    let up = match &b.listing {
        Some(l) => remote::parent_path(&l.path),
        None if b.asked.starts_with('/') && !b.loading => remote::parent_path(&b.asked),
        None => None,
    };
    let count = b.rows.len();
    let chosen = b.chosen();
    let kinds: Vec<remote::EntryKind> = chosen.iter().map(|(_, kind)| *kind).collect();
    let problem = remote_selection_problem(&kinds);

    // The keyboard: the arrows go through the list (with Shift, selecting from where they
    // started; with Ctrl, leaving what is selected alone, for Space to add to), Right and Left
    // open and close a folder in place, Enter opens a folder, compares what is selected or
    // takes what is chosen, and Backspace goes up. A button Tab went to keeps Enter for itself.
    let focused = ctx.memory(|m| m.focused());
    let (shift, command) = ctx.input(|i| (i.modifiers.shift, i.modifiers.command));
    let mut moved = None;
    let mut toggle = None;
    if keys && count > 0 {
        let page = ((b.view_height / remote_row_height()) as usize).max(1);
        let at = b.cursor;
        let last = count - 1;
        ctx.input(|i| {
            for (key, to, down) in [
                (Key::ArrowDown, at.map_or(0, |c| (c + 1).min(last)), true),
                (
                    Key::ArrowUp,
                    at.map_or(last, |c| c.saturating_sub(1)),
                    false,
                ),
                (Key::PageDown, at.map_or(0, |c| (c + page).min(last)), true),
                (Key::PageUp, at.map_or(0, |c| c.saturating_sub(page)), false),
                (Key::Home, 0, true),
                (Key::End, last, false),
            ] {
                if i.key_pressed(key) {
                    moved = Some((to, down));
                }
            }
        });
        let (right, left, all, space) = ctx.input(|i| {
            (
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowLeft),
                i.modifiers.command && i.key_pressed(Key::A),
                i.key_pressed(Key::Space),
            )
        });
        if let Some((c, row)) = at.and_then(|c| Some((c, b.rows.get(c)?))) {
            let folder = row
                .entry()
                .is_some_and(|e| e.kind == remote::EntryKind::Dir);
            let open = folder && b.open.contains(&row.path);
            if (right && folder && !open) || (left && open) {
                toggle = Some(row.path.clone());
            } else if right && open {
                // Into the folder: its first entry, if it has one listed.
                moved = (b.rows.get(c + 1))
                    .filter(|next| next.depth > row.depth && next.entry().is_some())
                    .map(|_| (c + 1, true));
            } else if left && row.depth > 0 {
                // Out to the folder it is in.
                moved = (0..c)
                    .rev()
                    .find(|i| b.rows[*i].depth < row.depth)
                    .map(|i| (i, false));
            }
            if space && focused.is_none() {
                b.select_toggle(c);
                ask.pick = b.path_of_selection();
            }
        }
        if all && focused.is_none() {
            b.selection = (b.rows.iter())
                .filter(|r| r.entry().is_some())
                .map(|r| r.path.clone())
                .collect();
        }
    }
    if let Some(to) = moved.and_then(|(to, down)| b.entry_near(to, down)) {
        // The arrows are the list's here, not for moving between buttons.
        if let Some(id) = focused {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        b.cursor = Some(to);
        b.reveal = true;
        if shift {
            b.select_range(to);
        } else if !command {
            b.select_only(to);
        }
        if !command {
            ask.pick = Some(b.rows[to].path.clone());
        }
    }
    if let Some(path) = toggle {
        if let Some(id) = focused {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        b.toggle(&path);
    }
    if keys && focused.is_none() {
        let (enter, back) =
            ctx.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Backspace)));
        let on = b
            .cursor
            .and_then(|c| b.rows.get(c))
            .and_then(|row| Some((row, row.entry()?)));
        match on {
            // Several ticked are taken together, as *OK* takes them.
            _ if enter && chosen.len() > 1 => ask.items = b.ticked(),
            Some((row, e)) if enter && e.kind != remote::EntryKind::File => {
                ask.go = Some(row.path.clone());
            }
            _ if enter && !remote_path.trim().is_empty() => ask.accept = true,
            _ => {}
        }
        if back && up.is_some() {
            ask.go = up.clone();
        }
    }

    let modal = widgets::modal(ctx, egui::Id::unique("remote_browse_dialog")).show(ctx, |ui| {
        widgets::fixed_dialog(ui, size.x);
        ui.set_height(size.y);
        if widgets::dialog_title(ui, tr("label.remote_path")) {
            ask.cancel = true;
        }

        // The path bar: up, refresh, and the folders the one shown is in, each a button.
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), widgets::icon_button_size(ui).y),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = f32::from(theme::space::XXS);
                if widgets::icon_button_enabled(ui, up.is_some(), Icon::Prev, tr("btn.remote_up"))
                    .clicked()
                {
                    ask.go = up.clone();
                }
                if widgets::icon_button(ui, Icon::Refresh, tr("cmd.refresh")).clicked() {
                    ask.go = Some(remote_path.to_string());
                }
                ui.add_space(f32::from(theme::space::XS));
                let crumbs = match &b.listing {
                    Some(l) => remote_crumbs(&l.path),
                    None => Vec::new(),
                };
                egui::ScrollArea::horizontal()
                    .id_salt("remote_crumbs")
                    // Room for the spinner after the crumbs, as tall and wide as a control.
                    .max_width((ui.available_width() - ui.spacing().interact_size.y).max(40.0))
                    .auto_shrink([false, false])
                    .stick_to_right(true)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        let p = pal(ui);
                        if crumbs.is_empty() {
                            // Nothing listed yet: the path asked for, as it was typed.
                            ui.add(
                                egui::Label::new(egui::RichText::new(&b.asked).weak())
                                    .selectable(false),
                            );
                        }
                        let last = crumbs.len().saturating_sub(1);
                        for (i, (name, full)) in crumbs.iter().enumerate() {
                            // The server stands for its root folder.
                            let name = if i == 0 { &b.conn.host } else { name };
                            if i > 0 {
                                widgets::small_icon(ui, Icon::ChevronRight, p.text_dim);
                            }
                            if i == last {
                                ui.add_space(f32::from(theme::space::SM));
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(name)
                                            .font(theme::semibold(theme::size::control())),
                                    )
                                    .selectable(false),
                                );
                                ui.add_space(f32::from(theme::space::SM));
                            } else if widgets::ghost_button(ui, name).clicked() {
                                ask.go = Some(full.clone());
                            }
                        }
                    });
                if b.busy() {
                    ui.add_space(f32::from(theme::space::XS));
                    ui.spinner();
                }
            },
        );
        ui.add_space(f32::from(theme::space::SM));

        // From the bottom up: the buttons, the path status, the hint, and the list above.
        let rest = ui.available_size();
        ui.allocate_ui_with_layout(rest, Layout::bottom_up(Align::Min), |ui| {
            let several = chosen.len() > 1;
            widgets::dialog_footer(ui, |ui| {
                ui.add_enabled_ui(several || !remote_path.trim().is_empty(), |ui| {
                    if widgets::primary_button(ui, tr("btn.ok")).clicked() {
                        if several {
                            ask.items = b.ticked();
                        } else {
                            ask.accept = true;
                        }
                    }
                });
                if widgets::secondary_button(ui, tr("btn.cancel")).clicked() {
                    ask.cancel = true;
                }
                // Compares what is selected with each other, when that can be done: the
                // button says why not otherwise.
                // In a chooser too narrow for the three buttons, a shorter name.
                let name = if size.x < 440.0 {
                    tr("btn.compare")
                } else {
                    tr("btn.remote_compare_selected")
                };
                let compare = ui
                    .add_enabled_ui(problem.is_none(), |ui| {
                        widgets::secondary_button(ui, name)
                            .on_hover_text(tr("btn.remote_compare_selected"))
                    })
                    .inner;
                if compare.clicked() {
                    ask.compare = Some(chosen.iter().map(|(path, _)| path.clone()).collect());
                }
                if let Some(key) = problem {
                    let count = ("count", chosen.len().to_string());
                    compare.on_disabled_hover_text(trf(key, &[count]));
                }
            });
            ui.horizontal(|ui| {
                if b.loading && b.listing.is_some() {
                    let (stage, detail) = remote_browse_progress(b);
                    ui.add(
                        egui::Label::new(egui::RichText::new(format!("{stage}  {detail}")).weak())
                            .truncate(),
                    );
                } else {
                    ui.add(
                        egui::Label::new(egui::RichText::new(remote_path).monospace().weak())
                            .truncate(),
                    );
                }
            });
            ui.add_space(f32::from(theme::space::SM));
            // How to use the list; with several entries selected, how many, or why they
            // cannot be compared.
            let p = pal(ui);
            let count = ("count", chosen.len().to_string());
            let (words, color) = match problem {
                _ if chosen.len() < 2 => (remote_browse_hint(), p.text_dim),
                Some(key) => (trf(key, &[count]), p.warning),
                None => (trf("msg.remote_selected", &[count]), p.text_dim),
            };
            widgets::dialog_hint_colored(ui, &words, color);
            ui.add_space(f32::from(theme::space::XXS));
            // A dialog list, but in the background of a view and with a tighter padding: it is
            // a scrolled listing of rows that reach its edges, not a few lines of text.
            let frame = widgets::dialog_list(ui)
                .fill(p.view_background)
                .inner_margin(Margin::same(theme::space::XS));
            let inner = (ui.available_size() - frame.total_margin().sum()).max(vec2(40.0, 40.0));
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                frame.show(ui, |ui| {
                    ui.set_min_size(inner);
                    ui.set_max_size(inner);
                    remote_chooser_list(ui, b, &mut ask);
                });
            });
        });
    });
    if modal.should_close() {
        ask.cancel = true;
    }
    ask
}

/// The list of the remote chooser, filling `ui`: the folder's entries, or why there are none
/// to show.
fn remote_chooser_list(ui: &mut egui::Ui, b: &mut RemoteBrowse, ask: &mut BrowseAsk) {
    let p = pal(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    if b.listing.is_none() {
        if let Some(e) = &b.error {
            let asked = b.asked.clone();
            remote_notice(ui, Some(Icon::Warning), e, p.danger, |ui| {
                ui.add_space(f32::from(theme::space::CONTROL));
                if widgets::secondary_button(ui, tr("btn.retry")).clicked() {
                    ask.go = Some(asked);
                }
            });
        } else if b.loading {
            let (stage, detail) = remote_browse_progress(b);
            remote_notice(ui, None, &stage, p.text_dim, |ui| {
                ui.add_space(f32::from(theme::space::XS));
                ui.weak(detail);
            });
        }
        return;
    }
    // A folder that could not be opened says so over the one still shown, as does why the
    // last click did nothing.
    if let Some(e) = b.error.as_ref().or(b.note.as_ref()) {
        widgets::dialog_note_row(ui, Icon::Warning, p.danger, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(e).color(p.text)).wrap());
        });
        ui.add_space(theme::space::XS as f32);
    }
    if b.rows.is_empty() {
        remote_notice(
            ui,
            Some(Icon::Folder),
            tr("msg.remote_empty"),
            p.text_dim,
            |_| {},
        );
        return;
    }
    // Only the rows in view are laid out, so a folder of thousands scrolls like one of ten.
    let mut area = egui::ScrollArea::vertical()
        .id_salt("remote_entries")
        .auto_shrink([false, false]);
    if std::mem::take(&mut b.reveal) {
        if let Some(c) = b.cursor {
            let top = c as f32 * remote_row_height();
            let bottom = top + remote_row_height() - b.view_height;
            if top < b.offset {
                area = area.vertical_scroll_offset(top);
            } else if b.view_height > 0.0 && bottom > b.offset {
                area = area.vertical_scroll_offset(bottom);
            }
        }
    }
    let cursor = b.cursor;
    // What a click asked for: an entry to select, and how (as the Shift and Ctrl held say),
    // or a folder to open or close in place.
    let mut clicked = None;
    let mut ticked = None;
    let mut toggle = None;
    let (shift, command) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
    let out = area.show_rows(ui, remote_row_height(), b.rows.len(), |ui, range| {
        for i in range {
            let row = &b.rows[i];
            let e = match &row.what {
                RemoteRowKind::Entry(e) => e,
                note => {
                    // A line about a folder opened in place, set in as its entries would be.
                    let (words, color) = match note {
                        RemoteRowKind::Loading => (
                            trf("msg.remote_listing", &[("path", row.path.clone())]),
                            p.text_dim,
                        ),
                        RemoteRowKind::Empty => (tr("msg.remote_empty").to_string(), p.text_dim),
                        RemoteRowKind::Failed(e) => (e.clone(), p.danger),
                        _ => (
                            trf(
                                "msg.remote_truncated",
                                &[("count", remote::MAX_BROWSE_ENTRIES.to_string())],
                            ),
                            p.text_dim,
                        ),
                    };
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), remote_row_height()),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add_space(row.depth as f32 * REMOTE_INDENT + REMOTE_TICK + 24.0);
                            if matches!(note, RemoteRowKind::Loading) {
                                ui.add(egui::Spinner::new().size(theme::icon_px(12.0)));
                            }
                            ui.add(
                                egui::Label::new(egui::RichText::new(words).color(color))
                                    .truncate(),
                            );
                        },
                    );
                    continue;
                }
            };
            let file = e.kind == remote::EntryKind::File;
            let folder = e.kind == remote::EntryKind::Dir;
            let selected = b.is_ticked(&row.path);
            let open = folder.then(|| b.open.contains(&row.path));
            let RemoteRowResponse {
                row: resp,
                arrow,
                tick,
            } = remote_row(ui, e, row.depth, open, selected, cursor == Some(i));
            if arrow.is_some_and(|a| a.clicked()) {
                toggle = Some(row.path.clone());
            } else if tick.clicked() {
                // As a Ctrl-click: what else is ticked stays so.
                ticked = Some(i);
            } else if resp.double_clicked() && !shift && !command {
                // A file is fetched, and a folder becomes the one shown.
                if file {
                    ask.fetch = Some(row.path.clone());
                } else {
                    ask.go = Some(row.path.clone());
                }
            } else if resp.clicked() {
                clicked = Some(i);
            }
        }
    });
    b.offset = out.state.clamped_offset().y;
    b.view_height = out.inner_rect.height();
    if clicked.is_some() || ticked.is_some() {
        b.note = None;
    }
    if let Some(i) = ticked {
        b.cursor = Some(i);
        b.select_toggle(i);
        ask.pick = b.path_of_selection();
    } else if let Some(i) = clicked {
        b.cursor = Some(i);
        if shift {
            b.select_range(i);
        } else if command {
            b.select_toggle(i);
            ask.pick = b.path_of_selection();
        } else {
            b.select_only(i);
            ask.pick = Some(b.rows[i].path.clone());
        }
    }
    if let Some(path) = toggle {
        b.toggle(&path);
    }
}

/// What the settings file keeps of `conn` (see [`crate::config::RecentRemote`]): everything
/// but its password or passphrase and its proxy's password, so that connecting to the same
/// server again, in this run or a later one, needs only those typed.
fn recent_remote(conn: &remote::RemoteConnection) -> crate::config::RecentRemote {
    let (sign_in, key_path) = match &conn.auth {
        remote::Auth::Password(_) => ("password", String::new()),
        remote::Auth::Key { path, .. } => ("key", path.display().to_string()),
        remote::Auth::Agent | remote::Auth::AgentKeysOnly => ("agent", String::new()),
    };
    let shown = |p: &Option<PathBuf>| {
        p.as_ref()
            .map_or_else(String::new, |p| p.display().to_string())
    };
    crate::config::RecentRemote {
        protocol: conn.protocol.scheme().to_string(),
        host: conn.host.clone(),
        port: conn.port.to_string(),
        user: conn.user.clone(),
        sign_in: sign_in.to_string(),
        key_path,
        proxy: conn
            .options
            .proxy
            .as_ref()
            .map_or_else(String::new, |p| p.url()),
        active: conn.options.active,
        client_cert: shown(&conn.options.client_cert),
        client_key: shown(&conn.options.client_key),
    }
}

/// An archive being opened that is encrypted: its password is asked for, then what was being
/// opened is opened again.
struct ArchivePrompt {
    req: OpenRequest,
    recent: Option<Vec<String>>,
    archive: PathBuf,
    /// Whether the password given before was wrong.
    wrong: bool,
    password: zeroize::Zeroizing<String>,
    /// Whether the field still needs focus (only the first frame it shows).
    focus: bool,
    /// Opened from a folder compare: given to the tab once the password opens it.
    from_folder: Option<FromFolder>,
}

/// A server's questions while signing in, put to the user in a window of their own (see
/// [`install_asker`]).
struct AskRequest {
    challenge: remote::Challenge,
    answers: Vec<String>,
    reply: std::sync::mpsc::Sender<Option<Vec<zeroize::Zeroizing<String>>>>,
    /// Set once the connection stopped waiting (it was cancelled), closing the window.
    gone: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Whether the first answer's field still needs focus (only the first frame it shows).
    focus: bool,
}

impl Drop for AskRequest {
    fn drop(&mut self) {
        for a in &mut self.answers {
            remote::wipe(a);
        }
    }
}

/// Puts a server's questions while signing in to the user, in a window, for connections made
/// on other threads (see [`remote::set_asker`]); the window shows once the receiver returned is
/// read.
fn install_asker(ctx: &egui::Context) -> std::sync::mpsc::Receiver<AskRequest> {
    let (ask, rx) = asker(ctx);
    remote::set_asker(Some(ask));
    rx
}

/// What [`install_asker`] installs, and the receiver its questions come through. Asked on the
/// window's own thread, which must not wait for itself, a question is declined.
fn asker(
    ctx: &egui::Context,
) -> (
    std::sync::Arc<remote::Asker>,
    std::sync::mpsc::Receiver<AskRequest>,
) {
    let (tx, rx) = std::sync::mpsc::channel::<AskRequest>();
    let ctx = ctx.clone();
    let ui_thread = std::thread::current().id();
    let tx = std::sync::Mutex::new(tx);
    let ask = std::sync::Arc::new(
        move |challenge: &remote::Challenge, cancel: &std::sync::atomic::AtomicBool| {
            if std::thread::current().id() == ui_thread {
                return None;
            }
            let (reply, answered) = std::sync::mpsc::channel();
            let gone = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            tx.lock()
                .ok()?
                .send(AskRequest {
                    answers: vec![String::new(); challenge.prompts.len()],
                    challenge: challenge.clone(),
                    reply,
                    gone: gone.clone(),
                    focus: true,
                })
                .ok()?;
            ctx.request_repaint();
            let answers = loop {
                match answered.recv_timeout(std::time::Duration::from_millis(100)) {
                    Ok(answers) => break answers,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                        if !cancel.load(std::sync::atomic::Ordering::Relaxed) => {}
                    Err(_) => break None,
                }
            };
            gone.store(true, std::sync::atomic::Ordering::Relaxed);
            ctx.request_repaint();
            // Already Zeroizing: wiped if this side drops them after cancel.
            answers
        },
    );
    (ask, rx)
}

/// A file or folder being fetched over SFTP, on another thread, for [`RemoteDialog`].
struct RemoteLoad {
    target: RemoteTarget,
    conn: remote::RemoteConnection,
    remote_path: String,
    /// The paths fetched after `remote_path`, to compare with it.
    also: Vec<String>,
    /// What was fetched: `remote_path`, then each of `also`.
    rx: std::sync::mpsc::Receiver<anyhow::Result<Vec<remote::Fetched>>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// How much was read from the server so far, shown while waiting, and since when.
    progress: std::sync::Arc<remote::Progress>,
    started: std::time::Instant,
    /// The dialog it was started from, shown again when fetching fails or is stopped.
    dialog: Option<RemoteDialog>,
}

/// A revision being read for *Compare with revision*, on another thread.
/// A text comparison of large files being opened on another thread (see
/// [`OxideMergeApp::start_background_open`]). Its result opens a tab only while it is still
/// listed: a cancelled one is taken off the list, so whatever it sends later is thrown away.
/// What an open on another thread made.
enum Made {
    Text(Box<TextView>),
    /// The archives compared, unpacked to these folders: compared once back on this thread.
    Archives(Vec<tempfile::TempDir>),
}

struct PendingOpen {
    id: u64,
    names: String,
    started: std::time::Instant,
    /// `None` when the job stopped because it was cancelled.
    rx: std::sync::mpsc::Receiver<Option<anyhow::Result<Made>>>,
    /// For archives being unpacked: the request to open with what they unpack to.
    archives: Option<OpenRequest>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    source: Vec<PathBuf>,
    descriptions: Vec<Option<String>>,
    /// The paths to add to the recent comparisons once the tab opens; not if it fails or is
    /// cancelled.
    recent: Option<Vec<String>>,
    /// With `recent` of two revisions: commits to keep on the tab once it opens.
    pins: [Option<String>; 2],
    /// The temporary copies the files are read from and, for each side, the server it was
    /// fetched from: claimed when the open starts, since the path fields that kept them are
    /// gone by then, and handed to the tab.
    temps: Vec<std::sync::Arc<tempfile::TempDir>>,
    remote: Vec<Option<RemoteFile>>,
    /// Opened from a folder compare: where it came from, given to its tab once it opens.
    from_folder: Option<FromFolder>,
}

/// What a tab opened from a folder compare is given: where it came from, the temporary copies
/// that compare reads from, and the review decision taken there.
#[derive(Clone)]
struct FromFolder {
    origin: Origin,
    temps: Vec<std::sync::Arc<tempfile::TempDir>>,
    review: crate::core::review_state::Decision,
}

/// Whether opening a folder file should force the hunk-review drawer open (already reviewed).
fn review_drawer_for(d: &crate::core::review_state::Decision) -> bool {
    use crate::core::review_state::State;
    !matches!(d.state, State::Unreviewed)
        || d.stale
        || d.current_hunk.is_some()
        || !d.hunks.is_empty()
        || !d.comment.is_empty()
        || !d.rationale.is_empty()
        || !d.tags.is_empty()
        || !d.reviewer.is_empty()
}

/// Files together at least this large are compared on another thread, with a *Cancel*
/// button, instead of holding the window still while they load.
const BACKGROUND_OPEN_BYTES: u64 = 32 << 20;

/// Two revisions being captured for *Compare Revisions…*.
struct RevisionsLoad {
    label: String,
    rx: std::sync::mpsc::Receiver<anyhow::Result<crate::core::revisions::Capture>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The form it was started from, shown again when capturing fails or is stopped.
    dialog: super::revisions_dialog::RevisionsDialog,
    /// Whether the new tab becomes the active one. A session restore keeps the saved tab.
    activate: bool,
    /// The request being captured, kept so a session saved meanwhile still lists this tab.
    req: crate::core::revisions::Request,
    /// The tab pin saved with a restored session or workspace.
    pinned: bool,
    /// Still part of the session while its tab is not open yet.
    persist: bool,
    /// Where a restored session wants this tab, so later file tabs do not jump ahead of it.
    insert_at: Option<usize>,
}

/// A two-revision compare waiting its turn, from the form or from a restored session.
struct PendingRevision {
    req: crate::core::revisions::Request,
    activate: bool,
    pinned: bool,
    persist: bool,
    insert_at: Option<usize>,
}

struct RevLoad {
    path: PathBuf,
    rev: String,
    /// What the tab compares with, other than the options: a project's, say.
    settings: RevSettings,
    rx: std::sync::mpsc::Receiver<anyhow::Result<(tempfile::TempDir, PathBuf)>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The dialog it was started from, shown again when reading fails or is stopped.
    dialog: Option<GitDialog>,
}

/// Settings a compare with a revision takes instead of the options, as a project or the command
/// line gives them; `None` for those it leaves as the options have them.
#[derive(Clone, Debug, Default)]
struct RevSettings {
    filter: Option<String>,
    recursive: Option<bool>,
    method: Option<CompareMethod>,
    rules: Option<String>,
    /// For a file: the compare type, and how a table compare matches records.
    kind: Option<FileKind>,
    table: Option<crate::core::table_match::TableMatch>,
    /// For a file: where the merge result is saved.
    output: Option<PathBuf>,
    /// Whether the working copy (the right side) is read-only too: for a folder, nothing may
    /// be copied to or deleted from it.
    work_read_only: bool,
    /// What to call the revision and the working copy, in place of `<path> @ <rev>` and the
    /// path.
    labels: [Option<String>; 2],
}

/// How long the Git dialog's path must stay unchanged before its commits are read.
const GIT_LOG_DELAY: std::time::Duration = std::time::Duration::from_millis(300);
/// How long a log read for an earlier path may run before a new path's starts anyway, so a
/// Subversion server that does not answer cannot hold up the list for every later path.
const STALE_LOG: std::time::Duration = std::time::Duration::from_secs(2);

struct PatchDialog {
    style: PatchStyle,
    context: usize,
    path: String,
}

#[derive(Clone, Copy)]
/// Questions about unsaved changes; tabs are named by id, as others may close meanwhile.
enum Prompt {
    CloseTab(u64),
    /// Replace the tab with the next (true) or previous (false) file of its folder compare.
    SwitchFile(u64, bool, bool),
    Exit,
}

/// How long an information toast stays up; error toasts stay until they are closed.
const TOAST_SECS: f64 = 4.0;
/// Toasts offering to undo an edit stay longer, to leave time to reach the button.
/// Folder compares that take at least this long announce when they finish unattended.
const LONG_COMPARE: std::time::Duration = std::time::Duration::from_secs(5);
const UNDO_TOAST_SECS: f64 = 8.0;
/// Snapshots left behind, offered at the start (see [`OxideMergeApp::recovery_dialog`]).
struct RecoveryOffer {
    found: Vec<recovery::Found>,
    /// For each of `found`, each of its tabs and each of its files: whether the file changed
    /// since. Found out once, not on every frame the dialog is drawn.
    changed: Vec<Vec<Vec<bool>>>,
    /// For each of `found`, each of its tabs: whether the user wants it restored.
    selected: Vec<Vec<bool>>,
    /// Whether the dialog lists paths and fingerprints in full.
    inspect: bool,
}

impl RecoveryOffer {
    fn new(found: Vec<recovery::Found>) -> RecoveryOffer {
        let changed = found
            .iter()
            .map(|f| match &f.snapshot {
                Ok(s) => s.tabs.iter().map(|t| t.changed_sources()).collect(),
                Err(_) => Vec::new(),
            })
            .collect();
        // Usable tabs start selected; corrupt snapshots have nothing to pick.
        let selected = found
            .iter()
            .map(|f| match &f.snapshot {
                Ok(s) => vec![true; s.tabs.len()],
                Err(_) => Vec::new(),
            })
            .collect();
        RecoveryOffer {
            found,
            changed,
            selected,
            inspect: false,
        }
    }

    fn selected_count(&self) -> usize {
        self.selected.iter().flatten().filter(|&&s| s).count()
    }
}

/// The most workspaces listed in the *Workspaces* menu; *Manage workspaces...* lists them all.
const MAX_WORKSPACE_MENU: usize = 15;
/// The longest name a workspace can be given.
const MAX_WORKSPACE_NAME: usize = 80;

struct Toast {
    text: String,
    error: bool,
    /// Done, but not all of it: stays until closed, as an error does, in the warning color.
    warning: bool,
    /// When the toast appeared, or when the pointer last left it, in `egui::InputState::time`.
    shown: Option<f64>,
    undo: Option<ToastUndo>,
    /// Optional button that activates a tab (e.g. a finished folder compare).
    action: Option<ToastAction>,
}

#[derive(Clone, PartialEq)]
enum ToastAction {
    /// Switch to this tab id.
    GoToTab { id: u64, label: String },
}

/// What a toast's Undo button puts back.
#[derive(Clone, PartialEq)]
enum ToastUndo {
    /// The last edit of this tab.
    Tab(u64),
    /// These recent comparisons and their names, after they were cleared.
    Recent(crate::config::ClearedRecent),
    /// This workspace, deleted from this index of [`Config::workspaces`].
    Workspace(usize, Workspace),
}

/// The light and dark colors shown while KDE colors carry a migrated accessibility setting, and
/// what they were built from.
struct KdeOverlay {
    /// When `kdeglobals` had changed as the scheme was read.
    stamp: Option<Option<std::time::SystemTime>>,
    /// The light and dark colors of the settings.
    own: (CustomTheme, CustomTheme),
    /// The scheme's light and dark colors with the migrated diff colors over them.
    shown: (CustomTheme, CustomTheme),
}

pub struct OxideMergeApp {
    baseline_start: Box<super::baseline_panel::BaselinePanel>,
    /// Folder synchronizations that did not finish, found at startup.
    sync_recovery: Option<super::sync_dialog::Recovery>,
    /// Tools → Operation History (unfinished syncs and abandoned session snapshots).
    operation_history: Option<super::operation_history::OperationHistoryDialog>,
    /// Whether an export of the settings includes the recent comparisons, servers and
    /// workspaces. Asked again each run, shared by the File menu and the Options dialog.
    settings_history: bool,
    /// The title bar's search box took typing last frame (it had the keyboard, or the pointer
    /// with nothing else taking typing): the shortcuts that type a character leave it to it.
    search_takes_typing: bool,
    /// The title last sent to this window, so that it is sent again only once it changes.
    window_title: super::window_title::TitleCache,
    /// Puts a maximized window right after a change of the display scale, on Windows.
    scale_watch: super::maximized::ScaleWatch,
    /// The workspace last opened or saved: the window's title while no compare is shown.
    /// Forgotten once its tabs are all closed.
    workspace_name: Option<String>,
    cfg: Config,
    saved_cfg: Config,
    /// The config with the options of the command line, and as loaded without them.
    cli_options: Option<(Config, Config)>,
    tabs: Vec<Tab>,
    active: usize,
    /// The start page is in front. Open tabs stay where they are; choosing one comes back to it.
    showing_start: bool,
    open_dlg: Option<OpenDialog>,
    /// The paths typed on the start page, and whether it asks for a base (3-way).
    start_paths: [String; 3],
    /// The path a fetch from a server put in each of `start_paths`, a temporary copy: once
    /// that copy is gone (its tab was closed), the field is emptied instead of naming nothing.
    start_fetched: [Option<String>; 3],
    start_three_way: bool,
    /// The start page's path field rows as last drawn, with the field each is for: a file
    /// dropped on one goes in it.
    start_drop_rows: Vec<(usize, egui::Rect)>,
    start_drop_pointer: Option<egui::Pos2>,
    /// The recent comparison being named on the start page.
    recent_rename: Option<RecentRename>,
    options_dlg: Option<OptionsDialog>,
    rule_dlg: Option<RuleDialog>,
    patch_dlg: Option<PatchDialog>,
    stats_dlg: Option<StatsDialog>,
    diagnostics_dlg: Option<DiagnosticsDialog>,
    save_job: Option<crate::ui::job_dialog::SaveJob>,
    run_job: Option<crate::ui::job_dialog::RunJob>,
    git_dlg: Option<GitDialog>,
    /// *Compare Revisions…*, and the two revisions it is capturing.
    revisions_dlg: Option<super::revisions_dialog::RevisionsDialog>,
    revisions_load: Option<RevisionsLoad>,
    /// Revision compares of a reopened workspace or session still to capture, one at a time.
    pending_revisions: std::collections::VecDeque<PendingRevision>,
    rev_load: Option<RevLoad>,
    /// Text comparisons being opened on other threads, oldest first.
    opening: Vec<PendingOpen>,
    /// Archives an open unpacked on another thread, for [`Self::try_open`] to compare: the
    /// paths it was asked for, and the folders they were unpacked to, in their order.
    extracted: Option<(Vec<PathBuf>, Vec<tempfile::TempDir>)>,
    next_open: u64,
    /// See [`BACKGROUND_OPEN_BYTES`]; tests lower it.
    background_open_bytes: u64,
    remote_dlg: Option<RemoteDialog>,
    remote_load: Option<RemoteLoad>,
    host_prompt: Option<HostPrompt>,
    upload: Option<UploadRun>,
    /// Uploads asked for while others were under way, started once they are done.
    upload_queue: Vec<UploadJob>,
    repack: Option<RepackRun>,
    /// The tab whose *Reload from server* waits for the user to agree to lose its changes.
    reload_prompt: Option<u64>,
    reload: Option<ReloadRun>,
    /// Fetches staged by the remote connection dialog, waiting for the tab they end up
    /// opening in to claim them (see [`PendingRemote`]).
    pending_remote: Vec<PendingRemote>,
    /// A server's questions while signing in (see [`remote::set_asker`]), from connections on
    /// other threads, and the one being answered.
    asks: Option<std::sync::mpsc::Receiver<AskRequest>>,
    ask: Option<AskRequest>,
    archive_password: Option<ArchivePrompt>,
    /// The archives given a password while opening, whose passwords are forgotten once it
    /// opened or was given up on (extractions keep their own).
    archive_passwords: Vec<PathBuf>,
    /// A folder report with file differences being written on another thread: its file.
    report_job: Option<(PathBuf, std::sync::mpsc::Receiver<Result<(), String>>)>,
    /// The shortest time between two frames, worked out on the first frame (see
    /// [`frame_floor`]); `None` until then.
    frame_floor: Option<Option<FrameFloor>>,
    /// When the last frame started, to keep frames `frame_floor` apart.
    last_frame: Option<std::time::Instant>,
    /// When the last frame that answered input started: such frames are kept apart from each
    /// other only (see [`frame_wait`]).
    last_input_frame: Option<std::time::Instant>,
    /// Whether this frame came with input, such as a key or the mouse, set before it is drawn.
    input_frame: bool,
    /// Whether the frame before this one came with input.
    after_input: bool,
    /// Whether the report being written opens in the system's viewer once done, to be printed.
    report_opens: bool,
    /// The PDF files written to be printed, readable only by the user; deleted when the
    /// program ends.
    prints: Vec<tempfile::TempPath>,
    /// Ctrl+Tab presses taken from the input before egui saw them.
    tab_keys: Vec<Cmd>,
    filters_dlg: bool,
    /// Whether Escape is for the Filters dialog: it was opened or last clicked in, rather than
    /// the view behind it, which has uses of its own for the key.
    filters_active: bool,
    /// The name being typed into the "Save as workspace..." dialog, while open, and whether
    /// its field still needs focus (only true the first frame it shows).
    workspace_save_dlg: Option<(String, bool)>,
    manage_workspaces: bool,
    /// The clipboard being read for [`Cmd::CompareClipboard`].
    clipboard_read: Option<std::sync::mpsc::Receiver<ClipboardRead>>,
    about: bool,
    help: bool,
    /// Tab search menu, hanging under the Switch tab button.
    switch_tabs: bool,
    /// Focus to restore when the menu closes without opening a tab.
    switcher_prior_focus: Option<egui::Id>,
    /// Comparisons closed this session that can be opened again, newest first.
    closed_tabs: Vec<ClosedTab>,
    next_closed_id: u64,
    /// When each open tab was last shown, for the menu's relative time.
    tab_seen: std::collections::HashMap<u64, std::time::Instant>,
    /// Instant the tab search menu opened; ages are frozen to this so they do not tick.
    switcher_opened_at: Option<std::time::Instant>,
    /// Hide location pane and tighten chrome while comparing.
    focus_diff: bool,
    /// Location pane setting restored when leaving focus mode.
    focus_diff_restore_location: Option<bool>,
    named_filters: Vec<FltFilter>,
    prompt: Option<Prompt>,
    /// Tabs with unsaved changes still to ask about after the one prompted, to close them all.
    close_queue: Vec<u64>,
    toasts: Vec<Toast>,
    font_lang: String,
    /// The interface and code font families the fonts were last installed with.
    applied_families: fonts::Families,
    /// The [`system_fonts::generation`](crate::ui::system_fonts::generation) of the installed
    /// fonts the fonts were last installed from.
    font_generation: u64,
    /// The smallest window size last asked of the window.
    applied_min_window: Option<egui::Vec2>,
    /// The families PDF reports were last told to embed (see [`fonts::set_document_families`]).
    document_families: fonts::Families,
    /// The interface font size the style was last built for, in egui points.
    applied_ui_px: Option<f32>,
    applied_lang: String,
    /// The dark mode and look the style was last built for.
    visuals_dark: Option<(bool, theme::Look)>,
    /// The custom light and dark theme colors the style was last built with.
    applied_colors: Option<(CustomTheme, CustomTheme)>,
    /// While the colors follow KDE Plasma: when `kdeglobals` last changed, and the color scheme
    /// read from it then.
    kde: Option<(Option<std::time::SystemTime>, Option<Imported>)>,
    /// When `kdeglobals` was last looked at.
    kde_checked: Option<f64>,
    /// The KDE scheme with the migrated diff colors over it, built once for each change of the
    /// scheme or of the settings' colors rather than every frame.
    kde_overlay: Option<KdeOverlay>,
    allow_close: bool,
    /// When to try saving the settings again after saving them failed.
    settings_retry: Option<f64>,
    /// Tab last scrolled into view in the tab strip.
    shown_active: Option<usize>,
    /// Bumped whenever [`Self::shown_active`] is cleared so vertical reveal can
    /// seed its scroll offset once per episode instead of every frame.
    tab_reveal_nonce: u32,
    /// A tab that opened a file without open conflicts, to move on from to the next (`true`) or
    /// previous file with conflicts on the next frame, one file a frame.
    pass_on: Option<(u64, bool)>,
    /// Whether the window had focus on the previous frame; files are checked for outside changes
    /// when it comes back.
    was_focused: bool,
    /// The widget that had the keyboard focus before a dialog opened, given it back once the
    /// last dialog closes; while no dialog is open, the focus at the start of the last frame.
    focus_before_dialog: Option<egui::Id>,
    /// While a dialog is open, the focus at the start of the last frame.
    focus_in_dialog: Option<egui::Id>,
    /// Whether a dialog was open in the last frame.
    was_modal: bool,
    /// The folder of the recovery snapshots (see [`recovery::dir`]).
    recovery_dir: Option<PathBuf>,
    /// The file name of this run's recovery snapshot (see [`recovery::own_name`]).
    recovery_name: String,
    /// When this run's snapshot was last written; `None` while it has none.
    recovery_at: Option<std::time::Instant>,
    /// The lock of this run's snapshot, held from its first write (see [`recovery::lock`]).
    recovery_lock: Option<std::fs::File>,
    recovery_writer: recovery::Writer,
    /// Whether recovery was on in the last frame.
    recovery_on: bool,
    /// Snapshots left behind by programs that did not close normally, offered at the start.
    recovery_offer: Option<RecoveryOffer>,
    /// The widget being given the focus back after a dialog, and how many more frames to try.
    focus_back: Option<(egui::Id, u8, Option<egui::Id>)>,
    next_tab_id: u64,
    /// Whether the open tabs are remembered for the next start; not when started to compare
    /// something given on the command line, so a one-off compare keeps the previous session.
    track_session: bool,
    palette: Option<(Palette, Vec<PaletteEntry<PaletteAction>>)>,
    /// Folding and wrapping last applied to the text views, to tell which side changed.
    text_layout: (bool, bool),
    /// `OXIDEMERGE_SMOKE_REPORT`: where to write what the window shows once its compares are
    /// done, then close; and the frames drawn so far.
    smoke: Option<(PathBuf, u32)>,
    /// `OXIDEMERGE_SCREENSHOT`: where to save a picture of the window once its compares are done,
    /// then close; with the steps of `OXIDEMERGE_SCREENSHOT_COMMAND` (commands by their label
    /// keys, such as `cmd.sync_folders`, clicks, right-clicks, hovers and selections) run
    /// first; and the frames drawn so far.
    screenshot: Option<Screenshot>,
    /// When a documentation screenshot asked the window to close: if the close is cancelled or
    /// ignored (seen on Windows), the process still ends shortly after.
    screenshot_closing: Option<std::time::Instant>,
}

/// Size and corner from `--geometry`, reapplied after the saved placement is
/// restored. `left` is how many kept frames may still move the window.
struct WindowPin {
    pos: Option<egui::Pos2>,
    size: Option<egui::Vec2>,
    /// Kept frames so far. The first report can match and then the system moves
    /// the window, so a match counts only after a few asks.
    sent: u8,
    /// Matching kept frames in a row, after those first asks.
    matched: u8,
    /// The latest pass already saw the requested placement. Only a kept frame counts it.
    holding: bool,
    left: u8,
}

static WINDOW_PIN: std::sync::Mutex<Option<WindowPin>> = std::sync::Mutex::new(None);

/// Remember a `--geometry` size and corner. The first kept frames put the window
/// back there, because the saved placement is applied as the window is created
/// and Windows can ignore the corner given at creation.
pub fn request_window_pin(pos: Option<egui::Pos2>, size: Option<[f32; 2]>) {
    if pos.is_none() && size.is_none() {
        return;
    }
    *WINDOW_PIN.lock().unwrap() = Some(WindowPin {
        pos,
        size: size.map(|[w, h]| egui::vec2(w, h)),
        sent: 0,
        matched: 0,
        holding: false,
        left: 8,
    });
}

fn near(got: f32, want: f32) -> bool {
    (got - want).abs() <= 2.0
}

fn push_window_pin(ctx: &egui::Context) {
    let (pos, size, sent, left) = {
        let slot = WINDOW_PIN.lock().unwrap();
        let Some(pin) = slot.as_ref() else {
            return;
        };
        (pin.pos, pin.size, pin.sent, pin.left)
    };
    if left == 0 {
        return;
    }
    let (outer, inner, monitor, minimized, maximized, fullscreen) = ctx.input(|i| {
        let view = i.viewport();
        (
            view.outer_rect,
            view.inner_rect,
            view.monitor_size,
            view.minimized,
            view.maximized,
            view.fullscreen,
        )
    });
    // Ask for a size the window can actually take. The font's minimum and the
    // monitor otherwise reject it, and the next ask fights that rejection.
    let size = size.map(|want| crate::ui::theme::clamp_window_size(want, monitor));
    let pos_ok = pos.is_none_or(|want| {
        outer.is_some_and(|rect| near(rect.min.x, want.x) && near(rect.min.y, want.y))
    });
    let size_ok = size.is_none_or(|want| {
        inner.is_some_and(|rect| near(rect.width(), want.x) && near(rect.height(), want.y))
    });
    // One matching frame is not enough: Windows can report the requested corner
    // and then move the window. Two kept frames in a row, after the first asks, is.
    // A discarded layout pass must not count, so this only marks the pass.
    if sent >= 3 && pos_ok && size_ok {
        if let Some(pin) = WINDOW_PIN.lock().unwrap().as_mut() {
            pin.holding = true;
        }
        return;
    }
    if let Some(pin) = WINDOW_PIN.lock().unwrap().as_mut() {
        pin.holding = false;
        pin.matched = 0;
    }
    // Minimized, maximized, and full-screen windows ignore a size and corner.
    if minimized == Some(true) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    }
    if fullscreen == Some(true) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
    }
    if maximized == Some(true) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
    }
    if let Some(size) = size {
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }
    if let Some(pos) = pos {
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
    }
}

fn note_window_pin_frame(ctx: &egui::Context) {
    // A layout pass that egui throws away is not a new frame. Counting it would
    // spend the pin before the window had been shown.
    if ctx.will_discard() {
        return;
    }
    let mut slot = WINDOW_PIN.lock().unwrap();
    let Some(pin) = slot.as_mut() else {
        return;
    };
    if pin.left == 0 {
        return;
    }
    if pin.holding {
        pin.holding = false;
        pin.matched = pin.matched.saturating_add(1);
        if pin.matched >= 2 {
            pin.left = 0;
            return;
        }
    }
    pin.sent = pin.sent.saturating_add(1);
    pin.left -= 1;
}

/// Set when the picture `OXIDEMERGE_SCREENSHOT` asks for was not saved.
static SCREENSHOT_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the picture `OXIDEMERGE_SCREENSHOT` asks for was not saved, so that the program
/// can end with an error rather than as if it had been.
pub fn screenshot_failed() -> bool {
    SCREENSHOT_FAILED.load(std::sync::atomic::Ordering::Relaxed)
}

/// A picture of the window asked for by `OXIDEMERGE_SCREENSHOT`.
struct Screenshot {
    path: PathBuf,
    width: Option<u32>,
    steps: std::collections::VecDeque<super::screenshot_steps::Step>,
    /// When the last step was done, so that what it set going, such as a list scrolling to
    /// what it opened, has come to rest in the picture.
    stepped_at: f64,
    /// When this capture started, for a wall-clock deadline independent of frame rate.
    started: std::time::Instant,
    /// Frames since the last successful step or start: settle delay and busy waits.
    frames: u32,
    /// Frames spent trying the current step after the window was ready. Separate from
    /// [`Self::frames`] so a long first load or dock preview does not burn the step timeout.
    tried: u32,
    /// Set once the picture is asked for; true when it has been saved.
    taken: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// Wall-clock limit for one `OXIDEMERGE_SCREENSHOT` run, under the script's 120s kill.
const SCREENSHOT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(100);
/// After the picture is done, how long to wait for a normal close before ending the process.
const SCREENSHOT_CLOSE_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

/// The close, minimize and zoom buttons of a macOS window, as the system draws them: their
/// fill and their rim. Measured on macOS 26, where they are 14 points across, 23 apart, with
/// the first centered 16 points from the window's top and left edges.
const WINDOW_BUTTONS: [([u8; 3], [u8; 3]); 3] = [
    ([255, 95, 87], [224, 68, 62]),
    ([254, 188, 46], [222, 161, 35]),
    ([40, 200, 64], [26, 171, 41]),
];
const WINDOW_BUTTON_FIRST: f32 = 16.0;
const WINDOW_BUTTON_STEP: f32 = 23.0;
const WINDOW_BUTTON_RADIUS: f32 = 7.0;

/// The part of a picture `ppp` pixels to the point the window buttons cover, with a little
/// room round them: (left, top, right, bottom) in pixels.
fn window_buttons_area(ppp: f32) -> (u32, u32, u32, u32) {
    let reach = WINDOW_BUTTON_RADIUS + 2.0;
    let right = WINDOW_BUTTON_FIRST + 2.0 * WINDOW_BUTTON_STEP + reach;
    let bottom = WINDOW_BUTTON_FIRST + reach;
    (
        0,
        0,
        (right * ppp).ceil() as u32,
        (bottom * ppp).ceil() as u32,
    )
}

/// Draws the macOS window buttons into the top-left corner of `img`, a picture of this
/// window at `ppp` pixels to the point, as the system draws them over the window. Only where
/// that corner is one plain color, as the room the window leaves for them is: a picture that
/// has them already, or is of something else, is left as it is. Whether it drew them.
fn paint_window_buttons(img: &mut image::RgbaImage, ppp: f32) -> bool {
    let (x0, y0, x1, y1) = window_buttons_area(ppp);
    if x1 > img.width() || y1 > img.height() {
        return false;
    }
    let plain = *img.get_pixel(x0, y0);
    let close = |a: &image::Rgba<u8>| (0..4).all(|i| a.0[i].abs_diff(plain.0[i]) <= 3);
    if !(y0..y1).all(|y| (x0..x1).all(|x| close(img.get_pixel(x, y)))) {
        return false;
    }
    let radius = WINDOW_BUTTON_RADIUS * ppp;
    // The rim is half a point wide, and never under a pixel.
    let inner = radius - (0.5 * ppp).max(1.0);
    const SAMPLES: u32 = 4;
    for (i, (fill, rim)) in WINDOW_BUTTONS.iter().enumerate() {
        let cx = (WINDOW_BUTTON_FIRST + i as f32 * WINDOW_BUTTON_STEP) * ppp;
        let cy = WINDOW_BUTTON_FIRST * ppp;
        let left = (cx - radius - 1.0).floor().max(0.0) as u32;
        let top = (cy - radius - 1.0).floor().max(0.0) as u32;
        for y in top..(cy + radius + 1.0).ceil() as u32 {
            for x in left..(cx + radius + 1.0).ceil() as u32 {
                // How much of the pixel the button covers, and how much of that its fill.
                let (mut outer_hits, mut inner_hits) = (0, 0);
                for sy in 0..SAMPLES {
                    for sx in 0..SAMPLES {
                        let px = x as f32 + (sx as f32 + 0.5) / SAMPLES as f32 - cx;
                        let py = y as f32 + (sy as f32 + 0.5) / SAMPLES as f32 - cy;
                        let d = (px * px + py * py).sqrt();
                        outer_hits += u32::from(d <= radius);
                        inner_hits += u32::from(d <= inner);
                    }
                }
                if outer_hits == 0 {
                    continue;
                }
                let n = (SAMPLES * SAMPLES) as f32;
                let (fill_w, rim_w) = (inner_hits as f32 / n, (outer_hits - inner_hits) as f32 / n);
                let under = img.get_pixel(x, y).0;
                let mut out = under;
                for c in 0..3 {
                    let v = fill[c] as f32 * fill_w
                        + rim[c] as f32 * rim_w
                        + under[c] as f32 * (1.0 - fill_w - rim_w);
                    out[c] = v.round().clamp(0.0, 255.0) as u8;
                }
                img.put_pixel(x, y, image::Rgba(out));
            }
        }
    }
    true
}

fn kind_name(k: FileKind) -> &'static str {
    match k {
        FileKind::Text => "text",
        FileKind::Binary => "binary",
        FileKind::Image => "image",
        FileKind::Web => "web",
    }
}

fn kind_from_name(s: &str) -> Option<FileKind> {
    [
        FileKind::Text,
        FileKind::Binary,
        FileKind::Image,
        FileKind::Web,
    ]
    .into_iter()
    .find(|&k| kind_name(k) == s)
}

/// The file after (or before) `rel` in folder compare `f` with differences, or with
/// `conflicts`, that both sides changed.
fn adjacent_file(
    f: &FolderView,
    cfg: &Config,
    rel: &str,
    forward: bool,
    conflicts: bool,
) -> Option<usize> {
    if conflicts {
        f.adjacent_conflict_file(cfg, rel, forward)
    } else {
        f.adjacent_different_file(cfg, rel, forward)
    }
}

/// What opening a file of a folder compare came to.
enum FolderOpen {
    /// It is open already, in the tab at this index.
    Found(usize),
    /// It is still being opened, on another thread.
    Opening,
    /// A tab of its own opens for it, now or once it is read.
    Opened,
    /// It could not be opened, for this reason.
    Failed(String),
}

fn revision_session_tab(req: &crate::core::revisions::Request, pinned: bool) -> SessionTab {
    SessionTab {
        paths: req.pinned_entry(&req.pinned),
        kind: Some(REVISIONS_KIND.into()),
        pinned,
        ..SessionTab::default()
    }
}

/// How an open went.
enum Opened {
    /// Done: its tab is open, or it needed none.
    Done,
    /// Still to come: read on another thread, or waiting for an archive's password.
    Pending,
    /// It failed, for this reason.
    Failed(String),
}

/// The kind of a saved tab of two revisions, whose paths are a recent entry of them (see
/// [`crate::core::revisions::Request::pinned_entry`]).
const REVISIONS_KIND: &str = "revisions";

/// What opening the project file `path` compares.
fn project_request(path: &Path) -> anyhow::Result<OpenRequest> {
    let p = Project::load(path)?;
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let base = abs.parent().unwrap_or(Path::new(""));
    Ok(OpenRequest {
        paths: p.resolved_paths(&abs),
        git_rev: p.rev.clone(),
        descriptions: p.descriptions.clone(),
        read_only: p.read_only.clone(),
        kind: p.kind.as_deref().and_then(kind_from_name),
        recursive: p.recursive,
        filter: p.filter.clone(),
        method: p.method,
        rules: p.rules.as_deref().map(|r| rules::absolute_spec(r, base)),
        table: p.table.clone(),
        file_pairs: p.file_pairs,
        ..Default::default()
    })
}

/// `now`, with each field still as the command line set it (`cli`) put back as it was loaded.
fn unchanged_as_loaded<T>(now: &T, cli: &T, loaded: &T) -> T
where
    T: Clone + serde::Serialize + serde::de::DeserializeOwned,
{
    let as_map = |v: &T| match serde_json::to_value(v) {
        Ok(serde_json::Value::Object(m)) => Some(m),
        _ => None,
    };
    let (Some(mut out), Some(cli), Some(loaded)) = (as_map(now), as_map(cli), as_map(loaded))
    else {
        return now.clone();
    };
    for (k, v) in out.iter_mut() {
        if cli.get(k) == Some(v) {
            if let Some(l) = loaded.get(k) {
                *v = l.clone();
            }
        }
    }
    serde_json::from_value(serde_json::Value::Object(out)).unwrap_or_else(|_| now.clone())
}

/// Save dialog filters of report types: name and extensions.
const HTML: (&str, &[&str]) = ("HTML", &["html", "htm"]);
const XML: (&str, &[&str]) = ("XML", &["xml"]);

/// `path` with ".html" added to its name.
fn with_html_ext(path: PathBuf) -> PathBuf {
    let mut name = path.into_os_string();
    name.push(".html");
    name.into()
}

/// An empty editable document for File → New.
fn blank_doc() -> TextDoc {
    let mut d = TextDoc::empty(None);
    d.lines.push(String::new());
    d.final_newline = false;
    d
}

#[cfg(test)]
thread_local! {
    /// Stands in for the real clipboard in tests, so they don't depend on one being available
    /// (or on what happens to be in it) in a CI sandbox. `None` means "use the real clipboard".
    static TEST_CLIPBOARD: std::cell::RefCell<Option<Result<String, String>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn set_test_clipboard(text: Result<&str, &str>) {
    TEST_CLIPBOARD.with(|c| {
        *c.borrow_mut() = Some(text.map(String::from).map_err(String::from));
    });
}

/// The most clipboard text compared, in MiB. The clipboard hands over its text whole, so this
/// bounds what is compared and kept, not what is read from it.
const MAX_CLIPBOARD_MIB: usize = 64;

/// What became of reading the clipboard: its text, or why there is none.
type ClipboardRead = Result<String, String>;

/// The system clipboard's current text. It can take seconds (on X11, waiting for the program
/// holding the clipboard), so it is read on a thread of its own.
fn read_clipboard_text() -> ClipboardRead {
    use arboard::Error;
    let mut cb = arboard::Clipboard::new().map_err(|_| tr("msg.clipboard_unavailable"))?;
    cb.get_text().map_err(|e| match e {
        Error::ContentNotAvailable => tr("msg.clipboard_empty").to_string(),
        Error::ClipboardOccupied => tr("msg.clipboard_busy").to_string(),
        Error::ConversionFailure => tr("msg.clipboard_not_text").to_string(),
        Error::ClipboardNotSupported => tr("msg.clipboard_unavailable").to_string(),
        e => trf("msg.clipboard_failed", &[("err", e.to_string())]),
    })
}

/// A new unsaved document holding the clipboard's text, for [`Cmd::CompareClipboard`].
fn clipboard_doc(read: ClipboardRead) -> anyhow::Result<TextDoc> {
    let text = read.map_err(|e| anyhow::anyhow!(e))?;
    if text.is_empty() {
        anyhow::bail!("{}", tr("msg.clipboard_empty"));
    }
    if text.len() > MAX_CLIPBOARD_MIB << 20 {
        anyhow::bail!(
            "{}",
            trf(
                "msg.clipboard_too_large",
                &[("n", MAX_CLIPBOARD_MIB.to_string())]
            )
        );
    }
    let mut doc = TextDoc::from_text(None, &text);
    doc.description = Some(tr("label.clipboard").to_string());
    Ok(doc)
}

fn kind_label(k: Option<FileKind>) -> &'static str {
    match k {
        None => tr("kind.auto"),
        Some(FileKind::Text) => tr("kind.text"),
        Some(FileKind::Binary) => tr("kind.binary"),
        Some(FileKind::Image) => tr("kind.image"),
        Some(FileKind::Web) => tr("kind.web"),
    }
}

/// The kind of view the active tab shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewKind {
    Empty,
    Text,
    Binary,
    Image,
    Folder,
    RemoteFolder,
    Web,
    Diffs,
}

/// The menus of the menu bar, by title.
const MENUS: [&str; 7] = [
    "menu.file",
    "menu.edit",
    "menu.view",
    "menu.compare",
    "menu.merge",
    "menu.tools",
    "menu.help",
];

/// What the menus know about the active tab, and what was picked from them.
struct Menus {
    view: ViewKind,
    /// Sides of a text compare (0 otherwise).
    panes: usize,
    /// Sides of a text or folder compare (0 otherwise).
    sides: usize,
    can_take_both: bool,
    /// The text compare shows the inline view, which edits no text (differences still copy).
    inline_view: bool,
    /// Whether another view is shown in place of a text compare's lines.
    no_lines: bool,
    /// The text compare shows a view that only compares, such as the Tree view: nothing is
    /// copied, merged or edited from it.
    compare_only: bool,
    /// The other ways the text compare can be shown, for [`Cmd::ShowView`].
    views: Vec<crate::ui::text_view::ViewMode>,
    /// The text compare has synchronization points, or a line picked for one.
    has_sync_points: bool,
    /// The tab compares two or more paths.
    has_source: bool,
    /// The folder compare of the tab is still running.
    folder_busy: bool,
    /// Files of the folder compare are still being copied or deleted.
    folder_job: bool,
    /// The tab has changes to save. For a folder compare, in what was extracted from an archive
    /// or fetched from a server: a plain folder is written as it is changed.
    unsaved: bool,
    /// The tab compares web pages, whichever way it shows them.
    web: bool,
    /// The web page tab shows the pages formatted, with its own differences to step through.
    formatted: bool,
    tabs: usize,
    /// How many of `tabs` are not pinned, for *Close all*.
    unpinned_tabs: usize,
    /// Focus mode is on, so it can be left from a view that cannot enter it.
    focus_diff: bool,
    picked: Option<Cmd>,
    /// Compare rules file picked for the active tab ("" = none).
    rules: Option<String>,
    recent: Option<Vec<String>>,
    clear_recent: bool,
    /// Whether any workspace is saved, for [`Cmd::ManageWorkspaces`] and [`Cmd::OpenWorkspace`].
    has_workspaces: bool,
    /// Whether the tab has a side fetched from a server, and nothing is being sent to or
    /// fetched from one, for [`Cmd::ReloadRemote`].
    can_reload: bool,
    /// The start page is in front of open tabs: Close does not apply to the hidden active tab.
    showing_start: bool,
    /// What was typed into the title bar's search box while it had the keyboard: the palette
    /// it opens starts with it.
    palette_query: Option<String>,
}

impl Menus {
    /// Whether `c` does something for the active tab, matching what [`App::run`] handles.
    fn enabled(&self, c: Cmd) -> bool {
        use Cmd::*;
        use ViewKind::{Binary, Diffs, Folder, Image, RemoteFolder, Text, Web};
        match (c, self.view) {
            (
                CopyRight | CopyLeft | CopyAllRight | CopyAllLeft | AutoMerge | TakeBoth(_) | Undo
                | Redo | Replace | Indent(_) | DuplicateLines | MoveLines(_) | SyncPoint
                | ClearSyncPoints,
                Text,
            ) if self.compare_only => false,
            (ShowView(mode), Text) => self.views.contains(&mode),
            (SaveAs(p), _) => p < self.panes,
            (TakeBoth(_), _) => self.can_take_both,
            (SaveProject, _) => self.has_source,
            (SaveJob, Folder) => !self.folder_busy,
            (RunJob, _) => true,
            (Refresh, _) if self.web => true,
            (NextTab | PrevTab, _) => self.tabs > 1,
            (SwitchTabs, _) => true,
            (FocusDiff, Text | Binary | Image | Folder | Diffs) => true,
            // Already in focus mode: allow leaving it from a view that cannot enter it.
            (FocusDiff, _) => self.focus_diff,
            (CloseTab, _) => self.tabs > 0 && !self.showing_start,
            (SaveAll, _) => self.tabs > 0,
            // Close all leaves the pinned tabs open.
            (CloseAllTabs, _) => self.unpinned_tabs > 0,
            (CompareAs(_), Text | Binary | Image | Web) => self.has_source,
            (
                Save | Undo | NextDiff | PrevDiff | FirstDiff | LastDiff | CopyRight | CopyLeft,
                Text | Binary | Image,
            ) => true,
            (GotoLine, Text) => !self.no_lines,
            (GotoLine, Folder | Diffs) => true,
            (CopyChangeLocation, Text | Folder | Diffs | Binary) => true,
            (
                Redo | Find | FindNext | FindPrev | GotoLine | CopyAllRight | CopyAllLeft,
                Text | Binary,
            ) => true,
            (NextConflict | PrevConflict | AutoMerge, Text | Folder) => self.sides == 3,
            (Replace | Indent(_) | DuplicateLines | MoveLines(_), Text) => !self.inline_view,
            (
                ToggleBookmark | NextBookmark | PrevBookmark | ClearBookmarks | BookmarkComment
                | SaveComparison | SyncPoint,
                Text,
            ) => true,
            (SaveComparison, Folder) => !self.folder_busy,
            // Files still being copied would reach the archive or the server in part.
            (Save, Folder) => self.unsaved && !self.folder_job,
            (ClearSyncPoints, Text) => self.has_sync_points,
            (
                Find | CopyRight | CopyLeft | SelectPattern | Statistics | NextDiff | PrevDiff
                | FirstDiff | LastDiff | ToggleFilePane,
                Folder,
            ) => true,
            // A report or patch of a folder compare still running would miss files.
            (HtmlReport | Slideshow | ExportPdf | Print, Folder) => !self.folder_busy,
            (Patch, Folder) => self.sides == 2 && !self.folder_busy,
            (SyncFolders, Folder) => self.sides == 2 && !self.folder_busy && !self.folder_job,
            (Patch, Text) => self.sides == 2,
            (
                HtmlReport | Slideshow | ExportPdf | Print | Statistics | ComparisonDiagnostics,
                Text,
            ) => true,
            (Refresh, Text | Folder | RemoteFolder | Web) => true,
            (NextDiff | PrevDiff | FirstDiff | LastDiff, Web) => self.formatted,
            (AllDiffs, Folder) => !self.folder_busy,
            (
                Save | Undo | NextDiff | PrevDiff | FirstDiff | LastDiff | CopyRight | CopyLeft
                | Refresh | Find,
                Diffs,
            ) => true,
            (
                New | CompareClipboard | Open | OpenRemote | OpenConflict | OpenProject
                | GitCompare | CompareRevisions | ApplyPatch | Options | CompareOptions | Filters
                | EditRules | EditTheme | Help | Palette | Exit | ZoomIn | ZoomOut | ZoomReset
                | ToggleCollapse | ToggleWrap | CloseTabAt(_) | CloseOtherTabs(_)
                | CloseTabsToRight(_) | SaveWorkspace | OperationHistory | ExportSettings
                | ImportSettings,
                _,
            ) => true,
            (ManageWorkspaces | OpenWorkspace(_), _) => self.has_workspaces,
            (ReloadRemote, _) => self.can_reload,
            (DeleteWorkspace(_), _) => true,
            _ => false,
        }
    }

    /// A menu item that runs `c` with its key, greyed out when it does nothing for the active tab.
    fn item(&mut self, ui: &mut egui::Ui, c: Cmd) {
        self.item_as(ui, tr(c.label()), c);
    }

    fn item_as(&mut self, ui: &mut egui::Ui, label: &str, c: Cmd) {
        if widgets::menu_item(ui, self.enabled(c), label, &c.shown_key()).clicked() {
            self.picked = Some(c);
            ui.close();
        }
    }
}

/// The layer [`OxideMergeApp::menu_width`] lays the menus out on.
const MENU_MEASURE: &str = "menu_measure";

/// The size of the logo at the start of the menu bar on macOS.
const BRAND_LOGO: f32 = 22.0;

/// Whether the logo at the start of the menu bar fits in `available` points beside menu titles
/// `menus` wide and the bar's icons `icons` wide. The logo is spaced from the first menu title
/// like the titles from each other, which `menus` counts.
pub(crate) fn brand_fits(available: f32, menus: f32, icons: f32) -> bool {
    available >= BRAND_LOGO + menus + icons
}

/// A submenu of a menu bar menu, opening as wide as the menus. Laid out by
/// [`OxideMergeApp::menu_width`], it is a plain button that also takes the room of the arrow it
/// has in a menu, followed by its contents, so the widest submenu sets the width of all menus.
fn submenu<R>(
    ui: &mut egui::Ui,
    title: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    submenu_measured(ui, title, true, add)
}

/// [`submenu`] for a list of the user's own entries, such as recent paths or rule names, which
/// are not measured: they may make it wider than the other menus, but never the other menus
/// wider, and the menus need not be measured again when they change.
fn submenu_list<R>(
    ui: &mut egui::Ui,
    title: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    submenu_measured(ui, title, false, add)
}

fn submenu_measured<R>(
    ui: &mut egui::Ui,
    title: &str,
    contents: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    if ui.layer_id().id != egui::Id::unique(MENU_MEASURE) {
        return widgets::submenu(ui, title, add);
    }
    let shown = ui.menu_button(title, |_| ());
    let arrow = egui::WidgetText::from("⏵")
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Button,
        )
        .size()
        .x;
    let width = shown.response.rect.width() + ui.spacing().item_spacing.x + arrow;
    ui.allocate_exact_size(vec2(width, 0.0), Sense::hover());
    if contents {
        ui.scope(add);
    }
    egui::InnerResponse::new(None, shown.response)
}

/// A menu item turning `on` on or off; see [`widgets::menu_check`].
fn check(ui: &mut egui::Ui, on: &mut bool, label: &str, keys: &str) {
    if widgets::menu_check(ui, *on, label, keys).clicked() {
        *on = !*on;
    }
}

fn edit_menu(ui: &mut egui::Ui, m: &mut Menus) {
    m.item(ui, Cmd::Undo);
    m.item(ui, Cmd::Redo);
    ui.separator();
    for c in [
        Cmd::Find,
        Cmd::Replace,
        Cmd::FindNext,
        Cmd::FindPrev,
        Cmd::GotoLine,
        Cmd::CopyChangeLocation,
    ] {
        m.item(ui, c);
    }
    ui.separator();
    ui.add_enabled_ui(m.view == ViewKind::Text, |ui| {
        submenu(ui, tr("menu.bookmarks"), |ui| {
            for c in [
                Cmd::ToggleBookmark,
                Cmd::NextBookmark,
                Cmd::PrevBookmark,
                Cmd::BookmarkComment,
            ] {
                m.item(ui, c);
            }
            ui.separator();
            m.item(ui, Cmd::ClearBookmarks);
        });
    });
    m.item(ui, Cmd::Indent(false));
    m.item(ui, Cmd::Indent(true));
    m.item(ui, Cmd::DuplicateLines);
    m.item(ui, Cmd::MoveLines(true));
    m.item(ui, Cmd::MoveLines(false));
    m.item(ui, Cmd::SelectPattern);
    ui.separator();
    m.item(ui, Cmd::Options);
}

fn merge_menu(ui: &mut egui::Ui, m: &mut Menus) {
    for c in [
        Cmd::CopyRight,
        Cmd::CopyLeft,
        Cmd::CopyAllRight,
        Cmd::CopyAllLeft,
    ] {
        m.item(ui, c);
    }
    ui.separator();
    let merge = if m.view == ViewKind::Folder {
        tr("cmd.folder_merge")
    } else {
        tr("cmd.auto_merge")
    };
    m.item_as(ui, merge, Cmd::AutoMerge);
    if m.view == ViewKind::Folder {
        m.item(ui, Cmd::SyncFolders);
    }
    m.item(ui, Cmd::TakeBoth(true));
    m.item(ui, Cmd::TakeBoth(false));
    ui.separator();
    m.item(ui, Cmd::SyncPoint);
    m.item(ui, Cmd::ClearSyncPoints);
}

/// File name of a compared path, or the whole URL.
fn recent_name(s: &str) -> String {
    if let Some(path) = s.strip_prefix(crate::core::revisions::RECENT_MARK) {
        return recent_name(path);
    }
    if web::is_url(s) || remote_scheme(s).is_some() {
        return s.to_string();
    }
    Path::new(s)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| s.to_string())
}

/// A recent comparison on a line: the name it was given, or else the names of its sides.
fn recent_title(cfg: &Config, paths: &[String]) -> String {
    cfg.recent_name(paths)
        .map_or_else(|| recent_label(paths), str::to_owned)
}

/// One recent compare on a line: the names of its sides, or the folder or file and the two
/// revisions it compares.
fn recent_label(paths: &[String]) -> String {
    if let Some(req) = crate::core::revisions::Request::from_recent(paths) {
        return revisions_label(&req);
    }
    paths
        .iter()
        .map(|p| recent_name(p))
        .collect::<Vec<_>>()
        .join(" ↔ ")
}

/// What a tab shows for title `full` of a compare of `source`: a name all sides share once,
/// followed by the folders that tell them apart; otherwise `full` alone.
fn tab_label(full: &str, source: &[PathBuf]) -> (String, Option<String>) {
    let parts: Vec<&str> = full.split(" ↔ ").map(|p| p.trim_end_matches('*')).collect();
    if parts.len() < 2 || parts.iter().any(|p| *p != parts[0]) || source.len() != parts.len() {
        return (full.to_string(), None);
    }
    let dirs: Vec<Vec<std::path::Component>> = source
        .iter()
        .map(|p| {
            p.parent()
                .map(|d| d.components().collect())
                .unwrap_or_default()
        })
        .collect();
    let common = (0..)
        .take_while(|&i| {
            dirs.iter()
                .all(|d| d.get(i).is_some() && d[i] == dirs[0][i])
        })
        .count();
    // Rebuilt as paths, so a drive or root left over keeps its own separator.
    let rest: Vec<String> = dirs
        .iter()
        .map(|d| {
            d[common..]
                .iter()
                .collect::<PathBuf>()
                .display()
                .to_string()
        })
        .collect();
    if rest.iter().all(|r| r.is_empty()) {
        // The same file on every side.
        return (full.to_string(), None);
    }
    let folders = rest
        .iter()
        .map(|r| if r.is_empty() { "." } else { r.as_str() })
        .collect::<Vec<_>>()
        .join(" ↔ ");
    (parts[0].to_string(), Some(folders))
}

/// Find a short path that distinguishes this tab from others with the same label.
fn tab_menu_context(paths: &[PathBuf], peers: &[&[PathBuf]]) -> Option<String> {
    fn common_parent(paths: &[PathBuf]) -> Option<&Path> {
        paths.first()?.parent()?.ancestors().find(|parent| {
            paths
                .iter()
                .all(|path| path.parent().is_some_and(|dir| dir.starts_with(parent)))
        })
    }

    fn suffix(path: &Path, depth: usize) -> PathBuf {
        path.components()
            .skip(path.components().count().saturating_sub(depth))
            .collect()
    }

    let peers: Vec<_> = peers
        .iter()
        .copied()
        .filter(|other| *other != paths)
        .collect();
    if paths.is_empty() || peers.is_empty() {
        return None;
    }
    if let Some(parent) = common_parent(paths) {
        let other_parents: Vec<_> = peers.iter().map(|other| common_parent(other)).collect();
        for depth in 1..=parent.components().count() {
            let label = suffix(parent, depth);
            if other_parents
                .iter()
                .all(|other| other.is_none_or(|other| suffix(other, depth) != label))
            {
                return Some(label.display().to_string());
            }
        }
    }

    // Comparisons under the same parent may still differ in their individual side paths.
    let parent_suffixes = |paths: &[PathBuf], depth| {
        paths
            .iter()
            .map(|path| suffix(path.parent().unwrap_or(Path::new("")), depth))
            .collect::<Vec<_>>()
    };
    let max_depth = paths
        .iter()
        .filter_map(|path| path.parent())
        .map(|path| path.components().count())
        .max()
        .unwrap_or(0);
    for depth in 1..=max_depth {
        let sides = parent_suffixes(paths, depth);
        if peers
            .iter()
            .all(|other| parent_suffixes(other, depth) != sides)
        {
            return Some(
                sides
                    .iter()
                    .map(|side| side.display().to_string())
                    .collect::<Vec<_>>()
                    .join(" ↔ "),
            );
        }
    }
    None
}

/// Fit a tab label. Each side keeps the start of its file name and a short
/// extension, and the end of the name when the width still has room. A shared
/// suffix such as `ware.bin` is not the only part left visible.
fn fit_tab_text(ui: &egui::Ui, text: &str, font: &FontId, width: f32) -> String {
    let measure = |text: &str| {
        ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
                .size()
                .x
        })
    };
    if measure(text) <= width {
        return text.to_owned();
    }
    let separator = " ↔ ";
    let parts: Vec<_> = text.split(separator).collect();
    let natural: Vec<_> = parts.iter().map(|part| measure(part)).collect();
    let mut sorted = natural.clone();
    sorted.sort_by(f32::total_cmp);
    let mut remaining = width - measure(separator) * (parts.len() - 1) as f32;
    let mut part_width = 0.0;
    for (i, natural_width) in sorted.into_iter().enumerate() {
        part_width = remaining / (parts.len() - i) as f32;
        if natural_width >= part_width {
            break;
        }
        remaining -= natural_width;
    }
    let fit = |(part, natural_width): (&str, f32)| {
        if natural_width <= part_width {
            return part.to_owned();
        }
        shorten_tab_name(part, part_width, &measure)
    };
    parts
        .into_iter()
        .zip(natural)
        .map(fit)
        .collect::<Vec<_>>()
        .join(separator)
}

/// `name.ext` with a short extension, or the whole name when it has none.
fn split_short_ext(part: &str) -> (&str, &str) {
    let Some(dot) = part.rfind('.') else {
        return (part, "");
    };
    if dot == 0 {
        return (part, "");
    }
    let ext = &part[dot..];
    let n = ext.chars().count();
    if (2..=6).contains(&n) && !ext.chars().any(|c| c.is_whitespace()) {
        (&part[..dot], ext)
    } else {
        (part, "")
    }
}

/// Shorten one file name to `width`. The extension stays when it fits, the
/// first graphemes of the stem stay so same-extension names still differ, and
/// the rest of the budget keeps the end of the stem.
fn shorten_tab_name(part: &str, width: f32, measure: &impl Fn(&str) -> f32) -> String {
    use unicode_segmentation::UnicodeSegmentation;

    if measure(part) <= width || measure("…") > width {
        return if measure(part) <= width {
            part.to_owned()
        } else {
            "…".to_owned()
        };
    }
    let (stem0, ext0) = split_short_ext(part);
    let (stem, ext) = if !ext0.is_empty() && measure(&format!("…{ext0}")) <= width {
        (stem0, ext0)
    } else {
        (part, "")
    };
    let mut bounds: Vec<usize> = stem.grapheme_indices(true).map(|(i, _)| i).collect();
    bounds.push(stem.len());
    let n = bounds.len() - 1;
    let render = |keep: usize| -> String {
        if keep == 0 || n == 0 {
            return format!("…{ext}");
        }
        let keep = keep.min(n);
        // Prefer the readable start. Leave a short tail with the extension so
        // `firmware.bin` and `software.bin` do not both collapse to the same ending.
        let tail_n = if keep < 4 {
            keep / 3
        } else if keep < 10 {
            2
        } else {
            3
        };
        let head_n = keep - tail_n;
        let head = &stem[..bounds[head_n]];
        if tail_n == 0 {
            format!("{head}…{ext}")
        } else {
            let tail = &stem[bounds[n - tail_n]..];
            format!("{head}…{tail}{ext}")
        }
    };
    let mut best = render(0);
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let keep = lo + (hi - lo).div_ceil(2);
        let candidate = render(keep);
        if measure(&candidate) <= width {
            best = candidate;
            lo = keep;
        } else if keep == 0 {
            break;
        } else {
            hi = keep - 1;
        }
    }
    best
}

/// `s`, cut to `max` characters with an ellipsis.
fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        s.chars().take(max - 2).collect::<String>() + "…"
    } else {
        s.to_string()
    }
}

/// Card of the start page's recent list: the compared names, with where they are below.
/// What the start page's fields still need, or what comparing them opens.
#[derive(Clone, Copy, PartialEq, Debug)]
enum StartCheck {
    /// The `k`th side shown is empty.
    Need(usize),
    /// Nothing is at the `k`th side's path.
    Missing(usize),
    /// Every side names something: the kind of comparison, as [`compare_kind`] names it.
    Ready(&'static str),
}

/// Checks the start page's fields `slots`, from the first side to the last.
fn start_check(paths: &[String; 3], slots: &[usize]) -> StartCheck {
    let text = |s: usize| paths[s].trim().trim_matches('"');
    if let Some(k) = slots.iter().position(|&s| text(s).is_empty()) {
        return StartCheck::Need(k);
    }
    if let Some(k) = slots
        .iter()
        .position(|&s| path_kind(text(s)) == PathKind::Missing)
    {
        return StartCheck::Missing(k);
    }
    let shown: Vec<String> = slots.iter().map(|&s| text(s).to_owned()).collect();
    StartCheck::Ready(compare_kind(&shown))
}

/// The kind of comparison the paths or addresses `paths` open, in a few words: folders, files,
/// a 3-way merge, web pages or files on a server, or that a path leads nowhere now.
/// A compare of two revisions on a line: `repo  v1 ↔ v2`.
fn revisions_label(req: &crate::core::revisions::Request) -> String {
    format!(
        "{}  {} ↔ {}",
        recent_name(&req.path.display().to_string()),
        req.left,
        req.right
    )
}

fn compare_kind(paths: &[String]) -> &'static str {
    if let Some(req) = crate::core::revisions::Request::from_recent(paths) {
        return tr(match (req.scope, req.merge_base) {
            (_, true) => "start.kind_revisions_branch",
            (crate::core::revisions::Scope::Changed, _) => "start.kind_revisions_changed",
            _ => "start.kind_revisions",
        });
    }
    if paths.iter().any(|p| web::is_url(p)) {
        return tr("start.kind_web");
    }
    if paths.iter().any(|p| remote_scheme(p).is_some()) {
        return tr("start.kind_remote");
    }
    let kinds: Vec<PathKind> = paths.iter().map(|p| path_kind(p)).collect();
    if kinds.contains(&PathKind::Missing) {
        tr("start.kind_missing")
    } else if paths.len() == 3 {
        tr("start.kind_three_way")
    } else if kinds.iter().all(|&k| k == PathKind::Dir) {
        tr("start.kind_folders")
    } else {
        tr("start.kind_files")
    }
}

/// Native coordinates are preferred during an external drag. Without them, only use a fresh
/// pointer event, since egui's last position may predate the drag entirely.
fn drop_pointer(ctx: &egui::Context, frame: &eframe::Frame) -> Option<egui::Pos2> {
    crate::ui::os_cursor::pointer(ctx, frame).or_else(|| {
        ctx.input(|i| {
            match i.events.iter().rev().find(|event| {
                matches!(
                    event,
                    egui::Event::PointerMoved(_) | egui::Event::PointerGone
                )
            }) {
                Some(egui::Event::PointerMoved(pos)) => Some(*pos),
                _ => None,
            }
        })
    })
}

/// Whether one file dropped on the window opens by itself, rather than being one side of a
/// comparison: a project, a saved review or comparison, or a file holding conflict markers.
fn opens_alone(p: &Path) -> bool {
    project::is_project(p)
        || text::extension(p) == crate::core::review::EXT
        || saved::is_saved_compare(p)
        || (p.is_file()
            && conflict::has_markers(p)
            && text::load_doc(p, None).is_ok_and(|doc| conflict::parse(&doc.lines).is_some()))
}

/// A recent comparison being named on the start page, and the name typed so far.
struct RecentRename {
    paths: Vec<String>,
    name: String,
    /// Whether the field was given the keyboard focus yet.
    focused: bool,
}

/// The field a recent comparison is named in, in place of its card. Returns, once done, the
/// name to give it (Enter, or clicking elsewhere), or `None` to leave it as it was (Escape).
fn rename_field(ui: &mut egui::Ui, w: f32, r: &mut RecentRename) -> Option<Option<String>> {
    // Read before the field takes the key to give up the focus with.
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let field = ui
        .allocate_ui_with_layout(vec2(w, 56.0), Layout::left_to_right(Align::Center), |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut r.name)
                    .hint_text(tr("start.recent_name_hint"))
                    .desired_width(w),
            )
            .accessible_name(tr("start.recent_name_hint"))
        })
        .inner;
    if !r.focused {
        field.request_focus();
        r.focused = true;
        return None;
    }
    if escape {
        return Some(None);
    }
    (field.lost_focus() || !field.has_focus()).then(|| Some(r.name.clone()))
}

/// What was done to a recent comparison's card.
#[derive(Default)]
struct CardUse {
    open: bool,
    pin: bool,
}

/// A recent comparison on the start page: its name, or its sides' names, over the kind of
/// comparison and the folders it is in. A pinned one shows its pin; pointing at one shows a pin
/// to pin it with.
fn recent_card(
    ui: &mut egui::Ui,
    w: f32,
    paths: &[String],
    name: Option<&str>,
    pinned: bool,
) -> (egui::Response, CardUse) {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 56.0), Sense::click());
    let mut used = CardUse {
        open: resp.clicked(),
        pin: false,
    };
    let revisions = crate::core::revisions::Request::from_recent(paths);
    let names: Vec<String> = match &revisions {
        Some(req) => vec![revisions_label(req)],
        None => paths.iter().map(|p| recent_name(p)).collect(),
    };
    let title = name.map_or_else(|| names.join("  ↔  "), str::to_owned);
    let kind = compare_kind(paths);
    // Read out as its name, or its sides' names, and its kind.
    let spoken = name.map_or_else(|| names.join(" ↔ "), str::to_owned);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{spoken}, {kind}"))
    });
    if !ui.is_rect_visible(rect) {
        return (resp, used);
    }
    // The pin, while pinned, pointed at or reached with the keyboard (on the card or itself).
    let pin_id = resp.id.with("pin");
    let pin_had_focus = ui
        .data(|d| d.get_temp::<egui::Id>(pin_id))
        .is_some_and(|id| ui.memory(|m| m.has_focus(id)));
    let show_pin = pinned || ui.rect_contains_pointer(rect) || resp.has_focus() || pin_had_focus;
    let hovered = resp.hovered() || ui.rect_contains_pointer(rect);
    ui.painter().rect(
        rect,
        theme::radius::LG,
        if hovered {
            p.frame_background.blend(p.item_hover)
        } else {
            p.frame_background
        },
        Stroke::new(1.0_f32, if hovered { p.accent } else { p.border }),
        egui::StrokeKind::Inside,
    );
    let repo = revisions.as_ref().map(|r| r.path.display().to_string());
    let first = repo
        .as_deref()
        .unwrap_or_else(|| paths.first().map(String::as_str).unwrap_or_default());
    let icon = match path_kind(first) {
        PathKind::Url => Icon::Globe,
        PathKind::Dir => Icon::Folder,
        PathKind::File | PathKind::Missing => Icon::File,
    };
    crate::ui::icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(
                rect.left() + 10.0 + theme::icon_px(16.0) / 2.0,
                rect.center().y,
            ),
            egui::Vec2::splat(theme::icon_px(16.0)),
        ),
        icon,
        p.text_dim,
    );
    let dir = |s: &String| -> String {
        if web::is_url(s) {
            return String::new();
        }
        Path::new(s)
            .parent()
            .map(|d| d.display().to_string())
            .unwrap_or_default()
    };
    // Two revisions: the folder or file they are of, in full.
    let mut dirs: Vec<String> = match &repo {
        Some(repo) => vec![repo.clone()],
        None => paths.iter().map(dir).collect(),
    };
    dirs.dedup();
    // A named comparison tells its files apart below its name; others, the folders they are in.
    let source = if name.is_some() {
        names.join("  ↔  ")
    } else {
        dirs.retain(|d| !d.is_empty());
        dirs.join("  ↔  ")
    };
    let context = if source.is_empty() {
        kind.to_owned()
    } else {
        format!("{kind}  ·  {source}")
    };
    let pin_w = if show_pin {
        theme::icon_px(16.0) + 12.0
    } else {
        0.0
    };
    let clip = ui.painter().with_clip_rect(egui::Rect::from_min_max(
        egui::pos2(rect.left() + 14.0 + theme::icon_px(16.0), rect.top()),
        egui::pos2(rect.right() - 10.0 - pin_w, rect.bottom()),
    ));
    let x = rect.left() + 20.0 + theme::icon_px(16.0);
    // Ended with an ellipsis where they don't fit, rather than cut off in a letter; the
    // tooltip has the paths in full.
    let room = clip.clip_rect().right() - x;
    // Folders that don't fit lose their first parts alike, so the ends that tell the sides
    // apart stay in sight.
    let font = FontId::proportional(theme::size::small());
    let fits = |t: &str| {
        ui.painter()
            .layout_no_wrap(t.to_owned(), font.clone(), p.text_dim)
            .size()
            .x
            <= room
    };
    let context = if name.is_none() && !dirs.is_empty() && !fits(&context) {
        let parts: Vec<Vec<&str>> = dirs
            .iter()
            .map(|d| d.split(['/', '\\']).filter(|s| !s.is_empty()).collect())
            .collect();
        let most = parts.iter().map(Vec::len).max().unwrap_or(0);
        (1..most)
            .rev()
            .map(|keep| {
                let shown: Vec<String> = dirs
                    .iter()
                    .zip(&parts)
                    .map(|(d, p)| {
                        if p.len() <= keep {
                            d.clone()
                        } else {
                            let sep = if d.contains('\\') { "\\" } else { "/" };
                            format!("…{sep}{}", p[p.len() - keep..].join(sep))
                        }
                    })
                    .collect();
                format!("{kind}  ·  {}", shown.join("  ↔  "))
            })
            .find(|t| fits(t))
            .unwrap_or(context)
    } else {
        context
    };
    for (text, font, color, dy) in [
        (
            title.as_str(),
            theme::semibold(theme::size::control()),
            p.text,
            -8.0,
        ),
        (
            context.as_str(),
            FontId::proportional(theme::size::small()),
            p.text_dim,
            9.0,
        ),
    ] {
        let galley = widgets::elided_galley(ui, text, font, room, color);
        let at = egui::pos2(x, rect.center().y + dy - galley.size().y / 2.0);
        clip.galley(at, galley, color);
    }
    widgets::focus_ring(ui, &resp, rect, theme::radius::LG);
    if show_pin {
        let size = theme::icon_px(16.0);
        let at = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 10.0 - size / 2.0, rect.center().y),
            egui::Vec2::splat(size),
        );
        let label = if pinned {
            tr("start.recent_unpin")
        } else {
            tr("start.recent_pin")
        };
        // Its own place over the card, taking none of the row's room.
        let mut over = ui.new_child(egui::UiBuilder::new().id_salt(pin_id).max_rect(at));
        let pin = widgets::mini_icon_button(&mut over, Icon::Pin, label);
        if pinned && !pin.hovered() {
            // Pinned shows in the accent color, over the button's own dimmer drawing.
            crate::ui::icons::paint(ui.painter(), pin.rect.shrink(2.5), Icon::Pin, p.accent);
        }
        ui.data_mut(|d| d.insert_temp(pin_id, pin.id));
        used.pin = pin.clicked();
    }
    let resp = resp
        .on_hover_text(paths.join("\n"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    (resp, used)
}

/// Marks a path field with what the typed path points to, and outlines it when nothing is there.
/// Margin of a path field that keeps a status mark inside its right end. The left and
/// vertical padding are the control padding of the density in use, as every other single-line
/// field's, so a path field is the same height as the combo box beside it.
fn path_field_margin(ui: &egui::Ui) -> Margin {
    let pad = ui.spacing().button_padding;
    Margin {
        left: pad.x.round() as i8,
        right: 28,
        top: pad.y.round() as i8,
        bottom: pad.y.round() as i8,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PathKind {
    Url,
    Dir,
    File,
    Missing,
}

/// How long [`path_kind`] trusts what it found.
const PATH_KIND_TTL: std::time::Duration = std::time::Duration::from_secs(2);

/// What `raw` points to, looked up at most every [`PATH_KIND_TTL`] per path: the start page
/// and the Open dialog are drawn continuously, and a network path can be slow to answer.
fn path_kind(raw: &str) -> PathKind {
    use std::collections::HashMap;
    use std::time::Instant;
    type Cache = HashMap<String, (PathKind, Instant)>;
    static CACHE: std::sync::Mutex<Option<Cache>> = std::sync::Mutex::new(None);
    if web::is_url(raw) || remote_scheme(raw).is_some() {
        return PathKind::Url;
    }
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(&(kind, at)) = cache.get(raw) {
        if at.elapsed() < PATH_KIND_TTL {
            return kind;
        }
    }
    let path = Path::new(raw);
    let kind = if path.is_dir() {
        PathKind::Dir
    } else if path.exists() {
        PathKind::File
    } else {
        PathKind::Missing
    };
    if cache.len() > 256 {
        cache.clear();
    }
    cache.insert(raw.to_string(), (kind, Instant::now()));
    kind
}

/// The protocol of a server address typed into a path field, `sftp://…` or one of FTP's.
fn remote_scheme(text: &str) -> Option<remote::Protocol> {
    remote::Protocol::from_scheme(text.split_once("://")?.0)
}

fn path_status(ui: &egui::Ui, field: &egui::Response, text: &str) {
    let raw = text.trim().trim_matches('"');
    if raw.is_empty() {
        return;
    }
    let p = pal(ui);
    // Looks again once the status may be out of date, even with nothing else happening.
    ui.ctx().request_repaint_after(PATH_KIND_TTL);
    let (icon, color, what) = match path_kind(raw) {
        PathKind::Url => (
            Icon::Globe,
            p.accent,
            remote_scheme(raw).map_or("kind.web", protocol_key),
        ),
        PathKind::Dir => (Icon::Folder, p.success, "col.folder"),
        PathKind::File => (Icon::File, p.success, "filters.source"),
        PathKind::Missing => (Icon::Warning, p.danger, "msg.not_exist"),
    };
    // The response covers the whole field, margin included.
    let r = field.rect;
    let icon_rect = path_status_rect(r);
    crate::ui::icons::paint(ui.painter(), icon_rect, icon, color);
    if what == "msg.not_exist" {
        ui.painter().rect_stroke(
            r,
            theme::radius::MD,
            Stroke::new(1.5_f32, p.danger),
            egui::StrokeKind::Inside,
        );
    }
    // Pointing at the mark says what it stands for.
    ui.interact(
        icon_rect.expand(4.0),
        field.id.with("status"),
        Sense::hover(),
    )
    .on_hover_text(tr(what));
}

/// Where the mark of [`path_status`] is in a path field at `field`: at its right end, inside
/// it, in the room [`path_field_margin`] keeps clear of the text.
fn path_status_rect(field: egui::Rect) -> egui::Rect {
    egui::Rect::from_center_size(
        egui::pos2(field.right() - 15.0, field.center().y),
        vec2(14.0, 14.0),
    )
}

/// The path field of a side of a comparison, which a screen reader names by its side's chip,
/// `side`.
fn comparison_path_field(
    ui: &mut egui::Ui,
    side: egui::Id,
    path: &mut String,
    pending: &[PendingRemote],
    width: f32,
) -> egui::Response {
    // The field holds the local copy a fetch was staged to, which is what a comparison is
    // opened from, but shows the address on the server it stands for.
    let mut shown = pending
        .iter()
        .find(|p| p.local == Path::new(path))
        .map(|p| remote::label(&p.file.conn, &p.file.remote_path));
    let edit = shown.as_mut().unwrap_or(path);
    let field = ui
        .add(
            egui::TextEdit::singleline(edit)
                .hint_text(egui::RichText::new(tr("dlg.path_hint")).color(pal(ui).text_dim))
                .margin(path_field_margin(ui))
                .desired_width(width),
        )
        .labelled_by(side);
    if let (true, Some(shown)) = (field.changed(), shown) {
        *path = shown;
    }
    path_status(ui, &field, path);
    field
}

/// Options search result: the setting, and the tab it lives on.
fn option_result_row(ui: &mut egui::Ui, icon: Icon, label: &str, tab: &str) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{label} — {tab}"))
    });
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, theme::radius::MD, p.item_hover);
    }
    crate::ui::icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(
                rect.left() + 10.0 + theme::icon_px(16.0) / 2.0,
                rect.center().y,
            ),
            egui::Vec2::splat(theme::icon_px(16.0)),
        ),
        icon,
        p.text_dim,
    );
    let clip = ui.painter().with_clip_rect(rect.shrink2(vec2(10.0, 0.0)));
    let x = rect.left() + 20.0 + theme::icon_px(16.0);
    clip.text(
        egui::pos2(x, rect.center().y - 8.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(theme::size::control()),
        p.text,
    );
    clip.text(
        egui::pos2(x, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        tab,
        FontId::proportional(theme::size::small()),
        p.text_dim,
    );
    widgets::focus_ring(ui, &resp, rect, theme::radius::MD);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Full-window highlight while files are dragged over the window.
fn drop_overlay(ctx: &egui::Context, filling_dialog: bool) {
    let count = ctx.input(|i| i.raw.hovered_files.len());
    if count == 0 {
        return;
    }
    let p = theme::palette(ctx.global_style().visuals.dark_mode);
    let screen = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("drop_overlay"),
    ));
    painter.rect_filled(screen, 0.0, p.background.gamma_multiply(0.82));
    let frame = screen.shrink(14.0);
    // Square like the dashed outline drawn over it.
    painter.rect_filled(frame, 0.0, p.accent.gamma_multiply(0.06));
    painter.extend(egui::Shape::dashed_line(
        &[
            frame.left_top(),
            frame.right_top(),
            frame.right_bottom(),
            frame.left_bottom(),
            frame.left_top(),
        ],
        Stroke::new(2.0_f32, p.accent),
        10.0,
        6.0,
    ));
    let c = frame.center();
    let tile = egui::Rect::from_center_size(c - vec2(0.0, 40.0), vec2(64.0, 64.0));
    painter.rect_filled(tile, theme::radius::XL, p.item_selected);
    crate::ui::icons::paint(&painter, tile.shrink(16.0), Icon::Drop, p.accent);
    let title = if filling_dialog {
        tr("app.drop_fill")
    } else {
        tr("app.drop_overlay")
    };
    painter.text(
        c + vec2(0.0, 14.0),
        Align2::CENTER_CENTER,
        title,
        theme::semibold(theme::size::heading()),
        p.text,
    );
    if !filling_dialog {
        painter.text(
            c + vec2(0.0, 42.0),
            Align2::CENTER_CENTER,
            tr("app.drop_overlay_desc"),
            FontId::proportional(theme::size::body()),
            p.text_dim,
        );
    }
}

/// What a tab click, drag or menu asked the application to do.
#[derive(Default)]
struct TabOutcome {
    close: Option<usize>,
    activate: Option<usize>,
    /// Open the start page in front of the tabs (Chrome-style + → Home).
    show_home: bool,
    tab_cmd: Option<Cmd>,
    recovery_toggle: Option<usize>,
    pin_toggle: Option<usize>,
    drag_move: Option<(usize, usize)>,
}

/// One open comparison, as either tab orientation shows it.
struct TabFace {
    index: usize,
    id: u64,
    /// Brief basename on the strip / list (one line). Same-named tabs stay a filename only.
    name: String,
    modified: bool,
    pinned: bool,
    icon: Icon,
    /// Open-tabs / a11y / hover: [`Self::name`], plus a short parent path only when tabs
    /// would otherwise look the same.
    row_label: String,
    /// Comparison kind, shown beside the name in the switcher.
    kind: String,
    /// Compact status for the switcher (read-only, rules, conflicts, review).
    status: String,
    accessible: String,
    /// Full paths for Copy Path; kept separate from [`Self::tooltip`].
    paths: Vec<String>,
    tooltip: String,
    haystack: String,
}

/// Activate, pin, close or reopen from the tab search menu.
#[derive(Default)]
struct OpenTabsAction {
    activate: Option<usize>,
    pin: Option<usize>,
    close: Option<usize>,
    /// Index into [`OxideMergeApp::closed_tabs`].
    reopen: Option<usize>,
}

/// A comparison closed during this session, enough to open it again.
#[derive(Clone)]
struct ClosedTab {
    id: u64,
    /// Brief name, as on the tab.
    name: String,
    /// Folder or kind, under the name.
    place: String,
    icon: Icon,
    haystack: String,
    closed_at: std::time::Instant,
    /// Passed to [`OxideMergeApp::open_recent`] or opened as paths.
    recent: Vec<String>,
    read_only: Vec<bool>,
    /// Mergetool result file, when the closed tab wrote somewhere other than the base.
    output: Option<String>,
}

/// The layout the window should draw. While Options is open this is the draft,
/// so Cancel puts the previous layout back.
struct TabPresentation {
    layout: TabLayoutMode,
    width: f32,
    collapsed: bool,
}

fn tab_kind_label(content: &Content) -> String {
    match content {
        Content::Folder(_) | Content::RemoteFolder(_) => tr("opt.tab_folder").into(),
        Content::Text(_) => tr("kind.text").into(),
        Content::Binary(_) => tr("kind.binary").into(),
        Content::Image(_) => tr("kind.image").into(),
        Content::Web(_) => tr("kind.web").into(),
        Content::Diffs(_) => tr("cmd.all_diffs").into(),
    }
}

/// `(read_only, rules name, conflicts left, review done/total)` for the open-tabs overview.
type TabOverviewMeta = (bool, Option<String>, Option<usize>, Option<(usize, usize)>);

/// Compact status chips for the open-tabs overview (searchable, no live buffers).
fn tab_overview_status(
    read_only: bool,
    rules: Option<&str>,
    conflicts: Option<usize>,
    review: Option<(usize, usize)>,
) -> String {
    let mut bits = Vec::new();
    if read_only {
        bits.push(tr("label.read_only").to_string());
    }
    if let Some(name) = rules.filter(|n| !n.is_empty()) {
        bits.push(name.to_string());
    }
    if let Some(n) = conflicts {
        bits.push(if n == 1 {
            trf("merge.conflicts_left_one", &[("n", "1".into())])
        } else {
            trf("merge.conflicts_left", &[("n", n.to_string())])
        });
    }
    if let Some((done, total)) = review {
        bits.push(trf(
            "workspace.reviewed_of",
            &[("done", done.to_string()), ("total", total.to_string())],
        ));
    }
    bits.join(" · ")
}

fn tab_text_width(ui: &egui::Ui, text: &str, font: &FontId) -> f32 {
    ui.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    })
}

fn name_tab_search(ui: &egui::Ui, search: &egui::Response, query: &str) {
    search.widget_info(|| {
        let mut info = egui::WidgetInfo::text_edit(ui.is_enabled(), query, query, tr("tab.search"));
        info.label = Some(tr("tab.search").to_owned());
        info
    });
}

fn clear_open_tabs_search(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove::<String>(egui::Id::unique("open_tabs_query"));
        d.remove::<usize>(egui::Id::unique("open_tabs_cursor"));
        d.remove::<bool>(egui::Id::unique("open_tabs_search_armed"));
        d.remove::<bool>(egui::Id::unique("closed_tabs_expanded"));
    });
}

struct CursorMove {
    cursor: usize,
    enter: bool,
    moved: bool,
}

/// Up and Down move `cursor`; Enter activates it. Arrow keys are taken only
/// while the search field has focus. Enter is also accepted when the field
/// just lost focus on Enter (TextEdit consumes that key first).
fn tab_search_keys(
    ui: &mut egui::Ui,
    search: &egui::Response,
    cursor: usize,
    len: usize,
) -> CursorMove {
    let enter_blur = search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if len == 0 || (!search.has_focus() && !enter_blur) {
        return CursorMove {
            cursor,
            enter: false,
            moved: false,
        };
    }
    let down = search.has_focus()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown));
    let up =
        search.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp));
    let enter = enter_blur
        || (search.has_focus()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)));
    let cursor = if down {
        (cursor + 1).min(len - 1)
    } else if up {
        cursor.saturating_sub(1)
    } else {
        cursor
    };
    CursorMove {
        cursor,
        enter,
        moved: down || up,
    }
}

fn switcher_anchor_id() -> egui::Id {
    egui::Id::unique("switcher_anchor")
}

/// Where the tab search menu hangs from: the Switch tab button last drawn.
fn note_switcher_anchor(ui: &egui::Ui, rect: egui::Rect) {
    ui.data_mut(|d| d.insert_temp(switcher_anchor_id(), rect));
}

fn switcher_anchor_rect(ctx: &egui::Context) -> Option<egui::Rect> {
    ctx.data(|d| d.get_temp(switcher_anchor_id()))
}

/// "20 seconds ago" for a tab shown or closed at `at`, frozen at `now` (menu open time).
fn tab_age_label(at: std::time::Instant, now: std::time::Instant) -> String {
    let secs = now.saturating_duration_since(at).as_secs();
    if secs < 5 {
        return tr("tab.just_now").to_string();
    }
    if secs < 60 {
        return trf("tab.ago_seconds", &[("n", secs.to_string())]);
    }
    if secs < 3600 {
        let n = (secs / 60).max(1);
        return trf("tab.ago_minutes", &[("n", n.to_string())]);
    }
    let n = (secs / 3600).max(1);
    trf("tab.ago_hours", &[("n", n.to_string())])
}

/// The last folder of `path`, or the path itself when it has no parent.
fn menu_parent(path: &str) -> String {
    let path = Path::new(path);
    match path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        Some(dir) => dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| dir.display().to_string()),
        None => path.display().to_string(),
    }
}

/// Folder (or kind) shown under a tab's name in the search menu.
fn tab_menu_place(face: &TabFace) -> String {
    if let Some(rest) = face.row_label.strip_prefix(face.name.as_str()) {
        let rest = rest.trim_start_matches([' ', '·']);
        if !rest.is_empty() {
            return rest.to_string();
        }
    }
    if face.paths.is_empty() {
        return face.kind.clone();
    }
    let parents: Vec<String> = face.paths.iter().map(|path| menu_parent(path)).collect();
    if parents.iter().all(|parent| parent == &parents[0]) {
        parents[0].clone()
    } else {
        parents.join(" ↔ ")
    }
}

fn tab_menu_subtitle(place: &str, status: &str, age: &str) -> String {
    let mut bits = Vec::new();
    if !place.is_empty() {
        bits.push(place);
    }
    if !status.is_empty() {
        bits.push(status);
    }
    if !age.is_empty() {
        bits.push(age);
    }
    bits.join(" · ")
}

fn paint_disclosure(
    painter: &egui::Painter,
    center: egui::Pos2,
    expanded: bool,
    color: egui::Color32,
) {
    let stroke = Stroke::new(1.5, color);
    let s = 3.5;
    if expanded {
        painter.line_segment(
            [center + vec2(-s, -1.5), center + vec2(0.0, s - 1.5)],
            stroke,
        );
        painter.line_segment(
            [center + vec2(s, -1.5), center + vec2(0.0, s - 1.5)],
            stroke,
        );
    } else {
        painter.line_segment(
            [center + vec2(-1.5, -s), center + vec2(s - 1.5, 0.0)],
            stroke,
        );
        painter.line_segment(
            [center + vec2(-1.5, s), center + vec2(s - 1.5, 0.0)],
            stroke,
        );
    }
}

fn paint_shortcut_badge(ui: &egui::Ui, rect: egui::Rect, text: &str) {
    let p = pal(ui);
    let badge = rect.shrink2(vec2(0.0, 2.0));
    ui.painter()
        .rect_filled(badge, theme::radius::SM, p.control);
    let font = FontId::proportional(theme::size::caption());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, p.text_dim);
    ui.painter().galley(
        egui::pos2(
            badge.center().x - galley.size().x / 2.0,
            badge.center().y - galley.size().y / 2.0,
        ),
        galley,
        p.text_dim,
    );
    // The badge is not a control; the search field beside it is.
}

/// What a row of the tab search menu was asked to do.
struct MenuRowHit {
    activate: bool,
    pin: bool,
    close: bool,
}

struct MenuRow<'a> {
    salt: &'a str,
    id: u64,
    icon: Icon,
    title: &'a str,
    subtitle: &'a str,
    accessible: &'a str,
    tooltip: &'a str,
    pinned: bool,
    modified: bool,
    selected: bool,
    keyed: bool,
    pin: bool,
    close: bool,
    scroll: bool,
}

/// One comparison in the tab search menu: icon tile, name, detail, close.
fn switch_menu_row(ui: &mut egui::Ui, row: &MenuRow<'_>) -> MenuRowHit {
    let p = pal(ui);
    // Compact two-line row: title + caption, close to Chrome's tab search density.
    let row_h = 42.0 + theme::grow() * 0.6;
    let row_width = ui.available_width();
    let (slot, _) = ui.allocate_exact_size(vec2(row_width, row_h), Sense::hover());
    let pill = slot.shrink2(vec2(2.0, 1.0));
    let action_w = theme::icon_px(18.0);
    let mut right = pill.right() - 4.0;
    let close_rect = if row.close {
        right -= action_w;
        let rect = egui::Rect::from_center_size(
            egui::pos2(right + action_w / 2.0, pill.center().y),
            egui::Vec2::splat(action_w),
        );
        right -= 2.0;
        Some(rect)
    } else {
        None
    };
    let pin_rect = if row.pin {
        right -= action_w;
        let rect = egui::Rect::from_center_size(
            egui::pos2(right + action_w / 2.0, pill.center().y),
            egui::Vec2::splat(action_w),
        );
        right -= 2.0;
        Some(rect)
    } else {
        None
    };
    let body =
        egui::Rect::from_min_max(pill.min, egui::pos2(right.max(pill.left()), pill.bottom()));
    let button = ui.interact(body, egui::Id::unique((row.salt, row.id)), Sense::click());
    let mut pin_resp = pin_rect.map(|rect| {
        ui.interact(
            rect,
            egui::Id::unique((row.salt, "pin", row.id)),
            Sense::click(),
        )
    });
    let mut close_resp = close_rect.map(|rect| {
        ui.interact(
            rect,
            egui::Id::unique((row.salt, "close", row.id)),
            if row.pinned {
                Sense::hover()
            } else {
                Sense::click()
            },
        )
    });
    let hovered = button.hovered()
        || pin_resp.as_ref().is_some_and(|r| r.hovered())
        || close_resp.as_ref().is_some_and(|r| r.hovered());
    paint_tab_surface(
        ui.painter(),
        pill,
        &p,
        TabSurface {
            document: false,
            active: row.selected,
            hovered,
            keyed: row.keyed,
            dragged: false,
            attached: false,
        },
    );
    button.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, row.selected, row.accessible)
    });
    if let Some(resp) = &mut pin_resp {
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                if row.pinned {
                    tr("tab.unpin")
                } else {
                    tr("tab.pin")
                },
            )
        });
    }
    if let Some(resp) = &mut close_resp {
        resp.widget_info(|| {
            if row.pinned {
                egui::WidgetInfo::labeled(
                    egui::Role::Label,
                    true,
                    format!("{} — {}", tr("tab.pinned_tip"), row.accessible),
                )
            } else {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    true,
                    format!("{} — {}", tr(Cmd::CloseTab.label()), row.accessible),
                )
            }
        });
    }
    let tile_s = 24.0 + theme::grow() * 0.25;
    let tile = egui::Rect::from_center_size(
        egui::pos2(pill.left() + 8.0 + tile_s / 2.0, pill.center().y),
        egui::Vec2::splat(tile_s),
    );
    let tile_fill = if row.selected {
        p.item_selected
    } else if hovered || row.keyed {
        p.background
    } else {
        p.control
    };
    ui.painter().rect_filled(tile, theme::radius::SM, tile_fill);
    let icon_px = theme::icon_px(14.0);
    crate::ui::icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(tile.center(), egui::Vec2::splat(icon_px)),
        row.icon,
        if row.selected { p.accent } else { p.text },
    );
    if row.modified {
        ui.painter().circle_filled(
            egui::pos2(tile.right() - 1.0, tile.bottom() - 1.0),
            2.5,
            p.accent,
        );
    }
    let text_left = tile.right() + 8.0;
    let text_w = (right - 4.0 - text_left).max(8.0);
    // Title at body-adjacent dense size; subtitle one step smaller (caption).
    let title_font = if row.selected || row.keyed {
        theme::semibold(theme::size::dense())
    } else {
        FontId::proportional(theme::size::dense())
    };
    let sub_font = FontId::proportional(theme::size::caption());
    let title = fit_tab_text(ui, row.title, &title_font, text_w);
    let subtitle = fit_tab_text(ui, row.subtitle, &sub_font, text_w);
    let title_galley = egui::WidgetText::from(egui::RichText::new(title).font(title_font))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            text_w,
            egui::TextStyle::Body,
        );
    let sub_galley = egui::WidgetText::from(
        egui::RichText::new(subtitle)
            .font(sub_font)
            .color(p.text_dim),
    )
    .into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        text_w,
        egui::TextStyle::Body,
    );
    let title_h = title_galley.size().y;
    let gap = 2.0;
    let block = title_h + gap + sub_galley.size().y;
    let y = pill.center().y - block / 2.0;
    ui.painter()
        .galley(egui::pos2(text_left, y), title_galley, p.text);
    ui.painter().galley(
        egui::pos2(text_left, y + title_h + gap),
        sub_galley,
        p.text_dim,
    );
    if let Some(resp) = &pin_resp {
        let rect = pin_rect.unwrap();
        let hot = resp.hovered()
            || resp.has_focus()
            || row.pinned
            || hovered
            || row.keyed
            || row.selected;
        if hot {
            if resp.hovered() || resp.has_focus() {
                ui.painter()
                    .circle_filled(rect.center(), action_w * 0.46, p.control_pressed);
            }
            crate::ui::icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(
                    rect.center(),
                    egui::Vec2::splat(theme::icon_px(12.0)),
                ),
                Icon::Pin,
                if row.pinned { p.accent } else { p.text_dim },
            );
        }
        let pin_label = if row.pinned {
            tr("tab.unpin")
        } else {
            tr("tab.pin")
        };
        let _ = resp.clone().on_hover_text(if row.pinned {
            format!("{} — {}", tr("tab.pinned_tip"), pin_label)
        } else {
            pin_label.to_string()
        });
        widgets::focus_ring(ui, resp, rect, theme::radius::LG);
    }
    if let Some(resp) = &close_resp {
        if !row.pinned {
            let rect = close_rect.unwrap();
            if resp.hovered() || resp.has_focus() {
                ui.painter()
                    .circle_filled(rect.center(), action_w * 0.46, p.control_pressed);
            }
            crate::ui::icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(
                    rect.center(),
                    egui::Vec2::splat(theme::icon_px(11.0)),
                ),
                Icon::Close,
                if resp.hovered() { p.text } else { p.text_dim },
            );
            let _ = resp.clone().on_hover_text(Cmd::CloseTab.tip());
            widgets::focus_ring(ui, resp, rect, theme::radius::LG);
        }
    }
    widgets::focus_ring(ui, &button, body, theme::radius::LG);
    if button.gained_focus() || row.scroll {
        button.scroll_to_me(None);
    }
    let _ = button.clone().on_hover_text(row.tooltip);
    MenuRowHit {
        activate: button.clicked(),
        pin: pin_resp.as_ref().is_some_and(|r| r.clicked()),
        close: close_resp.as_ref().is_some_and(|r| r.clicked()) && !row.pinned,
    }
}

fn closed_tabs_header(ui: &mut egui::Ui, expanded: bool) -> egui::Response {
    let width = ui.available_width();
    let height = 28.0 + theme::grow() * 0.2;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let resp = ui.interact(rect, egui::Id::unique("closed_tabs_header"), Sense::click());
    let p = pal(ui);
    let pill = rect.shrink2(vec2(2.0, 1.0));
    if resp.hovered() || resp.has_focus() {
        ui.painter()
            .rect_filled(pill, theme::radius::MD, p.control_hover);
    }
    let font = FontId::proportional(theme::size::caption());
    let galley =
        ui.painter()
            .layout_no_wrap(tr("tab.recently_closed").to_owned(), font, p.text_dim);
    ui.painter().galley(
        egui::pos2(pill.left() + 8.0, pill.center().y - galley.size().y / 2.0),
        galley,
        p.text_dim,
    );
    paint_disclosure(
        ui.painter(),
        egui::pos2(pill.right() - 14.0, pill.center().y),
        expanded,
        p.text_dim,
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, tr("tab.recently_closed"))
    });
    widgets::focus_ring(ui, &resp, pill, theme::radius::MD);
    resp
}

/// Read-only flags to restore when a closed comparison is opened again.
fn tab_read_only_flags(tab: &Tab) -> Vec<bool> {
    match &tab.content {
        Content::Folder(v) => v.read_only.clone(),
        Content::Text(v) => v.panes.iter().map(|p| p.doc.read_only).collect(),
        Content::Binary(v) => v.read_only.clone(),
        Content::Image(v) => v.read_only.clone(),
        Content::Web(v) => vec![true; v.urls.len()],
        Content::Diffs(_) | Content::RemoteFolder(_) => Vec::new(),
    }
}

/// The mergetool result path, when this tab writes somewhere other than the file it opened.
fn merge_output_path(tab: &Tab) -> Option<PathBuf> {
    let result = match tab.content.view() {
        Content::Text(v) if v.merge_output && v.panes.len() == 3 => v.panes[1].doc.path.clone(),
        Content::Binary(v) if v.merge_output => {
            v.paths.get(1).cloned().or_else(|| v.paths.last().cloned())
        }
        Content::Image(v) if v.merge_output => {
            v.paths.get(1).cloned().or_else(|| v.paths.last().cloned())
        }
        _ => None,
    }?;
    let opened = tab.source.get(if tab.source.len() == 3 {
        1
    } else {
        tab.source.len().saturating_sub(1)
    })?;
    (result.as_path() != opened.as_path()).then_some(result)
}

/// Paths or a recent-comparison identity that can be opened after `tab` closes.
fn reopen_key(tab: &Tab, staged: impl Fn(&Path) -> bool) -> Option<Vec<String>> {
    if let Some(recent) = &tab.recent {
        if !recent.is_empty() {
            return Some(recent.clone());
        }
    }
    let paths = if merge_output_path(tab).is_some() && (2..=3).contains(&tab.source.len()) {
        tab.source.clone()
    } else {
        tab.paths()
    };
    if !(2..=3).contains(&paths.len()) {
        return None;
    }
    let temps = tab.shown_temps();
    if paths.iter().any(|path| {
        !path.exists() || temps.iter().any(|temp| path.starts_with(temp.path())) || staged(path)
    }) {
        return None;
    }
    Some(
        paths
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
    )
}

fn show_tab_menu(
    ui: &mut egui::Ui,
    face: &TabFace,
    pins: &[bool],
    recovery_on: bool,
    keep_for_recovery: bool,
    outcome: &mut TabOutcome,
) {
    let (index, paths, pinned) = (face.index, &face.paths, face.pinned);
    let closes = BulkCloses::of(pins, index);
    widgets::menu_setup(ui);
    let mut item = |ui: &mut egui::Ui, label: &str, enabled: bool, c: Cmd| {
        let keys = match c {
            Cmd::CloseTabAt(_) => Cmd::CloseTab.shown_key(),
            c => c.shown_key(),
        };
        if widgets::menu_item(ui, enabled, label, &keys).clicked() {
            outcome.tab_cmd = Some(c);
            ui.close();
        }
    };
    item(ui, tr("menu.close_tab"), true, Cmd::CloseTabAt(index));
    item(
        ui,
        tr("tab.close_others"),
        closes.others,
        Cmd::CloseOtherTabs(index),
    );
    item(
        ui,
        tr("tab.close_right"),
        closes.right,
        Cmd::CloseTabsToRight(index),
    );
    item(ui, tr("tab.close_all"), closes.all, Cmd::CloseAllTabs);
    ui.separator();
    let pin = if pinned {
        tr("tab.unpin")
    } else {
        tr("tab.pin")
    };
    if ui.button(pin).clicked() {
        outcome.pin_toggle = Some(index);
        ui.close();
    }
    if recovery_on {
        ui.separator();
        let mut keep = keep_for_recovery;
        if widgets::checkbox(ui, &mut keep, tr("tab.keep_for_recovery"))
            .on_hover_text(tr("tab.keep_for_recovery_tip"))
            .changed()
        {
            outcome.recovery_toggle = Some(index);
            ui.close();
        }
    }
    if !paths.is_empty() {
        ui.separator();
        if ui.button(tr("cmd.copy_path")).clicked() {
            ui.ctx().copy_text(paths.join("\n"));
            ui.close();
        }
    }
}

/// Document strip versus a selection list (sidebar or switcher).
struct TabSurface {
    /// Horizontal document tab. The current one uses the content surface.
    document: bool,
    active: bool,
    hovered: bool,
    /// Keyboard cursor in a list, drawn only while that list’s search has focus.
    keyed: bool,
    dragged: bool,
    /// Current horizontal tab, flush with the comparison. Bottom corners stay square.
    attached: bool,
}

/// The close control and the unsaved dot are different marks.
///
/// The close control shows on the current tab and whenever the tab is under the
/// pointer or the keyboard. The dot shows whenever the comparison is unsaved,
/// beside the close control, and is not itself a button.
fn tab_end_slot(active: bool, modified: bool, pointed: bool, keyed: bool) -> (bool, bool) {
    (pointed || keyed || active, modified)
}

/// Which of a tab menu's closes of several tabs would close any: pinned tabs stay open.
struct BulkCloses {
    others: bool,
    right: bool,
    all: bool,
}

impl BulkCloses {
    /// For the menu of tab `index`, with `pins` telling which tabs are pinned.
    fn of(pins: &[bool], index: usize) -> BulkCloses {
        let open = |j: &usize| !pins[*j];
        BulkCloses {
            others: (0..pins.len()).filter(|&j| j != index).any(|j| open(&j)),
            right: (index + 1..pins.len()).any(|j| open(&j)),
            all: (0..pins.len()).any(|j| open(&j)),
        }
    }
}

/// What the end of a tab is to a screen reader: its close button, or, on a pinned tab, the pin
/// that takes its place and why it does not close.
fn tab_end_info(face: &TabFace) -> egui::WidgetInfo {
    if face.pinned {
        egui::WidgetInfo::labeled(
            egui::Role::Label,
            true,
            format!("{} — {}", tr("tab.pinned_tip"), face.accessible),
        )
    } else {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            format!("{} — {}", tr(Cmd::CloseTab.label()), face.accessible),
        )
    }
}

/// The pin of a pinned tab, where its close control would be.
fn paint_tab_pin(painter: &egui::Painter, slot: egui::Rect, p: &theme::Palette) {
    crate::ui::icons::paint(
        painter,
        egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(theme::icon_px(12.0))),
        Icon::Pin,
        p.text_dim,
    );
}

/// Selected, hovered, or keyboard-current surface for a tab, sidebar row, or switcher row.
fn paint_tab_surface(painter: &egui::Painter, rect: egui::Rect, p: &theme::Palette, s: TabSurface) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let radius = theme::radius::LG;
    let corners = if s.attached {
        egui::CornerRadius {
            nw: radius,
            ne: radius,
            sw: 0,
            se: 0,
        }
    } else {
        egui::CornerRadius::same(radius)
    };
    if s.active && s.document {
        painter.rect_filled(rect, corners, p.background);
        let stroke = if theme::look().high_contrast {
            Stroke::new(1.5, p.accent)
        } else {
            Stroke::new(1.0, p.border)
        };
        painter.rect_stroke(rect, corners, stroke, egui::StrokeKind::Inside);
        if s.attached {
            // The accent line painted with the row is this tab's bottom edge.
            painter.hline(
                rect.left()..=rect.right(),
                rect.bottom() - stroke.width * 0.5,
                Stroke::new(stroke.width + 1.0, p.background),
            );
        }
    } else if s.dragged {
        painter.rect_filled(rect, radius, p.background);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, p.accent),
            egui::StrokeKind::Inside,
        );
    } else if s.active {
        // Same document surface as the strip tab. A left accent edge stands in
        // for the underline under a horizontal tab.
        painter.rect_filled(rect, radius, p.background);
        let stroke = if theme::look().high_contrast {
            Stroke::new(1.5, p.accent)
        } else {
            Stroke::new(1.0, p.border)
        };
        painter.rect_stroke(rect, radius, stroke, egui::StrokeKind::Inside);
        painter.vline(
            rect.left() + stroke.width,
            rect.top() + 3.0..=rect.bottom() - 3.0,
            Stroke::new(2.0, p.accent),
        );
    } else if s.hovered {
        painter.rect_filled(rect, radius, p.control_hover);
    }
    if s.keyed && !s.active {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, p.accent),
            egui::StrokeKind::Inside,
        );
    }
}

/// Widest title pixels kept as a shrink floor for one tab name.
///
/// Comparisons keep room for a short form of both sides; single files keep a
/// short basename. Using each face's own name avoids forcing every tab to the
/// width of a two-sided sample.
fn tab_face_title_floor(ui: &egui::Ui, name: &str, font: &FontId) -> f32 {
    // Comparison sample keeps both sides distinct without forcing every tab as
    // wide as a long preferred name; single files keep a short basename.
    let sample = if name.contains(" ↔ ") {
        "soft….rs ↔ soft….rs"
    } else {
        "soft….bin"
    };
    let budget = tab_text_width(ui, sample, font);
    let fitted = fit_tab_text(ui, name, font, budget);
    tab_text_width(ui, &fitted, font).min(budget)
}

/// Chrome-style tab pull-down hit target. `slot_w` is the leading reservation.
fn switch_tabs_button(ui: &mut egui::Ui, slot_w: f32, height: f32) -> (egui::Response, egui::Rect) {
    let (rect, resp) = ui.allocate_exact_size(vec2(slot_w, height), Sense::click());
    let label = widgets::with_key(tr("tab.switcher"), Cmd::SwitchTabs.key());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.clone()));
    // Ring the full hit target (not only the painted pill) so keyboard focus is visible.
    widgets::focus_ring(ui, &resp, rect, theme::radius::MD);
    (resp, rect)
}

/// Square chip for the pull-down, centered in the tab-bar slot (Chrome Search tabs).
fn switcher_pill_rect(slot: egui::Rect) -> egui::Rect {
    let side = 26.0_f32
        .min(slot.height() - 4.0)
        .min(slot.width() - 2.0)
        .max(18.0);
    egui::Rect::from_center_size(slot.center(), vec2(side, side))
}

/// Soft fade on a clipped edge so overflow is readable without a scrollbar track.
/// Bands tile exactly inside `rect` (no ceil bleed past the fade box).
fn paint_overflow_fade(
    painter: &egui::Painter,
    rect: egui::Rect,
    color: egui::Color32,
    horizontal: bool,
    at_start: bool,
) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let steps = 8;
    let span = if horizontal {
        rect.width()
    } else {
        rect.height()
    };
    for i in 0..steps {
        let t = i as f32 / steps as f32;
        let alpha = ((1.0 - t) * 220.0) as u8;
        let fill = egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha);
        let start = span * i as f32 / steps as f32;
        let end = span * (i + 1) as f32 / steps as f32;
        let band = if horizontal {
            let (x0, x1) = if at_start {
                (rect.left() + start, rect.left() + end)
            } else {
                (rect.right() - end, rect.right() - start)
            };
            egui::Rect::from_min_max(egui::pos2(x0, rect.top()), egui::pos2(x1, rect.bottom()))
        } else {
            let (y0, y1) = if at_start {
                (rect.top() + start, rect.top() + end)
            } else {
                (rect.bottom() - end, rect.bottom() - start)
            };
            egui::Rect::from_min_max(egui::pos2(rect.left(), y0), egui::pos2(rect.right(), y1))
        };
        painter.rect_filled(band, 0.0, fill);
    }
}

/// Draws the Switch Tab control: Chrome-style rounded square with a downward caret.
/// Always filled like Chrome; accent when the current tab is off-strip is a cue only.
fn paint_switch_tabs_chip(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    resp: &egui::Response,
    hidden: usize,
    active_off: bool,
) {
    if ui.is_rect_visible(rect) {
        let p = pal(ui);
        let pill = switcher_pill_rect(rect);
        let hot = resp.hovered() || resp.has_focus();
        let fill = if active_off {
            if hot {
                p.control_hover
            } else {
                p.item_selected
            }
        } else if hot {
            p.control_hover
        } else {
            p.control
        };
        ui.painter().rect_filled(pill, theme::radius::MD, fill);
        let mark = if active_off {
            p.accent
        } else if hot {
            p.text
        } else {
            p.text_dim
        };
        crate::ui::icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(pill.center(), egui::Vec2::splat(theme::icon_px(14.0))),
            Icon::ChevronDown,
            mark,
        );
    }
    let mut tip = tr("tab.switcher_tip").to_string();
    if hidden > 0 {
        tip = format!(
            "{tip}\n{}",
            trf("tab.overflow_tip", &[("n", hidden.to_string())])
        );
    }
    tip = widgets::with_key(&tip, Cmd::SwitchTabs.key());
    if active_off {
        // Status only — click still opens the switcher.
        tip = format!("{tip}\n{}", tr("tab.active_off_strip"));
    }
    resp.clone().on_hover_text(tip);
}

/// Thinnest visible stub (px) that still gets a "…" edge mark. Wider slices stay
/// a normal clipped tab so the mark does not steal close/label hits. Matches the
/// close-visibility floor so mid stubs stay explorable until × can appear.
const TAB_EDGE_STUB_MAX: f32 = 48.0;
/// Fade band width when the active tab is fully off-strip with no thin stub.
const TAB_EDGE_JUMP_FADE: f32 = 22.0;
/// Hide the close control when less than this much of the tab is on screen.
const TAB_CLOSE_MIN_VISIBLE: f32 = 48.0;

/// Clip a thin-stub footprint to `slot` (never wider than [`TAB_EDGE_STUB_MAX`]).
fn tab_edge_stub_rect(slot: egui::Rect, stub_w: f32, at_start: bool) -> Option<egui::Rect> {
    let stub_w = stub_w.clamp(0.0, slot.width()).min(TAB_EDGE_STUB_MAX);
    if stub_w < 0.5 {
        return None;
    }
    Some(if at_start {
        egui::Rect::from_min_size(slot.min, vec2(stub_w, slot.height()))
    } else {
        egui::Rect::from_min_max(egui::pos2(slot.right() - stub_w, slot.top()), slot.max)
    })
}

/// Chip rect for a thin-stub "…" mark, if the stub is wide enough to host it.
fn tab_edge_ellipsis_chip(
    ui: &egui::Ui,
    slot: egui::Rect,
    stub_w: f32,
    at_start: bool,
) -> Option<egui::Rect> {
    let stub_rect = tab_edge_stub_rect(slot, stub_w, at_start)?;
    let stub_w = stub_rect.width();
    let font = FontId::proportional(theme::size::caption());
    let galley = ui
        .painter()
        .layout_no_wrap("…".to_owned(), font, egui::Color32::PLACEHOLDER);
    let pad_x = ((stub_w - galley.size().x) * 0.5).clamp(1.0, 4.0);
    let size = vec2(
        (galley.size().x + 2.0 * pad_x).min(stub_w),
        galley.size().y + 8.0,
    );
    let rect = egui::Rect::from_center_size(stub_rect.center(), size).intersect(stub_rect);
    (rect.width() >= 1.0 && rect.height() >= 1.0).then_some(rect)
}

/// A "…" mark clipped to a thin stub, with a soft fade behind it. Click pages,
/// or jumps to the active tab when that tab is clipped in this direction.
fn paint_tab_edge_ellipsis(
    ui: &mut egui::Ui,
    slot: egui::Rect,
    stub_w: f32,
    at_start: bool,
    jump: bool,
    jump_tip: &str,
    page_tip: &str,
) -> bool {
    let tip = if jump { jump_tip } else { page_tip };
    let p = pal(ui);
    let Some(stub_rect) = tab_edge_stub_rect(slot, stub_w, at_start) else {
        return false;
    };
    let Some(rect) = tab_edge_ellipsis_chip(ui, slot, stub_w, at_start) else {
        return false;
    };
    paint_overflow_fade(ui.painter(), stub_rect, p.bar_background, true, at_start);
    let font = FontId::proportional(theme::size::caption());
    let id = egui::Id::unique(if at_start {
        "tab_edge_ellipsis_left"
    } else {
        "tab_edge_ellipsis_right"
    });
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip);
    widgets::focus_ring(ui, &resp, rect, theme::radius::MD);
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, theme::radius::MD, p.bar_background);
        let galley = ui
            .painter()
            .layout_no_wrap("…".to_owned(), font, p.text_dim);
        let text_pos = egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(text_pos, galley, p.text_dim);
    }
    // Distinct from *Scroll tabs left/right* so a11y and layout tests do not treat
    // the … chip as a second scroll control overlapping the stub.
    let a11y = if jump {
        tip
    } else if at_start {
        tr("tab.more_left")
    } else {
        tr("tab.more_right")
    };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, a11y));
    edge_overlay_clicked(ui, id, &resp, rect, None)
}

/// Soft edge fade that jumps to the active tab when it sits fully off that side.
/// `exclude` keeps a neighbor *…* chip as the page control when both are shown.
fn paint_tab_active_off_fade(
    ui: &mut egui::Ui,
    slot: egui::Rect,
    at_start: bool,
    tip: &str,
    exclude: Option<egui::Rect>,
) -> bool {
    let p = pal(ui);
    let fade_w = TAB_EDGE_JUMP_FADE.min(slot.width());
    if fade_w < 1.0 {
        return false;
    }
    let band = if at_start {
        egui::Rect::from_min_size(slot.min, vec2(fade_w, slot.height()))
    } else {
        egui::Rect::from_min_max(egui::pos2(slot.right() - fade_w, slot.top()), slot.max)
    };
    paint_overflow_fade(ui.painter(), band, p.bar_background, true, at_start);
    // A thin accent on the outer edge makes the jump target easier to spot
    // without a floating name pill.
    let edge = if at_start {
        egui::Rect::from_min_size(band.min, vec2(2.0, band.height()))
    } else {
        egui::Rect::from_min_max(egui::pos2(band.right() - 2.0, band.top()), band.max)
    };
    ui.painter()
        .rect_filled(edge, 0.0, p.accent.gamma_multiply(0.55));
    let id = egui::Id::unique(if at_start {
        "tab_edge_jump_left"
    } else {
        "tab_edge_jump_right"
    });
    let resp = ui
        .interact(band, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip);
    widgets::focus_ring(ui, &resp, band, theme::radius::SM);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    edge_overlay_clicked(ui, id, &resp, band, exclude)
}

/// Click detection for edge marks that sit above clipped tab faces. A normal
/// `Response::clicked` can miss when the scroll-layer tab also senses the press;
/// arm on press-while-hovered and fire when the button comes up still over the mark.
fn edge_overlay_clicked(
    ui: &mut egui::Ui,
    id: egui::Id,
    resp: &egui::Response,
    hit: egui::Rect,
    exclude: Option<egui::Rect>,
) -> bool {
    let in_hit =
        |pos: egui::Pos2| hit.contains(pos) && exclude.is_none_or(|skip| !skip.contains(pos));
    if resp.clicked() {
        let pos = ui.input(|i| i.pointer.interact_pos());
        if pos.is_none_or(|p| exclude.is_none_or(|skip| !skip.contains(p))) {
            mark_tab_edge_click(ui);
            return true;
        }
        // Click landed on the excluded *…* chip — let that control handle it.
        return false;
    }
    let armed_id = id.with("edge_arm");
    let (pressed, down, pos) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
        )
    });
    let over = pos.is_some_and(in_hit) || (resp.hovered() && exclude.is_none());
    let mut armed = ui.data(|d| d.get_temp::<bool>(armed_id)).unwrap_or(false);
    if over && pressed {
        armed = true;
        ui.data_mut(|d| d.insert_temp(armed_id, true));
    }
    if armed && !down {
        ui.data_mut(|d| d.remove_temp::<bool>(armed_id));
        if over {
            mark_tab_edge_click(ui);
            return true;
        }
        return false;
    }
    if !down {
        ui.data_mut(|d| d.remove_temp::<bool>(armed_id));
    }
    false
}

fn tab_edge_click_id() -> egui::Id {
    egui::Id::unique("tab_edge_click_consumed")
}

fn mark_tab_edge_click(ui: &mut egui::Ui) {
    ui.data_mut(|d| d.insert_temp(tab_edge_click_id(), true));
}

fn take_tab_edge_click(ui: &mut egui::Ui) -> bool {
    ui.data_mut(|d| d.remove_temp::<bool>(tab_edge_click_id()))
        .unwrap_or(false)
}

/// Accent hairline on a vertical overflow fade when the active tab is off that end.
fn paint_list_jump_accent(ui: &egui::Ui, band: egui::Rect, at_start: bool) {
    let p = pal(ui);
    let edge = if at_start {
        egui::Rect::from_min_size(band.min, vec2(band.width(), 2.0))
    } else {
        egui::Rect::from_min_max(egui::pos2(band.left(), band.bottom() - 2.0), band.max)
    };
    ui.painter()
        .rect_filled(edge, 0.0, p.accent.gamma_multiply(0.55));
}

const TAB_RESIZE_DEBOUNCE_SECS: f64 = 0.12;

/// True once when `size` has stayed within 1px for [`TAB_RESIZE_DEBOUNCE_SECS`].
/// The first observation only records size (no fire). Activate/jump paths that
/// call `invalidate_tab_reveal` directly are unaffected.
fn tab_size_stable_debounced(ui: &mut egui::Ui, id: egui::Id, size: f32) -> bool {
    let now = ui.input(|i| i.time);
    let prev: Option<(f32, f64)> = ui.data(|d| d.get_temp(id));
    let done_id = id.with("debounced");
    match prev {
        None => {
            ui.data_mut(|d| d.insert_temp(id, (size, now)));
            false
        }
        Some((prev_size, _since)) if (prev_size - size).abs() > 1.0 => {
            ui.data_mut(|d| {
                d.insert_temp(id, (size, now));
                d.remove_temp::<f32>(done_id);
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    TAB_RESIZE_DEBOUNCE_SECS,
                ));
            false
        }
        Some((prev_size, since)) => {
            let wait = TAB_RESIZE_DEBOUNCE_SECS - (now - since);
            if wait > 0.001 {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(wait));
                return false;
            }
            let fired: Option<f32> = ui.data(|d| d.get_temp(done_id));
            if fired.is_some_and(|s| (s - prev_size).abs() <= 1.0) {
                return false;
            }
            ui.data_mut(|d| d.insert_temp(done_id, prev_size));
            true
        }
    }
}

/// Uniform Switch tab slot: pull-down caret width (no hidden-count label).
fn switcher_slot_width(_ui: &egui::Ui, _hidden: usize) -> f32 {
    30.0
}

/// Trail reservation for the Switch tab button: fixed icon slot so the strip
/// does not jump when tabs scroll off-screen.
fn switcher_trail_slot_width(ui: &egui::Ui, hidden: usize, _n_tabs: usize) -> f32 {
    switcher_slot_width(ui, hidden)
}

/// Remember the last programmatic scroll target we applied (page / snap / reveal).
fn clear_scroll_target(ui: &mut egui::Ui, id: egui::Id) {
    ui.data_mut(|d| d.remove_temp::<f32>(id));
}

/// Fade band that pages the strip/list, or jumps to the active tab when it is clipped.
fn overflow_fade_hit(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    id: egui::Id,
    jump: bool,
    jump_tip: &str,
    page_tip: &str,
) -> bool {
    let tip = if jump { jump_tip } else { page_tip };
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip);
    widgets::focus_ring(ui, &resp, rect, theme::radius::SM);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.clicked()
}

/// Size of [`tab_layout_preview`]: matched to the radio row so the choice stays one baseline.
const TAB_LAYOUT_PREVIEW: egui::Vec2 = vec2(44.0, 22.0);

/// A small picture of a horizontal strip or a left-hand list.
fn tab_layout_preview(ui: &mut egui::Ui, vertical: bool) {
    let (rect, _) = ui.allocate_exact_size(TAB_LAYOUT_PREVIEW, Sense::hover());
    let p = pal(ui);
    ui.painter()
        .rect_filled(rect, theme::radius::SM, p.bar_background);
    ui.painter().rect_stroke(
        rect,
        theme::radius::SM,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    let painter = ui.painter();
    if vertical {
        let current = egui::Rect::from_min_max(
            rect.min + vec2(3.0, 3.0),
            egui::pos2(rect.left() + 17.0, rect.top() + 10.0),
        );
        let rest = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 3.0, rect.top() + 12.0),
            egui::pos2(rect.left() + 17.0, rect.bottom() - 3.0),
        );
        painter.rect_filled(current, theme::radius::XS, p.background);
        painter.vline(
            current.left() + 1.0,
            current.top() + 1.0..=current.bottom() - 1.0,
            Stroke::new(2.0, p.accent),
        );
        painter.rect_filled(rest, theme::radius::XS, p.control);
    } else {
        let current = egui::Rect::from_min_max(
            rect.min + vec2(3.0, 4.0),
            egui::pos2(rect.left() + 22.0, rect.top() + 12.0),
        );
        let rest = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 25.0, rect.top() + 4.0),
            egui::pos2(rect.right() - 3.0, rect.top() + 12.0),
        );
        painter.rect_filled(current, theme::radius::XS, p.background);
        painter.hline(
            current.left()..=current.right(),
            current.bottom() - 1.0,
            Stroke::new(2.0, p.accent),
        );
        painter.rect_filled(rest, theme::radius::XS, p.control);
    }
}

/// One tab-layout radio and its preview, centered on a shared row height.
fn tab_layout_choice(ui: &mut egui::Ui, current: &mut TabLayoutMode, mode: TabLayoutMode) {
    let height = TAB_LAYOUT_PREVIEW.y.max(ui.spacing().interact_size.y);
    ui.horizontal(|ui| {
        // Reserve the row height first: a plain `horizontal` grows only downward when the
        // preview is taller than the radio, so the mark and label sit above the picture.
        ui.allocate_exact_size(vec2(0.0, height), Sense::hover());
        ui.spacing_mut().item_spacing.x = theme::space::SM as f32;
        // Body text, matching other Options radios (view layout, whitespace).
        widgets::radio_value(ui, current, mode, tr(mode.label_key()))
            .on_hover_text(tr(mode.description_key()));
        tab_layout_preview(ui, mode == TabLayoutMode::Vertical);
    });
}

impl OxideMergeApp {
    /// Settings used to draw content, including the code font preview in Options.
    fn content_config(&self) -> Config {
        let mut cfg = self.cfg.clone();
        if let Some(d) = &self.options_dlg {
            cfg.code_font = d.cfg.code_font.clone();
        }
        cfg
    }

    /// `stored` is the config as loaded, before the options of the command line went into `cfg`.
    #[cfg(test)]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        cfg: Config,
        stored: Config,
        initial: Option<OpenRequest>,
    ) -> Self {
        Self::with_fetched(cc, cfg, stored, initial, Vec::new())
    }

    /// [`Self::new`], with paths of `initial` fetched from servers on the command line: each
    /// connection, path on the server and fetch, for *Save* to write the side back.
    pub fn with_fetched(
        cc: &eframe::CreationContext<'_>,
        cfg: Config,
        stored: Config,
        initial: Option<OpenRequest>,
        fetched: Vec<(remote::RemoteConnection, String, remote::Fetched)>,
    ) -> Self {
        // The syntaxes, before the first file needs them, if any will.
        if cfg.syntax_highlight {
            super::syntax::warm();
        }
        let lang = i18n::current_language().to_string();
        let families = cfg.font_families();
        fonts::setup_with(&cc.egui_ctx, &lang, &families);
        crate::ui::system_fonts::watch(cc.egui_ctx.clone());
        let chosen_families = cfg.chosen_families();
        fonts::set_document_families(&chosen_families);
        // Zoom In and Out change the code font, which egui's own zoom would scale with everything.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        #[cfg(target_os = "macos")]
        crate::ui::macos::ask_before_quitting();
        let applied_lang = cfg.language.clone();
        let mut app = OxideMergeApp {
            baseline_start: Default::default(),
            sync_recovery: Some(super::sync_dialog::Recovery::all()).filter(|r| !r.is_empty()),
            operation_history: None,
            settings_history: false,
            search_takes_typing: false,
            window_title: Default::default(),
            scale_watch: Default::default(),
            workspace_name: None,
            saved_cfg: cfg.clone(),
            cli_options: (cfg != stored).then(|| (cfg.clone(), stored)),
            cfg,
            tabs: Vec::new(),
            active: 0,
            showing_start: false,
            open_dlg: None,
            start_paths: Default::default(),
            start_fetched: Default::default(),
            start_three_way: false,
            start_drop_rows: Vec::new(),
            start_drop_pointer: None,
            recent_rename: None,
            options_dlg: None,
            patch_dlg: None,
            stats_dlg: None,
            diagnostics_dlg: None,
            save_job: None,
            run_job: None,
            git_dlg: None,
            revisions_dlg: None,
            revisions_load: None,
            pending_revisions: Default::default(),
            remote_dlg: None,
            remote_load: None,
            host_prompt: None,
            upload: None,
            upload_queue: Vec::new(),
            repack: None,
            reload_prompt: None,
            reload: None,
            pending_remote: Vec::new(),
            asks: Some(install_asker(&cc.egui_ctx)),
            ask: None,
            archive_password: None,
            archive_passwords: Vec::new(),
            rev_load: None,
            opening: Vec::new(),
            extracted: None,
            next_open: 0,
            background_open_bytes: BACKGROUND_OPEN_BYTES,
            report_job: None,
            frame_floor: None,
            last_frame: None,
            last_input_frame: None,
            input_frame: false,
            after_input: false,
            report_opens: false,
            prints: Vec::new(),
            tab_keys: Vec::new(),
            filters_dlg: false,
            filters_active: false,
            workspace_save_dlg: None,
            manage_workspaces: false,
            clipboard_read: None,
            rule_dlg: None,
            about: false,
            help: false,
            switch_tabs: false,
            switcher_prior_focus: None,
            closed_tabs: Vec::new(),
            next_closed_id: 0,
            tab_seen: std::collections::HashMap::new(),
            switcher_opened_at: None,
            focus_diff: false,
            focus_diff_restore_location: None,
            named_filters: filter::load_all_filters(),
            prompt: None,
            close_queue: Vec::new(),
            toasts: Vec::new(),
            font_lang: lang,
            document_families: chosen_families,
            applied_families: families,
            font_generation: crate::ui::system_fonts::generation(),
            applied_min_window: None,
            applied_ui_px: None,
            applied_lang,
            visuals_dark: None,
            applied_colors: None,
            kde: None,
            kde_checked: None,
            kde_overlay: None,
            allow_close: false,
            settings_retry: None,
            shown_active: None,
            tab_reveal_nonce: 0,
            pass_on: None,
            was_focused: true,
            focus_before_dialog: None,
            focus_in_dialog: None,
            was_modal: false,
            recovery_dir: recovery::dir(),
            recovery_name: recovery::own_name(),
            recovery_at: None,
            recovery_lock: None,
            recovery_writer: recovery::Writer::default(),
            recovery_on: false,
            recovery_offer: None,
            focus_back: None,
            next_tab_id: 0,
            track_session: initial.is_none(),
            palette: None,
            text_layout: (false, false),
            smoke: std::env::var_os("OXIDEMERGE_SMOKE_REPORT")
                .filter(|p| !p.is_empty())
                .map(|p| (PathBuf::from(p), 0)),
            screenshot: std::env::var_os("OXIDEMERGE_SCREENSHOT")
                .filter(|p| !p.is_empty())
                .map(|p| Screenshot {
                    path: PathBuf::from(p),
                    width: std::env::var("OXIDEMERGE_SCREENSHOT_WIDTH")
                        .ok()
                        .and_then(|width| width.parse().ok())
                        .filter(|&width| width > 0),
                    steps: std::env::var("OXIDEMERGE_SCREENSHOT_COMMAND")
                        .ok()
                        .and_then(|spec| {
                            super::screenshot_steps::parse(&spec)
                                .map_err(|e| {
                                    eprintln!("OXIDEMERGE_SCREENSHOT_COMMAND: {e}");
                                    SCREENSHOT_FAILED
                                        .store(true, std::sync::atomic::Ordering::Relaxed);
                                })
                                .ok()
                        })
                        .unwrap_or_default(),
                    stepped_at: 0.0,
                    started: std::time::Instant::now(),
                    frames: 0,
                    tried: 0,
                    taken: None,
                }),
            screenshot_closing: None,
        };
        app.text_layout = (app.cfg.collapse_unchanged, app.cfg.word_wrap);
        crate::core::fsutil::set_backup(app.cfg.backup_on_save);
        for (conn, remote_path, fetched) in fetched {
            app.stage_fetch(conn, remote_path, fetched);
        }
        if let Some(req) = initial {
            app.open(req);
        } else if app.cfg.restore_session {
            app.restore_session();
        }
        if app.cfg.recovery && !cfg!(test) {
            app.find_recovery();
        } else if let Some(dir) = app.recovery_dir.clone().filter(|_| !cfg!(test)) {
            recovery::forget_abandoned(&dir, &app.recovery_name);
        }
        if let (Some(u), Some(p)) = (crate::config::unreadable(), crate::config::config_path()) {
            app.error(crate::config::unreadable_message(
                &p,
                u.as_ref().ok().map(|k| k.as_path()),
            ));
        }
        if !app.cfg.rules.is_empty() && rules::find(&app.cfg.rules).is_none() {
            let name = rules::display_name(&app.cfg.rules).to_string();
            app.error(trf("rules.missing", &[("name", name)]));
        }
        app
    }

    /// Reopens the tabs of the previous session; those that can't be opened are left out.
    fn restore_session(&mut self) {
        let session = self.cfg.session.clone();
        if let (Some(a), _) = self.open_saved_tabs(&session, self.cfg.session_active) {
            self.active = a;
        }
    }

    /// Opens every tab of `tabs` (the previous session, or a named workspace), skipping ones
    /// that can no longer be opened (a file of it is gone, say), alongside whatever is open
    /// already. Returns the app tab index to focus afterwards: the one that came from index
    /// `focus` of `tabs` if it opened, else the last one of `tabs` that did, `None` if none
    /// opened; and how many of `tabs` could not be opened.
    fn open_saved_tabs(&mut self, tabs: &[SessionTab], focus: usize) -> (Option<usize>, usize) {
        let recent_paths = self.cfg.recent_paths.clone();
        let mut active = None;
        let mut failed = 0;
        let restore_base = self.tabs.len();
        let mut slot = 0usize;
        for (i, s) in tabs.iter().enumerate() {
            if s.kind.as_deref() == Some(REVISIONS_KIND) {
                // Captured on another thread, one after another, each into a tab of its own.
                match crate::core::revisions::Request::from_recent(&s.paths) {
                    Some(req) => {
                        self.pending_revisions.push_back(PendingRevision {
                            req,
                            activate: i == focus,
                            pinned: s.pinned,
                            persist: true,
                            insert_at: Some(restore_base + slot),
                        });
                        slot += 1;
                    }
                    None => failed += 1,
                }
                continue;
            }
            let paths = s.paths();
            if s.paths
                .iter()
                .zip(&paths)
                .any(|(text, p)| !web::is_url(text) && !p.exists())
            {
                failed += 1;
                continue;
            }
            let kind = match s.kind.as_deref() {
                Some("text") => Some(FileKind::Text),
                Some("binary") => Some(FileKind::Binary),
                Some("image") => Some(FileKind::Image),
                Some("web") => Some(FileKind::Web),
                _ => None,
            };
            let before = self.tabs.len();
            let req = OpenRequest {
                paths,
                kind,
                skip_recent: true,
                rules: s.rules.clone(),
                wait: true,
                ..Default::default()
            };
            if self.try_open(req).is_ok() && self.tabs.len() > before {
                if let Some(t) = self.tabs.last_mut() {
                    t.pinned = s.pinned;
                }
                if i <= focus {
                    active = Some(self.tabs.len() - 1);
                }
                slot += 1;
            } else {
                failed += 1;
            }
        }
        // Pinned tabs go first, and the one to focus is found again by its id after that.
        let focus_id = active.and_then(|a| self.tabs.get(a)).map(|t| t.id);
        self.keep_pinned_first();
        let active = focus_id.and_then(|id| self.tabs.iter().position(|t| t.id == id));
        // a single file without conflicts opens the Open dialog instead of a tab
        self.open_dlg = None;
        self.cfg.recent_paths = recent_paths;
        (active, failed)
    }

    /// The open tabs right now, as a list to save (the auto-saved session, or a named
    /// workspace): "All differences" and review tabs, and tabs of temporary copies, have
    /// nothing of their own to reopen from and are left out.
    fn session_tabs(&self) -> Vec<SessionTab> {
        let mut tabs: Vec<SessionTab> = self
            .tabs
            .iter()
            .filter_map(|t| self.session_tab(t))
            .collect();
        // Captures queued by a restore are not tabs yet; keep them so a save meanwhile
        // does not drop them from the session, and keep the saved order.
        let mut pending: Vec<(Option<usize>, SessionTab)> = Vec::new();
        if let Some(load) = &self.revisions_load {
            if load.persist {
                pending.push((load.insert_at, revision_session_tab(&load.req, load.pinned)));
            }
        }
        for item in &self.pending_revisions {
            if item.persist {
                pending.push((item.insert_at, revision_session_tab(&item.req, item.pinned)));
            }
        }
        pending.sort_by_key(|(at, _)| at.unwrap_or(usize::MAX));
        let live: Vec<usize> = pending.iter().filter_map(|(at, _)| *at).collect();
        for (at, tab) in pending {
            match at {
                Some(live_at) => {
                    let i = self.session_index_of_pending(live_at, &live);
                    if i <= tabs.len() {
                        tabs.insert(i, tab);
                    } else {
                        tabs.push(tab);
                    }
                }
                None => tabs.push(tab),
            }
        }
        tabs
    }

    /// Where a revision tab queued at live index `live_at` sits in the session list.
    /// `insert_at` counts every open tab, including ones the session leaves out.
    fn session_index_of_pending(&self, live_at: usize, pending_live: &[usize]) -> usize {
        let before = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, t)| *i < live_at && self.session_tab(t).is_some())
            .count();
        let earlier = pending_live.iter().filter(|&&at| at < live_at).count();
        before + earlier
    }

    /// Where the focused tab sits in [`Self::session_tabs`], including revision tabs that a
    /// restore has queued and not opened yet.
    fn session_active_index(&self) -> usize {
        // The focused restored tab can still be capturing, so it is not `self.active` yet.
        if let Some(i) = self.focused_pending_revision_index() {
            return i;
        }
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let mut ids: Vec<Option<u64>> = self
            .tabs
            .iter()
            .filter(|t| self.session_tab(t).is_some())
            .map(|t| Some(t.id))
            .collect();
        let mut pending: Vec<Option<usize>> = Vec::new();
        if let Some(load) = &self.revisions_load {
            if load.persist {
                pending.push(load.insert_at);
            }
        }
        for item in &self.pending_revisions {
            if item.persist {
                pending.push(item.insert_at);
            }
        }
        pending.sort_by_key(|at| at.unwrap_or(usize::MAX));
        let live: Vec<usize> = pending.iter().copied().flatten().collect();
        for at in pending {
            match at {
                Some(live_at) => {
                    let i = self.session_index_of_pending(live_at, &live);
                    if i <= ids.len() {
                        ids.insert(i, None);
                    } else {
                        ids.push(None);
                    }
                }
                None => ids.push(None),
            }
        }
        active_id
            .and_then(|id| ids.iter().position(|slot| *slot == Some(id)))
            .unwrap_or_else(|| {
                self.tabs[..self.active.min(self.tabs.len())]
                    .iter()
                    .filter(|t| self.session_tab(t).is_some())
                    .count()
            })
    }

    /// Session index of a restored revision tab that should be focused and is still being
    /// captured. `None` when the focused tab is already open.
    fn focused_pending_revision_index(&self) -> Option<usize> {
        let mut pending: Vec<(Option<usize>, bool)> = Vec::new();
        if let Some(load) = &self.revisions_load {
            if load.persist {
                pending.push((load.insert_at, load.activate));
            }
        }
        for item in &self.pending_revisions {
            if item.persist {
                pending.push((item.insert_at, item.activate));
            }
        }
        if !pending.iter().any(|(_, activate)| *activate) {
            return None;
        }
        pending.sort_by_key(|(at, _)| at.unwrap_or(usize::MAX));
        let live: Vec<usize> = pending.iter().filter_map(|(at, _)| *at).collect();
        let session_len = self
            .tabs
            .iter()
            .filter(|t| self.session_tab(t).is_some())
            .count()
            + pending.len();
        let mut focused = None;
        for (at, activate) in pending {
            if !activate {
                continue;
            }
            focused = Some(match at {
                Some(live_at) => self.session_index_of_pending(live_at, &live),
                None => session_len.saturating_sub(1),
            });
        }
        focused
    }

    /// Tab `t` as a tab to save, when it can be opened again from its files.
    fn session_tab(&self, t: &Tab) -> Option<SessionTab> {
        // Two revisions: captured again, the same commits, when it is reopened.
        if let Some(req) = t.revisions() {
            return Some(SessionTab {
                paths: req.pinned_entry(&t.pins),
                kind: Some(REVISIONS_KIND.into()),
                pinned: t.pinned,
                ..SessionTab::default()
            });
        }
        let tab = |t: &Tab| -> Option<SessionTab> {
            if t.source.is_empty() {
                return None;
            }
            // A side fetched over SFTP, read from a revision or opened from inside an extracted
            // archive is staged in a temporary folder gone by the next start (and reopening a
            // remote one would need its password or key again in any case).
            if t.remote.iter().any(Option::is_some) || t.source.iter().any(|p| self.is_staged(p)) {
                return None;
            }
            let kind = match &t.content {
                Content::Folder(_) => None,
                Content::Text(_) => Some("text"),
                Content::Binary(_) => Some("binary"),
                Content::Image(_) => Some("image"),
                Content::Web(_) => Some("web"),
                Content::Diffs(_) | Content::RemoteFolder(_) => return None,
            };
            let rules = match &t.content {
                Content::Text(v) => v.rules.clone(),
                Content::Folder(v) => Some(v.rules.clone()).filter(|r| *r != self.cfg.rules),
                _ => None,
            };
            let mut saved = SessionTab::new(&t.source, kind.map(str::to_string), rules);
            saved.pinned = t.pinned;
            Some(saved)
        };
        tab(t)
    }

    /// The open comparisons as a recovery snapshot: each that can be opened again from its
    /// files, with the text of its sides that have unsaved edits. Tabs of server files,
    /// revisions and archives, which need their temporary copies, are left out like a session.
    /// Recovered text whose files could not be opened is kept as theirs until it is saved.
    fn recovery_snapshot(&self) -> recovery::Snapshot {
        let (mut used, mut left_out) = (0, 0);
        let mut tabs = Vec::new();
        let mut active = 0;
        for (i, t) in self.tabs.iter().enumerate() {
            // Two revisions are read-only copies, with nothing unsaved to recover.
            let tab = (self.session_tab(t))
                .filter(|s| s.kind.as_deref() != Some(REVISIONS_KIND))
                .or_else(|| t.recovered.clone().filter(|_| t.is_modified()));
            let Some(tab) = tab.filter(|_| !t.no_recovery) else {
                continue;
            };
            if i == self.active {
                active = tabs.len();
            }
            let mut recovered = recovery::RecoveredTab {
                tab,
                // Read by the thread that writes the snapshot.
                sources: Vec::new(),
                ..Default::default()
            };
            match &t.content {
                Content::Text(v) => {
                    use crate::ui::text_view::ViewMode;
                    recovered.view = match v.view_mode() {
                        ViewMode::Text => None,
                        ViewMode::Table => Some("table".into()),
                        ViewMode::Formatted => Some("formatted".into()),
                        ViewMode::Semantic => Some("semantic".into()),
                        ViewMode::Tree => Some("tree".into()),
                    };
                    recovered.resolved_conflicts = v.resolved_conflict_blocks();
                    recovered.unsaved = v
                        .panes
                        .iter()
                        .map(|p| {
                            if !p.doc.modified {
                                return None;
                            }
                            let len = p.doc.lines.iter().map(|l| l.len() + 2).sum();
                            if recovery::within_budget(len, &mut used) {
                                Some(p.doc.text())
                            } else {
                                left_out += 1;
                                None
                            }
                        })
                        .collect();
                    recovered.block = v.cur_block;
                    recovered.caret = v.caret_line();
                    recovered.bookmarks = v
                        .bookmarks
                        .iter()
                        .map(|b| b.iter().map(|(l, n)| (*l, n.clone())).collect())
                        .collect();
                    recovered.read_only = v.panes.iter().map(|p| p.doc.read_only).collect();
                    let (scroll, hscroll) = v.scroll_offset();
                    if scroll > 0.0 {
                        recovered.scroll = Some(scroll);
                    }
                    if hscroll != 0.0 {
                        recovered.hscroll = Some(hscroll);
                    }
                    recovered.expanded_folds = v.expanded_folds();
                }
                Content::Binary(v) => {
                    recovered.read_only = v.read_only.clone();
                }
                Content::Image(v) => {
                    recovered.read_only = v.read_only.clone();
                }
                Content::Folder(v) => {
                    recovered.filter = Some(v.filter_spec.clone()).filter(|f| !f.is_empty());
                    recovered.expanded_paths = v.expanded_paths();
                    if (v.dock_ratio - crate::ui::folder_view::DOCK_RATIO).abs() > 0.01 {
                        recovered.dock_ratio = Some(v.dock_ratio);
                    }
                    recovered.dock_max = v.dock_max;
                }
                _ => {}
            }
            tabs.push(recovered);
        }
        recovery::Snapshot::new(tabs, active, left_out)
    }

    /// Writes this run's recovery snapshot when recovery is on: every few seconds while a tab
    /// has unsaved edits, else every [`recovery::BEAT`], on another thread. With recovery off,
    /// or nothing open, there is no snapshot; turning recovery off also deletes those of
    /// programs no longer running.
    fn keep_recovery(&mut self, ctx: &egui::Context) {
        let Some(dir) = self.recovery_dir.clone() else {
            return;
        };
        let path = dir.join(&self.recovery_name);
        if !self.cfg.recovery {
            if std::mem::take(&mut self.recovery_on) {
                self.recovery_at = None;
                self.recovery_lock = None;
                // At once, not on another thread: quitting right after must not leave the text
                // behind for the next start to offer.
                self.recovery_writer.remove_now(path, true);
                recovery::forget_abandoned(&dir, &self.recovery_name);
            }
            return;
        }
        self.recovery_on = true;
        if self.tabs.is_empty() {
            if self.recovery_at.take().is_some() {
                self.recovery_writer.remove(path, false);
            }
            return;
        }
        let edited = self.tabs.iter().any(|t| match &t.content {
            Content::Text(v) => v.is_modified(),
            _ => false,
        });
        let every = if edited {
            std::time::Duration::from_secs(5)
        } else {
            recovery::BEAT
        };
        // The window draws nothing while left alone: woken for the last edits, and for the beat
        // that alone tells other programs this one runs when it holds no lock.
        let wake = edited || self.recovery_lock.is_none();
        if let Some(at) = self.recovery_at {
            let left = every.saturating_sub(at.elapsed());
            if !left.is_zero() {
                if wake {
                    ctx.request_repaint_after(left);
                }
                return;
            }
        }
        self.recovery_at = Some(std::time::Instant::now());
        let snapshot = self.recovery_snapshot();
        if snapshot.tabs.is_empty() {
            // Every tab left out, or none that can be opened again: nothing to keep.
            self.recovery_writer.remove(path, false);
            return;
        }
        if self.recovery_lock.is_none() {
            self.recovery_lock = recovery::lock(&dir, &self.recovery_name);
        }
        if wake {
            ctx.request_repaint_after(every);
        }
        self.recovery_writer.keep = self.cfg.recovery_keep.clamp(1, 50);
        self.recovery_writer
            .write(dir, self.recovery_name.clone(), snapshot);
    }

    /// Writes this run's snapshot now, on this thread, when recovery is on: before a snapshot
    /// whose text it now holds is deleted. `Ok` also when there is nothing to keep.
    fn write_recovery_now(&mut self) -> anyhow::Result<()> {
        let Some(dir) = self.recovery_dir.clone().filter(|_| self.cfg.recovery) else {
            return Ok(());
        };
        let snapshot = self.recovery_snapshot();
        if snapshot.tabs.is_empty() {
            return Ok(());
        }
        if self.recovery_lock.is_none() {
            self.recovery_lock = recovery::lock(&dir, &self.recovery_name);
        }
        self.recovery_at = Some(std::time::Instant::now());
        self.recovery_writer.keep = self.cfg.recovery_keep.clamp(1, 50);
        self.recovery_writer
            .write_now(dir, self.recovery_name.clone(), snapshot)
    }

    /// Offers the snapshots that programs which did not close normally left behind.
    fn find_recovery(&mut self) {
        let Some(dir) = self.recovery_dir.clone() else {
            return;
        };
        let found = recovery::abandoned(&dir, &self.recovery_name, std::time::SystemTime::now());
        if !found.is_empty() {
            self.recovery_offer = Some(RecoveryOffer::new(found));
        }
    }

    /// Opens the tabs of `snapshot` with their unsaved text in their sides, unsaved, and says
    /// which files changed since. Nothing is written to the compared files. A tab already open
    /// on the same files, of the same kind and unedited (from the session), takes the text
    /// instead of a second tab. The text of a tab that cannot be opened from its files any more
    /// (one moved, or a new file never saved) opens in a new text compare, kept in this run's
    /// snapshot until it is saved. `changed` is, for each tab, which of its files changed since,
    /// as the offer found.
    fn restore_snapshot(&mut self, snapshot: &recovery::Snapshot, changed: &[Vec<bool>]) {
        let mut changed_files = Vec::new();
        let mut failed = 0;
        let mut kept = 0;
        let mut inspect = 0;
        let mut first = None;
        // Recovered buffer vs current disk for sides that changed and had unsaved text.
        let mut vs_disk: Vec<(PathBuf, String, String)> = Vec::new();
        for (i, r) in snapshot.tabs.iter().enumerate() {
            let found = changed
                .get(i)
                .cloned()
                .unwrap_or_else(|| r.changed_sources());
            for (p, c) in r.tab.paths.iter().zip(&found) {
                if *c {
                    changed_files.push(p.clone());
                }
            }
            let paths = r.tab.paths();
            let open = self.tabs.iter().position(|t| {
                t.source == paths
                    && !t.is_modified()
                    && self.session_tab(t).is_some_and(|s| s.kind == r.tab.kind)
            });
            let at = match open {
                // An open tab takes the pin it had when the snapshot was written.
                Some(at) if r.tab.pinned && !self.tabs[at].pinned => {
                    let id = self.tabs[at].id;
                    self.toggle_pin(at);
                    self.tabs.iter().position(|t| t.id == id)
                }
                Some(at) => Some(at),
                None => {
                    let before = self.tabs.len();
                    let (opened, _) = self.open_saved_tabs(std::slice::from_ref(&r.tab), 0);
                    opened.filter(|_| self.tabs.len() > before)
                }
            };
            let Some(at) = at else {
                failed += 1;
                if r.unsaved.iter().any(Option::is_some) {
                    self.open_unsaved_text(r);
                    kept += 1;
                }
                continue;
            };
            // By id: a pinned tab opened later moves before the others.
            if i == snapshot.active || first.is_none() {
                first = Some(self.tabs[at].id);
            }
            let mut refresh_folder = false;
            match &mut self.tabs[at].content {
                Content::Text(v) => {
                    let mut edited = false;
                    for (pane_i, (pane, text)) in v.panes.iter_mut().zip(&r.unsaved).enumerate() {
                        let Some(text) = text else { continue };
                        // Source changed under us: leave the disk pane alone and open an
                        // inspect compare instead of silently overwriting with recovered text.
                        if found.get(pane_i).copied().unwrap_or(false) {
                            if let Some(path) = paths.get(pane_i) {
                                let name = r
                                    .tab
                                    .paths
                                    .get(pane_i)
                                    .cloned()
                                    .unwrap_or_else(|| path.display().to_string());
                                vs_disk.push((path.clone(), text.clone(), name));
                            }
                            continue;
                        }
                        let fresh = crate::core::text::TextDoc::from_text(None, text);
                        let doc = &mut pane.doc;
                        doc.lines = fresh.lines;
                        doc.eol = fresh.eol;
                        doc.mixed_eol = fresh.mixed_eol;
                        doc.original_eols = fresh.original_eols;
                        doc.final_newline = fresh.final_newline;
                        doc.preserve_eols = false;
                        doc.modified = true;
                        edited = true;
                    }
                    if edited {
                        v.rediff();
                    }
                    for (pane, &ro) in v.panes.iter_mut().zip(&r.read_only) {
                        pane.doc.read_only = ro;
                    }
                    if let Some(b) = r.block.filter(|&b| b < v.diff.blocks.len()) {
                        v.cur_block = Some(b);
                    }
                    for (p, marks) in r.bookmarks.iter().enumerate().take(v.bookmarks.len()) {
                        let len = v.panes[p].doc.lines.len();
                        v.bookmarks[p] = marks.iter().filter(|(l, _)| *l < len).cloned().collect();
                    }
                    if let Some((p, line)) = r.caret {
                        v.set_caret_line(p, line);
                    }
                    // Scroll beyond the caret: apply after caret so it is not overwritten.
                    match (r.scroll, r.hscroll) {
                        (Some(scroll), hscroll) => {
                            v.set_scroll_offset(scroll, hscroll.unwrap_or(0.0));
                        }
                        (None, Some(hscroll)) => {
                            let (scroll, _) = v.scroll_offset();
                            v.set_scroll_offset(scroll, hscroll);
                        }
                        (None, None) => {}
                    }
                    if !r.expanded_folds.is_empty() {
                        v.restore_expanded_folds(&r.expanded_folds);
                    }
                    for &b in &r.resolved_conflicts {
                        v.restore_resolved(b);
                    }
                    if let Some(mode) = r.view.as_deref() {
                        use crate::ui::text_view::ViewMode;
                        let mode = match mode {
                            "table" => Some(ViewMode::Table),
                            "formatted" => Some(ViewMode::Formatted),
                            "semantic" => Some(ViewMode::Semantic),
                            "tree" => Some(ViewMode::Tree),
                            _ => None,
                        };
                        if let Some(mode) = mode {
                            v.show_view(mode);
                        }
                    }
                }
                Content::Binary(v) => {
                    for (i, &ro) in r.read_only.iter().enumerate().take(v.read_only.len()) {
                        v.read_only[i] = ro;
                    }
                }
                Content::Image(v) => {
                    for (i, &ro) in r.read_only.iter().enumerate().take(v.read_only.len()) {
                        v.read_only[i] = ro;
                    }
                }
                Content::Folder(v) => {
                    if let Some(filter) = &r.filter {
                        if v.filter_spec != *filter {
                            v.filter_spec = filter.clone();
                            refresh_folder = true;
                        }
                    }
                    v.dock_max = r.dock_max;
                    if let Some(ratio) = r.dock_ratio {
                        v.set_dock_ratio(ratio);
                    }
                    if !r.expanded_paths.is_empty() {
                        v.restore_expanded_paths(&r.expanded_paths);
                    }
                }
                _ => {}
            }
            if refresh_folder {
                let cfg = self.cfg.clone();
                let named = self.named_filters.clone();
                let paths = r.expanded_paths.clone();
                if let Content::Folder(v) = &mut self.tabs[at].content {
                    v.refresh(&cfg, &named);
                    if !paths.is_empty() {
                        v.restore_expanded_paths(&paths);
                    }
                }
            }
        }
        for (path, text, name) in vs_disk {
            self.open_recovered_vs_disk(&path, &text, &name);
            inspect += 1;
        }
        if let Some(a) = first.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
            self.active = a;
            self.showing_start = false;
        }
        let mut msg = trf(
            "recovery.restored",
            &[("n", (snapshot.tabs.len() - failed).to_string())],
        );
        if failed > 0 {
            msg.push(' ');
            msg.push_str(&trf("recovery.not_reopened", &[("n", failed.to_string())]));
        }
        if kept > 0 {
            msg.push(' ');
            msg.push_str(&trf("recovery.kept", &[("n", kept.to_string())]));
        }
        if inspect > 0 {
            msg.push(' ');
            msg.push_str(&trf(
                "recovery.inspect_opened",
                &[("n", inspect.to_string())],
            ));
        }
        if !changed_files.is_empty() {
            msg.push(' ');
            msg.push_str(&trf(
                "recovery.changed_since",
                &[("files", changed_files.join(", "))],
            ));
        }
        self.push_toast(
            msg,
            !changed_files.is_empty() || failed > 0 || inspect > 0,
            None,
        );
    }

    /// Opens recovered buffer vs the file on disk so a changed source is inspected, not overwritten.
    fn open_recovered_vs_disk(&mut self, path: &Path, recovered: &str, name: &str) {
        let mut left = TextDoc::from_text(None, recovered);
        left.modified = true;
        left.description = Some(format!("{} — {name}", tr("recovery.recovered_side")));
        let right = match text::load_doc(path, None) {
            Ok(mut d) => {
                d.read_only = true;
                d.description = Some(format!("{} — {name}", tr("recovery.on_disk")));
                d
            }
            Err(_) => {
                let mut d = blank_doc();
                d.description = Some(format!("{} — {name}", tr("recovery.on_disk")));
                d.read_only = true;
                d
            }
        };
        let mut v = TextView::new(vec![left, right], &self.cfg);
        if let Some(pane) = v.panes.get_mut(1) {
            pane.doc.read_only = true;
        }
        self.push_tab(Content::Text(v), Vec::new());
        if let Some(t) = self.tabs.last_mut() {
            t.no_recovery = true;
        }
    }

    /// Opens the unsaved text of `r`, whose files cannot be opened, in a new text compare: each
    /// side named after its file, to save where the user chooses. Until then, the snapshot keeps
    /// it as the text of those files.
    fn open_unsaved_text(&mut self, r: &recovery::RecoveredTab) {
        let mut docs: Vec<TextDoc> = r
            .unsaved
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let mut d = match text {
                    Some(text) => {
                        let mut d = TextDoc::from_text(None, text);
                        d.modified = true;
                        d
                    }
                    None => blank_doc(),
                };
                d.description = r.tab.paths.get(i).cloned();
                d
            })
            .collect();
        while docs.len() < 2 {
            docs.push(blank_doc());
        }
        let v = TextView::new(docs, &self.cfg);
        self.push_tab(Content::Text(v), Vec::new());
        self.tabs.last_mut().unwrap().recovered = Some(r.tab.clone());
    }

    /// The prompt for snapshots left behind: pick comparisons to restore, *Restore selected*,
    /// *Show details*, *Start fresh* (discard snapshots), or *Later* (kept for the next start).
    fn recovery_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut offer) = self.recovery_offer.take() else {
            return;
        };
        let (mut restore, mut discard, mut later) = (false, false, false);
        let usable: Vec<&recovery::Snapshot> = offer
            .found
            .iter()
            .filter_map(|f| f.snapshot.as_ref().ok())
            .collect();
        let tabs: usize = usable.iter().map(|s| s.tabs.len()).sum();
        let unsaved: usize = usable.iter().map(|s| s.unsaved_sides()).sum();
        let changed = offer
            .changed
            .iter()
            .flatten()
            .flatten()
            .filter(|&&c| c)
            .count();
        let selected_n = offer.selected_count();
        let modal = widgets::modal(ctx, egui::Id::unique("recovery_dialog")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
            widgets::dialog_heading(ui, tr("recovery.title"));
            let saved = usable.first().map(|s| s.saved.clone()).unwrap_or_default();
            ui.label(trf(
                "recovery.found",
                &[
                    ("saved", saved),
                    ("tabs", tabs.to_string()),
                    ("unsaved", unsaved.to_string()),
                ],
            ));
            if changed > 0 {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    trf("recovery.files_changed", &[("n", changed.to_string())]),
                );
            }
            ui.weak(tr("recovery.never_saved"));
            egui::ScrollArea::vertical()
                .max_height(widgets::list_height(ui.ctx(), 280.0))
                .show(ui, |ui| {
                    for (fi, f) in offer.found.iter().enumerate() {
                        if offer.inspect {
                            ui.separator();
                            ui.monospace(f.path.display().to_string());
                        }
                        match &f.snapshot {
                            Err(e) => {
                                ui.colored_label(ui.visuals().error_fg_color, e);
                            }
                            Ok(s) => {
                                for (ti, t) in s.tabs.iter().enumerate() {
                                    let title = t.tab.paths.join(" ↔ ");
                                    let unsaved_n = t.unsaved.iter().flatten().count();
                                    let file_changed = offer
                                        .changed
                                        .get(fi)
                                        .and_then(|c| c.get(ti))
                                        .is_some_and(|c| c.iter().any(|&x| x));
                                    let mut note = String::new();
                                    if unsaved_n > 0 {
                                        note.push_str(tr("recovery.item_unsaved"));
                                    }
                                    if file_changed {
                                        if !note.is_empty() {
                                            note.push_str(" — ");
                                        }
                                        note.push_str(tr("recovery.item_source_changed"));
                                    }
                                    ui.horizontal(|ui| {
                                        if let Some(sel) =
                                            offer.selected.get_mut(fi).and_then(|s| s.get_mut(ti))
                                        {
                                            widgets::bare_checkbox(ui, sel, title.as_str());
                                        }
                                        ui.vertical(|ui| {
                                            ui.label(&title);
                                            if !note.is_empty() {
                                                ui.weak(&note);
                                            }
                                            if offer.inspect {
                                                let changed = offer
                                                    .changed
                                                    .get(fi)
                                                    .and_then(|c| c.get(ti))
                                                    .cloned()
                                                    .unwrap_or_default();
                                                for (p, c) in t.tab.paths.iter().zip(&changed) {
                                                    let line = if *c {
                                                        format!("{p}  ⚠ {}", tr("recovery.changed"))
                                                    } else {
                                                        p.clone()
                                                    };
                                                    ui.weak(line);
                                                }
                                            }
                                        });
                                    });
                                }
                                if offer.inspect && s.left_out > 0 {
                                    ui.weak(trf(
                                        "recovery.left_out",
                                        &[("n", s.left_out.to_string())],
                                    ));
                                }
                            }
                        }
                    }
                });
            widgets::dialog_footer(ui, |ui| {
                ui.add_enabled_ui(!usable.is_empty() && selected_n > 0, |ui| {
                    if widgets::primary_button(ui, tr("recovery.restore_selected")).clicked() {
                        restore = true;
                    }
                });
                let inspect = if offer.inspect {
                    tr("recovery.hide_details")
                } else {
                    tr("recovery.inspect")
                };
                if widgets::secondary_button(ui, inspect).clicked() {
                    offer.inspect = !offer.inspect;
                }
                if widgets::danger_button(ui, tr("recovery.start_fresh")).clicked() {
                    discard = true;
                }
                if widgets::secondary_button(ui, tr("recovery.later")).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    later = true;
                }
            });
        });
        if restore {
            for ((f, changed), pick) in offer.found.iter().zip(&offer.changed).zip(&offer.selected)
            {
                let Ok(s) = &f.snapshot else { continue };
                let kept: Vec<usize> = pick
                    .iter()
                    .enumerate()
                    .filter(|(_, on)| **on)
                    .map(|(i, _)| i)
                    .collect();
                if kept.is_empty() {
                    continue;
                }
                let tabs: Vec<_> = kept.iter().map(|&i| s.tabs[i].clone()).collect();
                let ch: Vec<_> = kept
                    .iter()
                    .map(|&i| changed.get(i).cloned().unwrap_or_default())
                    .collect();
                let active = kept.iter().position(|&i| i == s.active).unwrap_or(0);
                let filtered = recovery::Snapshot {
                    version: s.version,
                    saved: s.saved.clone(),
                    tabs,
                    active,
                    left_out: s.left_out,
                };
                self.restore_snapshot(&filtered, &ch);
            }
            // The restored text is this run's to keep now: in its snapshot before the ones it
            // came from are deleted, and those stay if it cannot be written. When recovery is
            // off, write_recovery_now is a no-op Ok and the abandoned snapshots are still cleared.
            match self.write_recovery_now() {
                Ok(()) => {
                    for f in offer.found.iter().filter(|f| f.snapshot.is_ok()) {
                        recovery::forget(&f.path);
                    }
                }
                Err(e) => self.error(trf("recovery.not_written", &[("error", format!("{e:#}"))])),
            }
        } else if discard {
            for f in &offer.found {
                recovery::forget(&f.path);
            }
        } else if !(later || modal.should_close()) {
            self.recovery_offer = Some(offer);
        }
    }

    fn save_session(&mut self) {
        if !self.track_session {
            return;
        }
        let session = if self.cfg.restore_session {
            self.session_tabs()
        } else {
            Vec::new()
        };
        let active = self.session_active_index();
        if session != self.cfg.session {
            self.cfg.session = session;
        }
        self.cfg.session_active = active;
    }

    /// Saves the open tabs as a named workspace (see [`Config::workspaces`]): a workspace of
    /// the same name, told apart regardless of case, is replaced (the dialog asked first),
    /// otherwise a new one is added. Nothing is saved when no open tab can be.
    fn save_workspace(&mut self, name: String) {
        let tabs = self.session_tabs();
        if tabs.is_empty() {
            self.error(tr("msg.workspace_nothing"));
            return;
        }
        let left_out = self.tabs.len().saturating_sub(tabs.len());
        let n = tabs.len();
        let mut msg = trf(
            "msg.workspace_saved",
            &[("name", name.clone()), ("n", n.to_string())],
        );
        self.workspace_name = Some(name.clone());
        match self.cfg.workspaces.iter_mut().find(|w| w.is_named(&name)) {
            Some(w) => *w = Workspace { name, tabs },
            None => self.cfg.workspaces.push(Workspace { name, tabs }),
        }
        if left_out > 0 {
            msg.push(' ');
            msg.push_str(&trf(
                "msg.workspace_left_out",
                &[("n", left_out.to_string())],
            ));
        }
        self.push_toast(msg, false, None);
    }

    /// Opens every tab of the workspace at `idx` of [`Config::workspaces`], alongside whatever
    /// is open already, and focuses its last tab. Tabs that could not be reopened are counted
    /// in a message.
    fn open_workspace(&mut self, idx: usize) {
        let Some(tabs) = self.cfg.workspaces.get(idx).map(|w| w.tabs.clone()) else {
            return;
        };
        let focus = tabs.len().saturating_sub(1);
        let (active, failed) = self.open_saved_tabs(&tabs, focus);
        // Named after it only once some of it opened, including revision tabs still capturing.
        if failed < tabs.len() {
            self.workspace_name = self.cfg.workspaces.get(idx).map(|w| w.name.clone());
        }
        if let Some(a) = active {
            self.active = a;
            self.showing_start = false;
        }
        if failed > 0 {
            self.error(trf(
                "msg.workspace_not_reopened",
                &[("n", failed.to_string()), ("total", tabs.len().to_string())],
            ));
        }
    }

    /// Starts reading the clipboard for [`Cmd::CompareClipboard`]; [`Self::poll_clipboard`]
    /// opens the tab once it is read. Tests stand in for the clipboard (see
    /// [`TEST_CLIPBOARD`]), with no thread.
    fn start_clipboard_read(&mut self) {
        if self.clipboard_read.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        #[cfg(test)]
        if let Some(r) = TEST_CLIPBOARD.with(|c| c.borrow().clone()) {
            let _ = tx.send(r);
            self.clipboard_read = Some(rx);
            return;
        }
        std::thread::spawn(move || {
            let _ = tx.send(read_clipboard_text());
        });
        self.clipboard_read = Some(rx);
    }

    /// Opens the clipboard compare once the clipboard is read.
    fn poll_clipboard(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.clipboard_read else {
            return;
        };
        let read = match rx.try_recv() {
            Ok(read) => read,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err(tr("msg.clipboard_unavailable").to_string())
            }
        };
        self.clipboard_read = None;
        match clipboard_doc(read) {
            Ok(left) => {
                let mut v = TextView::new(vec![left, blank_doc()], &self.cfg);
                // The blank side takes the keys, so Ctrl+V pastes the second text there rather
                // than a second copy of the clipboard into the left side; it says so itself.
                v.await_paste(1);
                self.push_tab(Content::Text(v), Vec::new());
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Deletes the workspace at `idx` of [`Config::workspaces`], with an Undo in its message.
    fn delete_workspace(&mut self, idx: usize) {
        if idx >= self.cfg.workspaces.len() {
            return;
        }
        let w = self.cfg.workspaces.remove(idx);
        let msg = trf("msg.workspace_deleted", &[("name", w.name.clone())]);
        self.push_toast(msg, false, Some(ToastUndo::Workspace(idx, w)));
    }

    /// Keeps the workspaces another running OxideMerge saved since this one read the settings:
    /// saving the settings would otherwise write this one's older list over them.
    fn merge_saved_workspaces(&mut self) {
        if let Some(theirs) = crate::config::saved_workspaces() {
            self.cfg.workspaces = crate::config::merge_workspaces(
                &self.saved_cfg.workspaces,
                &self.cfg.workspaces,
                &theirs,
            );
            // What the file holds is what the next merge starts from, even if saving fails:
            // a workspace deleted there afterwards then stays deleted.
            self.saved_cfg.workspaces = theirs;
        }
    }

    fn error(&mut self, msg: impl Into<String>) {
        self.push_toast(msg.into(), true, None);
    }

    fn notify(&mut self, msg: impl Into<String>) {
        self.push_toast(msg.into(), false, None);
    }

    /// Says that something was done, but not all of it, such as a patch saved without some
    /// files: kept until closed, like an error, but not taken for a failure.
    fn warn(&mut self, msg: impl Into<String>) {
        self.push_toast(msg.into(), false, None);
        if let Some(t) = self.toasts.last_mut() {
            t.warning = true;
        }
    }

    fn push_toast(&mut self, text: String, error: bool, undo: Option<ToastUndo>) {
        self.push_toast_action(text, error, undo, None);
    }

    fn push_toast_action(
        &mut self,
        text: String,
        error: bool,
        undo: Option<ToastUndo>,
        action: Option<ToastAction>,
    ) {
        self.toasts
            .retain(|t| t.text != text && (undo.is_none() || t.undo != undo));
        self.toasts.push(Toast {
            text,
            error,
            warning: false,
            shown: None,
            undo,
            action,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    /// Gives the keyboard focus back to where it was once the dialogs opened over it close, so a
    /// keyboard user carries on from the control that opened them rather than from nowhere.
    /// A dialog opened in a frame takes the focus in that frame, so the focus to keep is the
    /// one seen at the start of the frame before.
    fn keep_focus_across_dialogs(&mut self, ctx: &egui::Context, modal: bool) {
        let focused = ctx.memory(|m| m.focused());
        match (self.was_modal, modal) {
            (true, false) => {
                // What had the focus as it closed (its Cancel button, say) is gone with it.
                // Not the focus now: the command it ran (Find, Go to line) may have moved it.
                let gone = self.focus_in_dialog.take();
                self.focus_back = self.focus_before_dialog.take().map(|id| (id, 3, gone));
            }
            (_, true) => self.focus_in_dialog = focused,
            (false, false) if self.focus_back.is_none() => self.focus_before_dialog = focused,
            _ => {}
        }
        // The control is asked for the focus again for a few frames: the frame a dialog closes
        // in may not draw it where it takes the focus.
        // Only while nothing else has the focus: a command run from a menu or dialog may have
        // put it somewhere on purpose. A control of the closed dialog that still has it loses
        // it within a frame, as egui drops the focus of a widget no longer drawn.
        if let Some((id, left, gone)) = self.focus_back.take() {
            if !modal && focused != Some(id) && left > 0 {
                if focused.is_none() || focused == gone {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
                self.focus_back = Some((id, left - 1, gone));
            }
        }
        self.was_modal = modal;
    }

    fn new_open_dialog(&self, left: Option<String>) -> OpenDialog {
        OpenDialog {
            paths: [left.unwrap_or_default(), String::new(), String::new()],
            from_start: false,
            three_way: false,
            filter: self.cfg.filter.clone(),
            recursive: self.cfg.folder.recursive,
            method: self.cfg.folder.method,
            rules: self.cfg.rules.clone(),
            rule_names: rules::list().into_iter().map(|s| s.name).collect(),
            kind: None,
            read_only: [false; 3],
        }
    }

    fn recent_open_dialog(&self, paths: Vec<String>) -> OpenDialog {
        let mut dialog = self.new_open_dialog(None);
        dialog.three_way = paths.len() == 3;
        let slots: &[usize] = if dialog.three_way {
            &[0, 1, 2]
        } else {
            &[0, 2]
        };
        for (&side, path) in slots.iter().zip(paths) {
            dialog.paths[side] = path;
        }
        dialog
    }

    /// The tab just opened shows the recent comparison `r`: kept on it when that is two
    /// revisions, whose copies are not paths to find it by.
    fn remember_tab_recent(&mut self, r: &[String]) {
        if crate::core::revisions::Request::from_recent(r).is_some() {
            if let Some(t) = self.tabs.last_mut() {
                t.recent = Some(r.to_vec());
            }
        }
    }

    /// Keeps the commits a two-revision compare resolved to on the tab just opened.
    fn remember_tab_pins(&mut self, pins: [Option<String>; 2]) {
        if pins.iter().any(|p| p.is_some()) {
            if let Some(t) = self.tabs.last_mut() {
                t.pins = pins;
            }
        }
    }

    /// Drops a Recently closed entry once that comparison is open again.
    fn forget_closed_matching(&mut self, recent: &[String]) {
        self.closed_tabs.retain(|closed| closed.recent != recent);
    }

    /// The open tab that shows the recent comparison `paths`, if any.
    fn tab_for_recent(&self, paths: &[String]) -> Option<usize> {
        self.tabs.iter().position(|t| match &t.recent {
            Some(recent) => recent == paths,
            None => {
                t.revision.is_none()
                    && t.source.len() == paths.len()
                    && t.source
                        .iter()
                        .zip(paths)
                        .all(|(s, p)| s.display().to_string() == *p)
            }
        })
    }

    fn open_recent(&mut self, paths: Vec<String>) {
        // Already open: that tab, not a second one of the same.
        if let Some(i) = self.tab_for_recent(&paths) {
            self.activate_tab(i);
            return;
        }
        if let Some(req) = crate::core::revisions::Request::from_recent(&paths) {
            // The copies are gone: the revisions are captured again.
            let d = super::revisions_dialog::RevisionsDialog::from_request(&req);
            self.start_revisions(req, d);
        } else if paths.iter().any(|p| remote_scheme(p).is_some()) {
            self.submit_open(self.recent_open_dialog(paths));
        } else {
            self.open(OpenRequest {
                paths: paths.into_iter().map(PathBuf::from).collect(),
                ..Default::default()
            });
        }
    }

    // ---------- opening ----------

    fn load_text(&self, p: &Path, missing: bool) -> anyhow::Result<TextDoc> {
        if missing {
            let mut d = TextDoc::empty(Some(p.to_path_buf()));
            d.read_only = unpacker::find(&self.cfg.comparison_options(), p).is_some();
            d.description = Some(format!("{} ({})", p.display(), tr("label.missing")));
            return Ok(d);
        }
        unpacker::load_doc(p, &self.cfg.comparison_options(), None)
    }

    /// Whether `path` is in a temporary copy (a fetch over SFTP, a revision, an extracted
    /// archive), gone by the next start and so not worth remembering among recent paths.
    fn is_staged(&self, path: &Path) -> bool {
        self.pending_remote
            .iter()
            .any(|p| path.starts_with(p.temp.path()))
            || self
                .tabs
                .iter()
                .any(|t| t.shown_temps().iter().any(|d| path.starts_with(d.path())))
    }

    pub fn open(&mut self, req: OpenRequest) {
        self.open_with_recent(req, None);
    }

    fn open_with_recent(&mut self, req: OpenRequest, recent: Option<Vec<String>>) {
        if let Opened::Failed(e) = self.open_quietly(req, recent) {
            self.error(e);
        }
    }

    /// Opens `req` as [`Self::open`] does, saying how it went instead of showing an error.
    fn open_quietly(&mut self, req: OpenRequest, recent: Option<Vec<String>>) -> Opened {
        let staged = req.paths.iter().any(|p| self.is_staged(p));
        let recent = recent.or_else(|| req.recent.clone()).or_else(|| {
            (!req.skip_recent && !staged && req.paths.len() >= 2)
                .then(|| req.paths.iter().map(|p| p.display().to_string()).collect())
        });
        let pins = req.pins.clone();
        let retry = req.clone();
        let opening = self.opening.len();
        let result = self.try_open(req);
        if let Some(n) = result
            .as_ref()
            .err()
            .and_then(|e| e.downcast_ref::<archive::NeedsPassword>())
        {
            self.archive_password = Some(ArchivePrompt {
                archive: n.archive.clone(),
                wrong: n.wrong,
                req: retry,
                recent,
                password: Default::default(),
                focus: true,
                from_folder: None,
            });
            return Opened::Pending;
        }
        self.forget_archive_passwords();
        match result {
            // An open still running on another thread is remembered once its tab opens.
            Ok(()) if self.opening.len() > opening => {
                if let Some(o) = self.opening.last_mut() {
                    o.recent = recent;
                    o.pins = pins;
                }
                Opened::Pending
            }
            Ok(()) => {
                if let Some(r) = recent {
                    self.remember_tab_recent(&r);
                    self.cfg.add_recent_compare(&r);
                    self.forget_closed_matching(&r);
                }
                self.remember_tab_pins(pins);
                Opened::Done
            }
            Err(e) => Opened::Failed(format!("{e:#}")),
        }
    }

    /// The password of an encrypted archive being opened (see [`ArchivePrompt`]).
    fn archive_password_dialog(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.archive_password else {
            return;
        };
        let (mut ok, mut cancel) = (false, false);
        // The Enter that opened the archive is not taken as an answer.
        let first = std::mem::take(&mut p.focus);
        let modal =
            widgets::modal(ctx, egui::Id::unique("archive_password_dialog")).show(ctx, |ui| {
                widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
                let keys = widgets::DialogKeys::begin(ui);
                let moved = keys.moved();
                if widgets::dialog_title(ui, &plain(tr("label.archive_password_title"))) {
                    cancel = true;
                }
                let key = if p.wrong {
                    "msg.archive_password_wrong"
                } else {
                    "msg.archive_password_needed"
                };
                let file = p.archive.display().to_string();
                ui.add(egui::Label::new(trf(key, &[("file", file)])).wrap());
                ui.add_space(widgets::SECTION_GAP);
                let mut field = None;
                egui::Grid::new("archive_password_grid")
                    .num_columns(2)
                    .spacing(widgets::FORM_SPACING)
                    .show(ui, |ui| {
                        let caption = ui.label(tr("label.archive_password")).id;
                        field = Some(
                            ui.add(
                                egui::TextEdit::singleline(&mut *p.password)
                                    .password(true)
                                    .desired_width(f32::INFINITY),
                            )
                            .labelled_by(caption),
                        );
                        ui.end_row();
                    });
                let field = field.expect("password field");
                if first {
                    field.request_focus();
                }
                let ready = !p.password.is_empty();
                let mut ok_r = None;
                let mut cancel_r = None;
                widgets::dialog_footer(ui, |ui| {
                    let ok_btn = ui
                        .add_enabled_ui(ready, |ui| widgets::primary_button(ui, tr("btn.ok")))
                        .inner;
                    if ok_btn.clicked()
                        || (ready
                            && !first
                            && !moved
                            && field.lost_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter)))
                    {
                        ok = true;
                    }
                    let cancel_btn = widgets::secondary_button(ui, tr("btn.cancel"));
                    if cancel_btn.clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        cancel = true;
                    }
                    ok_r = Some(ok_btn);
                    cancel_r = Some(cancel_btn);
                });
                if let (Some(ok_btn), Some(cancel_btn)) = (ok_r.as_ref(), cancel_r.as_ref()) {
                    keys.end(ui.ctx(), &[&field, ok_btn, cancel_btn]);
                }
            });
        if modal.should_close() {
            cancel = true;
        }
        if cancel {
            self.archive_password = None;
            self.forget_archive_passwords();
        } else if ok {
            if let Some(mut p) = self.archive_password.take() {
                let password = std::mem::take(&mut p.password);
                archive::give_password(&p.archive, password);
                self.archive_passwords.push(p.archive.clone());
                let before = (self.tabs.len(), self.opening.len());
                match self.open_quietly(p.req, p.recent) {
                    Opened::Failed(e) => self.error(e),
                    Opened::Pending | Opened::Done => {
                        if let Some(from) = p.from_folder {
                            if let Some(prompt) = &mut self.archive_password {
                                prompt.from_folder = Some(from);
                            } else {
                                self.attach_from_folder(from, before);
                            }
                        }
                    }
                }
            }
        }
    }

    fn forget_archive_passwords(&mut self) {
        for p in self.archive_passwords.drain(..) {
            archive::forget_password(&p);
        }
    }

    fn try_open(&mut self, req: OpenRequest) -> anyhow::Result<()> {
        let mut paths = req.paths.clone();
        if paths.is_empty() {
            return Ok(());
        }
        // Every view compares two or three sides (a single path opens a conflict file, a
        // project or the open dialog).
        if paths.len() > 3 {
            anyhow::bail!(
                "{}",
                trf("msg.too_many_paths", &[("n", paths.len().to_string())])
            );
        }
        if self.open_live_remote_folder(&req)? {
            return Ok(());
        }
        if let Some(r) = req.rules.as_deref().filter(|r| !r.is_empty()) {
            if rules::find(r).is_none() {
                let name = rules::display_name(r).to_string();
                self.error(trf("rules.missing", &[("name", name)]));
            }
        }
        if paths.len() == 1 && project::is_project(&paths[0]) {
            let p = Project::load(&paths[0])?;
            if let Some(revs) = &p.revisions {
                let abs = std::path::absolute(&paths[0]).unwrap_or_else(|_| paths[0].clone());
                let path = p.resolved_paths(&abs).remove(0);
                let req = revs.request(path);
                let d = super::revisions_dialog::RevisionsDialog::from_request(&req);
                self.start_revisions(req, d);
                return Ok(());
            }
            let mut opened = project_request(&paths[0])?;
            opened.skip_recent = req.skip_recent;
            if !req.skip_recent {
                let r: Vec<String> = opened
                    .paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect();
                self.cfg.add_recent_compare(&r);
            }
            return self.try_open(opened);
        }
        if let (Some(rev), [path]) = (&req.git_rev, &paths[..]) {
            let settings = RevSettings {
                filter: req.filter.clone(),
                recursive: req.recursive,
                method: req.method,
                rules: req.rules.clone(),
                kind: req.kind,
                table: req.table.clone(),
                output: req.output.clone(),
                work_read_only: req.read_only.first().copied().unwrap_or(false),
                labels: [0, 1].map(|i| req.descriptions.get(i).cloned().flatten()),
            };
            self.read_revision(path, rev, None, settings);
            return Ok(());
        }
        if paths.len() == 1 && text::extension(&paths[0]) == crate::core::review::EXT {
            let review = crate::core::review::load(&paths[0])?;
            let view = FolderView::from_review(review, &self.cfg);
            self.cfg.add_recent_path(&paths[0].display().to_string());
            self.push_tab(Content::Folder(view), Vec::new());
            return Ok(());
        }
        if paths.len() == 1 && saved::is_saved_compare(&paths[0]) {
            let s = SavedCompare::load(&paths[0])?;
            let mut v = TextView::from_saved(&s, &self.cfg);
            v.status = trf("msg.saved_compare", &[("date", s.saved.clone())]);
            self.cfg.add_recent_path(&paths[0].display().to_string());
            self.push_tab(Content::Text(v), Vec::new());
            return Ok(());
        }
        if paths.len() == 1 {
            let p = &paths[0];
            if p.is_file() && conflict::has_markers(p) {
                if let Ok(doc) = text::load_doc(p, None) {
                    if conflict::parse(&doc.lines).is_some() {
                        return self.open_conflict(p);
                    }
                }
            }
            self.open_dlg = Some(self.new_open_dialog(Some(p.display().to_string())));
            return Ok(());
        }
        // Two-revision captures are temporary copies, gone by the next start: remember the
        // revisions (`req.recent`), not these paths.
        if req.recent.is_none() {
            for p in &paths {
                if !self.is_staged(p) {
                    self.cfg.add_recent_path(&p.display().to_string());
                }
            }
        }
        let html = req.kind.is_none()
            && req.output.is_none()
            && req.snapshot_options.is_none()
            && web::are_html_files(&paths);
        if html
            || req.kind == Some(FileKind::Web)
            || paths.iter().any(|p| web::is_url(&p.to_string_lossy()))
        {
            let urls = paths
                .iter()
                .map(|p| web::location(p))
                .collect::<anyhow::Result<Vec<_>>>()?;
            self.push_tab(Content::Web(WebView::new(urls, &self.cfg)), paths);
            return Ok(());
        }
        // a folder compared with a file: use the same file name inside the folder
        if let Some(file) = paths.iter().find(|p| p.is_file()).cloned() {
            if paths.iter().any(|p| p.is_dir()) {
                let name = file.file_name().unwrap_or_default().to_owned();
                for p in &mut paths {
                    if p.is_dir() {
                        *p = p.join(&name);
                    }
                }
            }
        }
        let mut missing = req.missing.clone();
        missing.resize(paths.len(), false);
        for (i, p) in paths.iter().enumerate() {
            if !p.exists() {
                missing[i] = true;
            }
        }
        if missing.iter().all(|&m| m) {
            anyhow::bail!(
                "{}: {}",
                tr("msg.not_exist"),
                paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let source = paths.clone();
        let filter_spec = req
            .filter
            .clone()
            .unwrap_or_else(|| self.cfg.filter.clone());
        let make_folder = |app: &mut Self,
                           roots: Vec<PathBuf>,
                           display: Vec<String>,
                           temps: Vec<tempfile::TempDir>| {
            let mut v = FolderView::new(
                roots,
                display,
                temps,
                &filter_spec,
                &app.named_filters,
                &app.cfg,
            );
            v.file_pairs = req.file_pairs.clone();
            for (i, ro) in req.read_only.iter().enumerate().take(v.read_only.len()) {
                v.read_only[i] |= *ro;
            }
            let mut restart = false;
            if let Some(r) = req.recursive {
                v.set_recursive(r);
                restart = true;
            }
            if let Some(m) = req.method {
                v.set_method(m);
                restart = true;
            }
            if let Some(r) = &req.rules {
                v.set_rules(&app.cfg, r.clone());
                restart = true;
            }
            if restart {
                v.start_compare();
            }
            app.cfg.add_recent_filter(&filter_spec);
            app.push_tab(Content::Folder(v), source.clone());
            app.tabs.last_mut().unwrap().descriptions = req.descriptions.clone();
        };
        if req.kind.is_none() && paths.iter().all(|p| p.is_dir()) {
            let display = paths.iter().map(|p| p.display().to_string()).collect();
            make_folder(self, paths, display, Vec::new());
            return Ok(());
        }
        if req.kind.is_none()
            && req.snapshot_options.is_none()
            && paths.iter().all(|p| {
                archive::is_archive(p)
                    && unpacker::find(&self.cfg.comparison_options(), p).is_none()
            })
        {
            // Unpacked on another thread, unless the caller waits for the tab; back here, the
            // folders it unpacked to are compared.
            let temps = match self.extracted.take() {
                Some((asked, temps)) if asked == paths => temps,
                _ if !req.wait => {
                    self.start_archive_open(&req, paths);
                    return Ok(());
                }
                _ => {
                    let mut temps = Vec::new();
                    for p in &paths {
                        temps.push(archive::extract_to_temp(p)?);
                    }
                    temps
                }
            };
            let roots = temps.iter().map(|t| t.path().to_path_buf()).collect();
            let display = paths.iter().map(|p| p.display().to_string()).collect();
            make_folder(self, roots, display, temps);
            return Ok(());
        }
        let existing: Vec<&PathBuf> = paths
            .iter()
            .zip(&missing)
            .filter(|(_, m)| !**m)
            .map(|(p, _)| p)
            .collect();
        let kind = req.kind.unwrap_or_else(|| {
            let options = self.cfg.comparison_options();
            // These work on the files as they are, whatever could read them as text.
            let raw = req.snapshot_options.is_some() || req.output.is_some();
            let images = if raw {
                existing.iter().all(|p| text::is_image_path(p))
            } else {
                unpacker::are_images(&options, &existing)
            };
            if images {
                FileKind::Image
            } else if existing.iter().any(|p| {
                (raw || unpacker::find(&options, p).is_none())
                    && text::detect_kind(p) == FileKind::Binary
            }) {
                FileKind::Binary
            } else {
                FileKind::Text
            }
        });
        let content = match kind {
            FileKind::Text => {
                let mut docs = Vec::new();
                // A merge written to an output file (`git mergetool`) works on the files as
                // they are: text read out of a notebook or document could not be saved there.
                let raw = req.snapshot_options.is_some() || req.output.is_some();
                if self.opens_in_background(&req, &paths, &missing) {
                    self.start_background_open(&req, paths, source);
                    return Ok(());
                }
                for (i, p) in paths.iter().enumerate() {
                    let mut d = if raw && !missing[i] {
                        text::load_doc(p, None)?
                    } else {
                        self.load_text(p, missing[i])?
                    };
                    if let Some(Some(desc)) = req.descriptions.get(i) {
                        d.description = Some(desc.clone());
                    }
                    if req.read_only.get(i).copied().unwrap_or(false) {
                        d.read_only = true;
                    }
                    docs.push(d);
                }
                if let Some(out) = &req.output {
                    crate::ui::text_view::redirect_output(&mut docs, out);
                }
                let mut v = TextView::new(docs, &self.cfg);
                if paths.len() == 3 {
                    // The files merged from, the base too when the result goes elsewhere.
                    v.set_merge_sources(&paths);
                }
                if req.output.is_some() {
                    v.merge_output = true;
                }
                if let Some(m) = &req.table {
                    v.set_table_match(m.clone());
                }
                if req.rules.is_some() {
                    v.set_rules(req.rules.clone());
                    if let Some(o) = v.options_for(&self.cfg.diff) {
                        v.set_options(&o);
                    }
                }
                if let Some(options) = &req.snapshot_options {
                    v.freeze_options((**options).clone());
                }
                Content::Text(v)
            }
            FileKind::Binary => {
                let mut v = BinaryView::load(paths)?;
                if let Some(out) = &req.output {
                    let target = if v.paths.len() == 3 {
                        1
                    } else {
                        v.paths.len().saturating_sub(1)
                    };
                    v.merge_sources = Some(crate::core::merge_session::Sources::capture(
                        v.paths.iter().map(|p| p.as_path()),
                    ));
                    v.opened_result = v.data.get(target).map(|d| d.as_ref().clone());
                    if let Some(p) = v.paths.get_mut(target) {
                        if p.as_path() != out.as_path() {
                            if let Some(m) = v.modified.get_mut(target) {
                                *m = true;
                            }
                            v.output_pending = true;
                        }
                        *p = out.clone();
                    }
                    v.merge_output = true;
                }
                for (i, ro) in req.read_only.iter().enumerate() {
                    if i < v.read_only.len() {
                        v.read_only[i] = *ro;
                    }
                }
                Content::Binary(v)
            }
            FileKind::Image => {
                if missing.iter().any(|&m| m) {
                    anyhow::bail!("{}", tr("msg.image_missing"));
                }
                let mut v = ImageView::load(paths, &self.cfg)?;
                if let Some(out) = &req.output {
                    v.redirect_output(out);
                }
                for (i, desc) in req
                    .descriptions
                    .iter()
                    .enumerate()
                    .take(v.descriptions.len())
                {
                    v.descriptions[i] = desc.clone();
                }
                for (i, ro) in req.read_only.iter().enumerate().take(v.read_only.len()) {
                    v.read_only[i] |= *ro;
                }
                Content::Image(v)
            }
            FileKind::Web => unreachable!("web pages are opened above"),
        };
        self.push_tab(content, source);
        self.tabs.last_mut().unwrap().descriptions = req.descriptions.clone();
        Ok(())
    }

    /// Compares `path` with how it was in revision `rev` of its Git repository, Subversion
    /// working copy or Mercurial repository (the left side, read-only). The revision is read on
    /// another thread, as a server may be slow or not answer; `dialog` comes back if it fails.
    fn open_git_revision(&mut self, path: &Path, rev: &str, dialog: Option<GitDialog>) {
        self.read_revision(path, rev, dialog, RevSettings::default());
    }

    /// Like [`Self::open_git_revision`], the tab comparing with `settings` where they are given.
    fn read_revision(
        &mut self,
        path: &Path,
        rev: &str,
        dialog: Option<GitDialog>,
        settings: RevSettings,
    ) {
        if let Some(old) = self.rev_load.take() {
            old.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let rev = vcs::rev_or_default(path, rev).to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (p, r, stop) = (path.to_path_buf(), rev.clone(), cancel.clone());
        std::thread::spawn(move || {
            let _ = tx.send(vcs::copy_of(&p, &r, &stop));
        });
        self.rev_load = Some(RevLoad {
            path: path.to_path_buf(),
            rev,
            settings,
            rx,
            cancel,
            dialog,
        });
    }

    /// Opens the connection dialog of *Compare over SFTP* for `target`'s path field.
    fn start_remote_connect(&mut self, target: RemoteTarget) {
        let mut d = RemoteDialog::new(target);
        // The server connected to last, in this run or an earlier one, is the likeliest.
        if let Some(last) = self.cfg.recent_remotes.first() {
            d.fill(last);
        }
        self.remote_dlg = Some(d);
    }

    /// *File → Compare over SFTP*: a server, a user name, a password or a private key, and the
    /// file or folder to fetch from it, for one path field.
    fn remote_connect_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.remote_dlg.take() else {
            return;
        };
        let (mut connect, mut cancel) = (false, false);
        let conn = d.conn();
        if let Some(b) = &d.browse {
            if !conn.as_ref().is_some_and(|c| same_conn(c, &b.conn)) {
                d.browse = None;
            }
        }
        if let Some(b) = &mut d.browse {
            if let Some(path) = b.expanding.clone() {
                // A folder opened in place: its entries go under it.
                if let Some(listed) = b.browser.poll() {
                    b.expanding = None;
                    b.expanded(path, listed);
                    ctx.request_repaint();
                }
            } else if let Some(listed) = b.browser.poll() {
                ctx.request_repaint();
                b.loading = false;
                match listed {
                    Ok(l) => {
                        if d.remote_path == b.field {
                            d.remote_path = match &l.file {
                                Some(file) => remote::join(&l.path, file),
                                None => l.path.clone(),
                            };
                        }
                        b.show(l);
                    }
                    Err(e) => match e.downcast::<remote::UnknownHost>() {
                        Ok(host) => {
                            let Some(b) = d.browse.take() else {
                                return;
                            };
                            self.host_prompt = Some(HostPrompt {
                                host,
                                target: d.target,
                                conn: b.conn.clone(),
                                remote_path: b.asked.clone(),
                                also: Vec::new(),
                                dialog: Some(d),
                                browse: true,
                            });
                            return;
                        }
                        Err(e) => b.error = Some(format!("{e:#}")),
                    },
                }
            }
        }
        if let Some(b) = &mut d.browse {
            b.pump();
        }
        if d.browse.as_ref().is_some_and(|b| b.busy()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let needs_password = matches!(d.target, RemoteTarget::Compare(_))
            && d.sign_in() == SignIn::Password
            && d.password.is_empty();
        // *Connect* needs no remote path: without one it lists the server to choose from.
        let ready = conn.is_some() && !needs_password;
        let (mut toggle_browse, mut go, mut pick, mut fetch_now) = (false, None, None, None);
        let mut compare = None;
        let mut items = None;
        // Whether an address in the host field was just taken apart into the other fields.
        let mut split = false;
        // The chooser takes the dialog's place while it is shown.
        if let Some(b) = &mut d.browse {
            let ask = remote_chooser(ctx, b, &d.remote_path, self.ask.is_none());
            (go, pick, fetch_now) = (ask.go, ask.pick, ask.fetch);
            compare = ask.compare.filter(|paths| paths.len() > 1);
            items = ask.items.filter(|(_, rels)| !rels.is_empty());
            if ask.cancel {
                pick = Some(b.before.clone());
            }
            toggle_browse = ask.cancel || ask.accept;
            connect = ask.accept && d.fetch_chosen;
        } else {
            // The keyboard starts in the first field left to fill in: the host, or for a
            // server filled in already, what signs in to it.
            let focus = std::mem::take(&mut d.focus).then(|| {
                if d.host.trim().is_empty() {
                    0
                } else {
                    match d.sign_in() {
                        SignIn::Password => 1,
                        SignIn::Key => 2,
                        SignIn::Agent => 3,
                    }
                }
            });
            let modal =
                widgets::modal(ctx, egui::Id::unique("remote_connect_dialog")).show(ctx, |ui| {
                    widgets::fixed_dialog(ui, widgets::dialog_size::LARGE);
                    let covered = egui::Popup::is_any_open(ui.ctx());
                    let keys = (!covered).then(|| widgets::DialogKeys::begin(ui));
                    let moved = keys.as_ref().is_some_and(widgets::DialogKeys::moved);
                    if widgets::dialog_title(ui, &plain(tr("menu.open_remote"))) {
                        cancel = true;
                    }
                    let mut host_r = None;
                    // Light step strip: Host → Sign in → Path.
                    ui.horizontal(|ui| {
                        let host_done = !d.host.trim().is_empty();
                        let signed = match d.sign_in() {
                            SignIn::Password => !d.password.is_empty() || !d.user.trim().is_empty(),
                            SignIn::Key => !d.key_path.trim().is_empty(),
                            SignIn::Agent => true,
                        };
                        let step = |ui: &mut egui::Ui, label: &str, on: bool| {
                            let color = if on { pal(ui).accent } else { pal(ui).text_dim };
                            ui.label(
                                egui::RichText::new(label)
                                    .size(theme::size::caption())
                                    .color(color),
                            );
                        };
                        step(ui, tr("remote.step_host"), true);
                        ui.label(egui::RichText::new("→").color(pal(ui).text_dim));
                        step(ui, tr("remote.step_sign_in"), host_done);
                        ui.label(egui::RichText::new("→").color(pal(ui).text_dim));
                        step(ui, tr("remote.step_path"), host_done && signed);
                    });
                    ui.add_space(widgets::SECTION_GAP);
                    if let Some(note) = d.note {
                        ui.horizontal_top(|ui| {
                            widgets::inline_icon(ui, Icon::Help, pal(ui).text_dim);
                            ui.add(egui::Label::new(tr(note)).wrap());
                        });
                        ui.add_space(widgets::SECTION_GAP);
                    }
                    egui::Grid::new("remote_grid")
                        .num_columns(2)
                        .spacing(widgets::FORM_SPACING)
                        .show(ui, |ui| {
                            // The servers connected to before: picking one fills in everything but
                            // its password or passphrase.
                            if !self.cfg.recent_remotes.is_empty() {
                                let at = d.recent(&self.cfg.recent_remotes);
                                let caption = ui.label(tr("label.recent")).id;
                                widgets::button_row(ui, |ui| {
                                    let shown = at.map_or_else(String::new, |i| {
                                        self.cfg.recent_remotes[i].label()
                                    });
                                    let mut picked = None;
                                    egui::ComboBox::from_id_salt("remote_recent")
                                        .icon(widgets::combo_chevron)
                                        .selected_text(shown)
                                        .width(widgets::field_width(
                                            ui,
                                            REMOTE_FIELD - icon_trailing(ui),
                                            icon_trailing(ui),
                                        ))
                                        .truncate()
                                        .show_ui(ui, |ui| {
                                            for (i, r) in self.cfg.recent_remotes.iter().enumerate()
                                            {
                                                if widgets::combo_row(ui, at == Some(i), &r.label())
                                                    .clicked()
                                                {
                                                    picked = Some(i);
                                                }
                                            }
                                        })
                                        .response
                                        .labelled_by(caption);
                                    if let Some(i) = picked {
                                        d.fill(&self.cfg.recent_remotes[i]);
                                    }
                                    if widgets::icon_button_enabled(
                                        ui,
                                        at.is_some(),
                                        Icon::Close,
                                        tr("start.recent_remove"),
                                    )
                                    .clicked()
                                    {
                                        if let Some(i) = at {
                                            self.cfg.recent_remotes.remove(i);
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                            let caption = ui.label(tr("label.remote_protocol")).id;
                            let mut protocol = d.protocol;
                            egui::ComboBox::from_id_salt("remote_protocol")
                                .icon(widgets::combo_chevron)
                                .selected_text(protocol_name(protocol))
                                .width(widgets::field_width(ui, REMOTE_FIELD, 0.0))
                                .show_ui(ui, |ui| {
                                    for p in remote::Protocol::ALL {
                                        widgets::combo_value(
                                            ui,
                                            &mut protocol,
                                            p,
                                            protocol_name(p),
                                        );
                                    }
                                })
                                .response
                                .labelled_by(caption);
                            if protocol != d.protocol {
                                d.set_protocol(protocol);
                            }
                            ui.end_row();
                            let caption = ui.label(tr("label.remote_host")).id;
                            ui.horizontal(|ui| {
                                // Room for the largest port, 65535, at the interface's size.
                                let text_w = |ui: &egui::Ui, text: &str| {
                                    ui.painter()
                                        .layout_no_wrap(
                                            text.into(),
                                            egui::TextStyle::Body.resolve(ui.style()),
                                            egui::Color32::PLACEHOLDER,
                                        )
                                        .size()
                                        .x
                                };
                                let port_w = text_w(ui, "65535") + 24.0;
                                let trailing = text_w(ui, tr("label.remote_port"))
                                    + port_w
                                    + 2.0 * ui.spacing().item_spacing.x;
                                // The host and the port together are as wide as a field.
                                let host_w =
                                    widgets::field_width(ui, REMOTE_FIELD - trailing, trailing);
                                let host = ui
                                    .add(
                                        egui::TextEdit::singleline(&mut d.host)
                                            .hint_text("example.com")
                                            .desired_width(host_w),
                                    )
                                    .labelled_by(caption);
                                if focus == Some(0) {
                                    host.request_focus();
                                }
                                if host.lost_focus() && d.split_host() {
                                    split = true;
                                }
                                host_r = Some(host);
                                let caption = ui.label(tr("label.remote_port")).id;
                                ui.add(
                                    egui::TextEdit::singleline(&mut d.port).desired_width(port_w),
                                )
                                .labelled_by(caption);
                            });
                            ui.end_row();
                            let caption = ui.label(tr("label.remote_user")).id;
                            let user_w = widgets::field_width(ui, REMOTE_FIELD, 0.0);
                            ui.add(egui::TextEdit::singleline(&mut d.user).desired_width(user_w))
                                .labelled_by(caption);
                            ui.end_row();
                            if !d.protocol.is_ftp() {
                                ui.label(tr("label.remote_auth"));
                                widgets::segmented(
                                    ui,
                                    &mut d.sign_in,
                                    &[
                                        (SignIn::Password, tr("label.remote_password")),
                                        (SignIn::Key, tr("label.remote_key")),
                                        (SignIn::Agent, tr("label.remote_agent")),
                                    ],
                                );
                                ui.end_row();
                            }
                            if d.sign_in() == SignIn::Agent {
                                ui.label("");
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(tr("msg.remote_agent_hint")).weak(),
                                    )
                                    .wrap(),
                                );
                                ui.end_row();
                            } else if d.sign_in() == SignIn::Key {
                                let caption = ui.label(tr("label.remote_key_path")).id;
                                widgets::button_row(ui, |ui| {
                                    let w = widgets::field_width(
                                        ui,
                                        REMOTE_FIELD - icon_trailing(ui),
                                        icon_trailing(ui),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut d.key_path)
                                            .desired_width(w),
                                    )
                                    .labelled_by(caption);
                                    if widgets::icon_button(ui, Icon::File, tr("btn.browse_file"))
                                        .clicked()
                                    {
                                        if let Some(p) = rfd::FileDialog::new().ask_file() {
                                            d.key_path = p.display().to_string();
                                        }
                                    }
                                });
                                ui.end_row();
                                let caption = ui.label(tr("label.remote_passphrase")).id;
                                let width = widgets::field_width(ui, REMOTE_FIELD, 0.0);
                                let passphrase = ui
                                    .add(
                                        egui::TextEdit::singleline(&mut d.passphrase)
                                            .password(true)
                                            .desired_width(width),
                                    )
                                    .labelled_by(caption);
                                if focus == Some(2) {
                                    passphrase.request_focus();
                                }
                                ui.end_row();
                            } else {
                                let caption = ui.label(tr("label.remote_password")).id;
                                let sftp = d.protocol == remote::Protocol::Sftp;
                                let mut edit = egui::TextEdit::singleline(&mut d.password)
                                    .password(!sftp || !d.show_password)
                                    .desired_width(widgets::field_width(ui, REMOTE_FIELD, 0.0));
                                if sftp {
                                    edit = edit.margin(path_field_margin(ui));
                                }
                                let field = ui.add(edit).labelled_by(caption);
                                if focus == Some(1) {
                                    field.request_focus();
                                }
                                if sftp {
                                    let (icon, label) = if d.show_password {
                                        (Icon::EyeOff, tr("label.hide_remote_password"))
                                    } else {
                                        (Icon::Eye, tr("label.show_remote_password"))
                                    };
                                    let icon_rect = path_status_rect(field.rect);
                                    let hit = icon_rect.expand(4.0).intersect(field.rect);
                                    let toggle = ui
                                        .interact(hit, field.id.with("visibility"), Sense::click())
                                        .on_hover_text(label)
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    toggle.widget_info(|| {
                                        egui::WidgetInfo::labeled(egui::Role::Button, true, label)
                                    });
                                    let colors = pal(ui);
                                    if toggle.hovered() {
                                        ui.painter().rect_filled(
                                            hit,
                                            theme::radius::XS,
                                            colors.item_hover,
                                        );
                                    }
                                    crate::ui::icons::paint(
                                        ui.painter(),
                                        icon_rect,
                                        icon,
                                        if toggle.hovered() {
                                            colors.text
                                        } else {
                                            colors.text_dim
                                        },
                                    );
                                    widgets::focus_ring(ui, &toggle, hit, theme::radius::XS);
                                    if toggle.clicked() {
                                        d.show_password = !d.show_password;
                                    }
                                }
                                ui.end_row();
                            }
                            let caption = ui.label(tr("label.remote_path")).id;
                            widgets::button_row(ui, |ui| {
                                let w = widgets::field_width(
                                    ui,
                                    REMOTE_FIELD - icon_trailing(ui),
                                    icon_trailing(ui),
                                );
                                let path = ui
                                    .add(
                                        egui::TextEdit::singleline(&mut d.remote_path)
                                            .hint_text(tr("msg.remote_path_hint"))
                                            .desired_width(w),
                                    )
                                    .labelled_by(caption);
                                if focus == Some(3) {
                                    path.request_focus();
                                }
                                if widgets::icon_button_enabled(
                                    ui,
                                    conn.is_some(),
                                    Icon::Folder,
                                    tr("btn.list_remote"),
                                )
                                .clicked()
                                {
                                    toggle_browse = true;
                                    d.fetch_chosen = false;
                                }
                            });
                            ui.end_row();
                        });
                    if d.protocol == remote::Protocol::Ftp {
                        ui.colored_label(ui.visuals().warn_fg_color, tr("msg.ftp_plain_warning"));
                    }
                    remote_advanced(ui, &mut d);
                    if d.protocol == remote::Protocol::Sftp {
                        widgets::checkbox(ui, &mut d.list_folder, tr("remote_compare.list_folder"))
                            .on_hover_text(tr("remote_compare.list_folder_tip"));
                    }
                    let mut ok_r = None;
                    let mut cancel_r = None;
                    widgets::dialog_footer(ui, |ui| {
                        let ok = ui
                            .add_enabled_ui(ready, |ui| {
                                widgets::primary_button(ui, tr("btn.connect"))
                            })
                            .inner;
                        if ok.clicked()
                            || (ready
                                && !moved
                                && !covered
                                && ui.input(|i| i.key_pressed(Key::Enter)))
                        {
                            connect = true;
                        }
                        let cancel_btn = widgets::secondary_button(ui, tr("btn.cancel"));
                        if cancel_btn.clicked()
                            || (!covered && ui.input(|i| i.key_pressed(Key::Escape)))
                        {
                            cancel = true;
                        }
                        ok_r = Some(ok);
                        cancel_r = Some(cancel_btn);
                    });
                    if let (Some(keys), Some(host), Some(ok), Some(cancel_btn)) =
                        (keys, host_r.as_ref(), ok_r.as_ref(), cancel_r.as_ref())
                    {
                        keys.end(ui.ctx(), &[host, ok, cancel_btn]);
                    }
                });
            if modal.should_close() {
                cancel = true;
            }
        }
        // The fields have just changed under an Enter that left the host field: it connects
        // once they are seen.
        connect &= !split;
        if connect && !cancel && d.browse.is_none() && d.remote_path.trim().is_empty() {
            // Nothing is named to fetch yet: the server's own folders are listed to choose it
            // from, and what is chosen there is fetched.
            connect = false;
            toggle_browse = conn.is_some();
            d.fetch_chosen = true;
        }
        if toggle_browse {
            d.browse = match (d.browse.take(), &conn) {
                (None, Some(c)) => Some(RemoteBrowse::start(c.clone(), &d.remote_path)),
                _ => None,
            };
        }
        if let (Some(path), Some(b)) = (go, &mut d.browse) {
            b.list(&path, &d.remote_path);
        }
        if let Some(path) = pick {
            d.remote_path = path;
        }
        if let Some(path) = fetch_now {
            d.remote_path = path;
            connect = true;
        }
        match conn {
            // What is selected in the chooser is fetched and compared; the chooser stays as
            // it is, to come back to if that fails or is stopped.
            // What is ticked is fetched together, as a copy of the folder shown holding only
            // that, for the path field; the chooser comes back if that fails or is stopped.
            Some(conn) if items.is_some() && !cancel => {
                let (base, rels) = items.unwrap_or_default();
                let target = d.target;
                self.open_remote(target, conn, base, rels, Some(d));
            }
            Some(conn) if compare.is_some() && !cancel => {
                let mut paths = compare.unwrap_or_default();
                let first = paths.remove(0);
                self.open_remote(RemoteTarget::Selected, conn, first, paths, Some(d));
            }
            Some(conn) if connect && !cancel && !d.remote_path.trim().is_empty() => {
                let remote_path = d.remote_path.trim().to_string();
                let target = d.target;
                self.open_remote(target, conn, remote_path, Vec::new(), Some(d));
            }
            _ if cancel => {
                // The start page's fields were being compared, not a dialog of the user's:
                // giving up on the connection comes back to the start page.
                if matches!(d.target, RemoteTarget::Compare(_))
                    && self.open_dlg.as_ref().is_some_and(|o| o.from_start)
                {
                    self.open_dlg = None;
                }
            }
            _ => self.remote_dlg = Some(d),
        }
    }

    /// A server's questions while signing in (see [`install_asker`]), one window at a time,
    /// in the order they came.
    fn ask_dialog(&mut self, ctx: &egui::Context) {
        let gone = |a: &AskRequest| a.gone.load(std::sync::atomic::Ordering::Relaxed);
        if self.ask.as_ref().is_some_and(gone) {
            self.ask = None;
        }
        while self.ask.is_none() {
            match self.asks.as_ref().and_then(|rx| rx.try_recv().ok()) {
                Some(a) if !gone(&a) => self.ask = Some(a),
                Some(_) => {}
                None => return,
            }
        }
        let Some(a) = &mut self.ask else {
            return;
        };
        let (mut ok, mut cancel) = (false, false);
        let modal = widgets::modal(ctx, egui::Id::unique("remote_ask_dialog")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::SMALL);
            let keys = widgets::DialogKeys::begin(ui);
            let moved = keys.moved();
            if widgets::dialog_title(ui, &plain(tr("label.remote_ask_title"))) {
                cancel = true;
            }
            ui.label(trf(
                "msg.remote_ask_server",
                &[("server", a.challenge.server.clone())],
            ));
            if !a.challenge.name.trim().is_empty() {
                ui.strong(a.challenge.name.trim());
            }
            if !a.challenge.instructions.trim().is_empty() {
                ui.label(a.challenge.instructions.trim());
            }
            ui.add_space(widgets::SECTION_GAP);
            let mut fields = Vec::new();
            egui::Grid::new("remote_ask_grid")
                .num_columns(2)
                .spacing(widgets::FORM_SPACING)
                .show(ui, |ui| {
                    let focus = std::mem::take(&mut a.focus);
                    for (i, (p, answer)) in
                        a.challenge.prompts.iter().zip(&mut a.answers).enumerate()
                    {
                        let caption = ui.label(p.text.trim()).id;
                        let width = widgets::field_width(ui, REMOTE_FIELD, 0.0);
                        let field = ui
                            .add(
                                egui::TextEdit::singleline(answer)
                                    .password(!p.echo)
                                    .desired_width(width),
                            )
                            .labelled_by(caption);
                        if focus && i == 0 {
                            field.request_focus();
                        }
                        fields.push(field);
                        ui.end_row();
                    }
                });
            let mut ok_r = None;
            let mut cancel_r = None;
            widgets::dialog_footer(ui, |ui| {
                let ok_btn = widgets::primary_button(ui, tr("btn.ok"));
                if ok_btn.clicked() || (!moved && ui.input(|i| i.key_pressed(Key::Enter))) {
                    ok = true;
                }
                let cancel_btn = widgets::secondary_button(ui, tr("btn.cancel"));
                if cancel_btn.clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    cancel = true;
                }
                ok_r = Some(ok_btn);
                cancel_r = Some(cancel_btn);
            });
            if let (Some(ok_btn), Some(cancel_btn)) = (ok_r.as_ref(), cancel_r.as_ref()) {
                let mut controls: Vec<&egui::Response> = fields.iter().collect();
                controls.push(ok_btn);
                controls.push(cancel_btn);
                keys.end(ui.ctx(), &controls);
            }
        });
        if modal.should_close() {
            cancel = true;
        }
        if ok || cancel {
            if let Some(mut a) = self.ask.take() {
                let answers = ok.then(|| {
                    std::mem::take(&mut a.answers)
                        .into_iter()
                        .map(zeroize::Zeroizing::new)
                        .collect()
                });
                // Zeroizing: wiped if the connection already stopped waiting and drops them.
                let _ = a.reply.send(answers);
            }
        }
    }

    /// Fetches `remote_path` over SFTP for `target`'s path field, authenticated as `conn`
    /// says. For [`RemoteTarget::Selected`], each path of `also` is fetched after it, to
    /// compare with it; for a path field, `also` names entries of the folder `remote_path`
    /// relative to it, fetched instead of all of it (see [`remote::fetch_selected`]). Read on another thread, as a server may be slow or not
    /// answer; `dialog` comes back if it fails or is stopped.
    fn open_remote(
        &mut self,
        target: RemoteTarget,
        conn: remote::RemoteConnection,
        remote_path: String,
        also: Vec<String>,
        dialog: Option<RemoteDialog>,
    ) {
        if let Some(old) = self.remote_load.take() {
            old.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (c, p, stop) = (conn.clone(), remote_path.clone(), cancel.clone());
        let more = also.clone();
        let selected = matches!(target, RemoteTarget::Selected);
        // What the comparison will leave out of a folder is not fetched (see
        // `remote::fetch_leaving_out`); the manifest notes the filter.
        let spec = self.comparison_filter(target);
        let filter = Some(FileFilter::resolve(&spec, &self.named_filters))
            .filter(FileFilter::excludes_anything);
        // Nor the subfolders of a comparison without them: only whether each is there.
        let subfolders = self.comparison_recursive(target);
        let mode = if conn.protocol == remote::Protocol::Sftp
            && dialog.as_ref().is_some_and(|d| d.list_folder)
        {
            remote::FetchMode::ListFolder
        } else {
            remote::FetchMode::Complete
        };
        // Tests stand in for the network with a thread-local fake server (see
        // `remote::fake`), so a fetch for one runs on this thread rather than a spawned one,
        // which would not see it.
        #[cfg(test)]
        let on_this_thread = remote::fake::installed();
        #[cfg(not(test))]
        let on_this_thread = false;
        let progress = std::sync::Arc::<remote::Progress>::default();
        let counted = progress.clone();
        let fetch = move || {
            let fetched = remote::with_progress(&counted, || {
                let fetched = if !selected && !more.is_empty() {
                    remote::fetch_selected(&c, &p, &more, &stop, filter.as_ref()).map(|f| vec![f])
                } else {
                    std::iter::once(&p)
                        .chain(&more)
                        .map(|path| {
                            let scope = remote::FetchScope {
                                filter: filter.as_ref(),
                                subfolders,
                            };
                            remote::fetch_leaving_out(&c, path, &stop, mode, scope)
                        })
                        .collect::<anyhow::Result<Vec<_>>>()
                };
                fetched.map(|mut fetched| {
                    if filter.is_some() {
                        for m in fetched.iter_mut().filter_map(|f| f.manifest.as_mut()) {
                            m.filter = Some(spec.clone());
                        }
                    }
                    fetched
                })
            });
            let _ = tx.send(fetched);
        };
        if on_this_thread {
            fetch();
        } else {
            std::thread::spawn(fetch);
        }
        self.remote_load = Some(RemoteLoad {
            target,
            conn,
            remote_path,
            also,
            rx,
            cancel,
            progress,
            started: std::time::Instant::now(),
            dialog,
        });
    }

    /// Shows that a file or folder is being fetched over SFTP, with a button to stop, and
    /// fills in its path field once it is done.
    fn remote_load_dialog(&mut self, ctx: &egui::Context) {
        let Some(load) = self.remote_load.take() else {
            return;
        };
        let result = match load.rx.try_recv() {
            Ok(r) => Some(r),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("{}", tr("status.error"))))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
        };
        let Some(result) = result else {
            let mut label = remote::label(&load.conn, &load.remote_path);
            // More paths fetched to compare with it, or the entries of the folder fetched.
            match load.also.len() {
                0 => {}
                n if matches!(load.target, RemoteTarget::Selected) => {
                    label = format!("{label}  (+{n})");
                }
                n => {
                    label = format!(
                        "{label}  ({})",
                        trf("msg.remote_selected_count", &[("count", n.to_string())])
                    )
                }
            }
            let mut stop = false;
            widgets::modal(ctx, egui::Id::unique("remote_load_dialog")).show(ctx, |ui| {
                widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
                widgets::dialog_heading(ui, tr("open.title"));
                // What is going on: reaching the server, then fetching from it; and how far
                // that is: the bytes and entries read, when there are any, and the seconds.
                let relaxed = std::sync::atomic::Ordering::Relaxed;
                let stage = if load.progress.connected.load(relaxed) {
                    trf("msg.fetching_remote", &[("name", label)])
                } else {
                    let server = remote::label(&load.conn, "/");
                    let server = server.trim_end_matches('/').to_string();
                    trf("msg.remote_connecting", &[("server", server)])
                };
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add(egui::Label::new(stage).wrap());
                });
                let (bytes, entries) = (
                    load.progress.bytes.load(relaxed),
                    load.progress.entries.load(relaxed),
                );
                let mut parts = Vec::new();
                if bytes > 0 {
                    parts.push(report::fmt_size(Some(bytes)));
                }
                if entries > 1 {
                    parts.push(trf(
                        "remote_compare.entries",
                        &[("count", entries.to_string())],
                    ));
                }
                parts.push(format!("{} s", load.started.elapsed().as_secs()));
                ui.weak(parts.join("  ·  "));
                widgets::dialog_footer(ui, |ui| {
                    if widgets::secondary_button(ui, tr("btn.cancel")).clicked()
                        || ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        stop = true;
                    }
                });
            });
            if stop {
                load.cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            self.remote_load = Some(load);
            return;
        };
        let stopped = load.cancel.load(std::sync::atomic::Ordering::Relaxed);
        match result {
            Ok(fetched) if !stopped => {
                let mut conn = load.conn;
                if matches!(conn.auth, remote::Auth::AgentKeysOnly) {
                    conn.auth = remote::Auth::Agent;
                }
                self.cfg.add_recent_remote(recent_remote(&conn));
                let mut paths = load.also;
                paths.insert(0, load.remote_path);
                if matches!(load.target, RemoteTarget::Selected) {
                    self.compare_remote_selection(conn, paths, fetched, load.dialog);
                } else if let (Some(path), Some(fetched)) =
                    (paths.into_iter().next(), fetched.into_iter().next())
                {
                    self.use_remote_fetch(load.target, conn, path, fetched);
                }
            }
            Ok(_) => self.remote_dlg = load.dialog,
            Err(e) => match e.downcast::<remote::UnknownHost>() {
                Ok(host) if !stopped => {
                    self.host_prompt = Some(HostPrompt {
                        host,
                        target: load.target,
                        conn: load.conn,
                        remote_path: load.remote_path,
                        also: load.also,
                        dialog: load.dialog,
                        browse: false,
                    });
                }
                Ok(_) => self.remote_dlg = load.dialog,
                Err(e) => {
                    let mut dialog = load.dialog;
                    if stopped {
                    } else if e.is::<remote::KeyAuthFailed>() {
                        // No keys signed in to a typed address: the dialog asks how to, and
                        // says why it is there.
                        if let Some(d) = &mut dialog {
                            d.note = Some("msg.remote_keys_failed");
                            d.focus = true;
                        }
                    } else {
                        self.error(format!("{e:#}"));
                    }
                    self.remote_dlg = dialog;
                }
            },
        }
    }

    /// Asks whether to trust a server this program has not connected to before, showing its
    /// key's fingerprint to check against the real one; fetches again if so.
    fn host_prompt_dialog(&mut self, ctx: &egui::Context) {
        let Some(p) = self.host_prompt.take() else {
            return;
        };
        let (mut trust, mut cancel) = (false, false);
        let modal = widgets::modal(ctx, egui::Id::unique("host_prompt")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
            widgets::dialog_heading(ui, tr("dlg.unknown_host"));
            ui.label(if p.host.key_type == tr("label.tls_certificate") {
                trf(
                    "msg.ftps_unknown_cert",
                    &[("server", p.host.server.clone())],
                )
            } else {
                trf(
                    "msg.sftp_unknown_host",
                    &[
                        ("server", p.host.server.clone()),
                        ("type", p.host.key_type.clone()),
                    ],
                )
            });
            ui.add(egui::Label::new(
                egui::RichText::new(&p.host.fingerprint).monospace(),
            ));
            if let Some(file) = &p.host.differs_from {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    trf(
                        "msg.sftp_ssh_mismatch",
                        &[("file", file.display().to_string())],
                    ),
                );
            }
            widgets::dialog_footer(ui, |ui| {
                if widgets::primary_button(ui, tr("btn.trust_connect")).clicked() {
                    trust = true;
                }
                if widgets::secondary_button(ui, tr("btn.cancel")).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    cancel = true;
                }
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        if trust {
            match remote::trust_host(&p.host) {
                Ok(()) if p.browse => {
                    self.remote_dlg = p.dialog.map(|mut d| {
                        let mut b = RemoteBrowse::start(p.conn, &p.remote_path);
                        b.field = d.remote_path.clone();
                        b.before = d.remote_path.clone();
                        d.browse = Some(b);
                        d
                    });
                }
                Ok(()) => self.open_remote(p.target, p.conn, p.remote_path, p.also, p.dialog),
                Err(e) => {
                    self.error(format!("{e:#}"));
                    self.remote_dlg = p.dialog;
                }
            }
        } else if cancel {
            self.remote_dlg = p.dialog;
        } else {
            self.host_prompt = Some(p);
        }
    }

    /// Whether the comparison that a fetch for `target` is for includes subfolders: as the Open
    /// dialog says, or else as the folder options do.
    fn comparison_recursive(&self, target: RemoteTarget) -> bool {
        match target {
            RemoteTarget::Open(_) | RemoteTarget::Compare(_) => self.open_dlg.as_ref(),
            RemoteTarget::Start(_) | RemoteTarget::Selected => None,
        }
        .map_or(self.cfg.folder.recursive, |d| d.recursive)
    }

    /// The filter the comparison that a fetch for `target` is for will use: the Open dialog's,
    /// or else the one chosen for the start page.
    fn comparison_filter(&self, target: RemoteTarget) -> String {
        match target {
            RemoteTarget::Open(_) | RemoteTarget::Compare(_) => self.open_dlg.as_ref(),
            RemoteTarget::Start(_) | RemoteTarget::Selected => None,
        }
        .map_or_else(|| self.cfg.filter.clone(), |d| d.filter.clone())
    }

    /// Fills in the path field a fetch over SFTP was started for, and remembers the fetch to
    /// claim once a tab opens with that path (see [`PendingRemote`]).
    fn use_remote_fetch(
        &mut self,
        target: RemoteTarget,
        conn: remote::RemoteConnection,
        remote_path: String,
        fetched: remote::Fetched,
    ) {
        let shown = fetched.local.display().to_string();
        // A fetch that fills the last empty field of the start page leaves nothing to do
        // there but compare, so it does. A field that held a path already is only replaced:
        // the other one may be left from an earlier comparison.
        let mut compare = false;
        match target {
            RemoteTarget::Start(s) => {
                let slots: &[usize] = if self.start_three_way {
                    &[0, 1, 2]
                } else {
                    &[0, 2]
                };
                compare = self.start_paths[s].trim().is_empty()
                    && slots
                        .iter()
                        .all(|&o| o == s || !self.start_paths[o].trim().is_empty());
                self.start_fetched[s] = Some(shown.clone());
                self.start_paths[s] = shown;
            }
            RemoteTarget::Open(s) | RemoteTarget::Compare(s) => {
                let mut d = self
                    .open_dlg
                    .take()
                    .unwrap_or_else(|| self.new_open_dialog(None));
                d.paths[s] = shown;
                self.open_dlg = Some(d);
            }
            RemoteTarget::Selected => {}
        }
        self.stage_fetch(conn, remote_path, fetched);
        if matches!(target, RemoteTarget::Compare(_)) {
            let d = self.open_dlg.take().expect("comparison form");
            self.submit_open(d);
        } else if compare {
            self.submit_start();
        }
    }

    /// Compares with each other what was selected in the remote chooser's list: `fetched`,
    /// from `paths` over `conn`, in the order they were listed. No path field is filled in,
    /// and a comparison form left open is not needed any more. If they cannot be compared
    /// after all (a link selected with files turned out to be a folder, say), `dialog` comes
    /// back with its chooser, saying why, and the copies fetched are let go.
    fn compare_remote_selection(
        &mut self,
        conn: remote::RemoteConnection,
        paths: Vec<String>,
        fetched: Vec<remote::Fetched>,
        dialog: Option<RemoteDialog>,
    ) {
        // A link is known for a file or a folder only once it is fetched.
        let folders = fetched.iter().filter(|f| f.is_dir).count();
        if folders > 0 && folders < fetched.len() {
            self.remote_dlg = dialog;
            let count = ("count", fetched.len().to_string());
            self.error(trf("msg.remote_select_mixed", &[count]));
            return;
        }
        let mut local = Vec::with_capacity(paths.len());
        let mut descriptions = Vec::with_capacity(paths.len());
        for (path, fetched) in paths.into_iter().zip(fetched) {
            local.push(fetched.local.clone());
            descriptions.push(Some(remote::label(&conn, &path)));
            self.stage_fetch(conn.clone(), path, fetched);
        }
        let form = self.open_dlg.take();
        let request = OpenRequest {
            paths: local.clone(),
            descriptions,
            ..Default::default()
        };
        if let Opened::Failed(e) = self.open_quietly(request, None) {
            self.pending_remote.retain(|p| !local.contains(&p.local));
            self.open_dlg = form;
            self.remote_dlg = dialog;
            self.error(e);
        }
    }

    /// Remembers `fetched`, from `remote_path` over `conn`, to claim once a tab opens with its
    /// local copy (see [`PendingRemote`]).
    fn stage_fetch(
        &mut self,
        conn: remote::RemoteConnection,
        remote_path: String,
        fetched: remote::Fetched,
    ) {
        let remote::Fetched {
            temp,
            local,
            is_dir,
            stamp,
            manifest,
        } = fetched;
        let sent = if is_dir { None } else { file_hash(&local) };
        let list_folder = is_dir && manifest.is_none();
        self.pending_remote.push(PendingRemote {
            local,
            temp: std::sync::Arc::new(temp),
            list_folder,
            file: RemoteFile {
                conn,
                remote_path,
                manifest,
                stamp,
                sent,
                pending: false,
            },
        });
    }

    fn open_live_remote_folder(&mut self, req: &OpenRequest) -> anyhow::Result<bool> {
        use crate::core::remote_compare::Side;

        let pending = |path: &Path| self.pending_remote.iter().find(|p| p.local == path);
        if !req
            .paths
            .iter()
            .any(|p| pending(p).is_some_and(|p| p.list_folder))
        {
            return Ok(false);
        }
        // Two folders, or three, each listed or local.
        anyhow::ensure!(
            matches!(req.paths.len(), 2 | 3) && req.kind.is_none(),
            "{}",
            tr("remote_compare.two_folders")
        );
        let mut sides = Vec::with_capacity(req.paths.len());
        for path in &req.paths {
            if let Some(p) = pending(path) {
                anyhow::ensure!(p.list_folder, "{}", tr("remote_compare.two_folders"));
                sides.push(Side::Sftp(
                    std::sync::Arc::new(p.file.conn.clone()),
                    p.file.remote_path.clone(),
                ));
            } else {
                anyhow::ensure!(
                    path.is_dir() && !self.is_staged(path),
                    "{}",
                    tr("remote_compare.two_folders")
                );
                sides.push(Side::Local(path.clone()));
            }
        }
        let mut options = self.cfg.folder.clone();
        if let Some(recursive) = req.recursive {
            options.recursive = recursive;
        }
        if let Some(method) = req.method {
            options.method = method;
        }
        let view = super::remote_folder::RemoteFolder::new(
            sides,
            req.filter
                .clone()
                .unwrap_or_else(|| self.cfg.filter.clone()),
            options,
            (0..req.paths.len())
                .map(|side| req.read_only.get(side).copied().unwrap_or(false))
                .collect(),
            req.rules.clone().unwrap_or_else(|| self.cfg.rules.clone()),
            &self.named_filters,
        );
        // A listing-only path is a token for the form. Once claimed, no empty local
        // directory or duplicate credentials need to stay in the form.
        for path in &mut self.start_paths {
            let local = Path::new(path);
            if req.paths.iter().any(|p| p == local)
                && self
                    .pending_remote
                    .iter()
                    .any(|p| p.list_folder && p.local == local)
            {
                path.clear();
            }
        }
        self.pending_remote
            .retain(|p| !p.list_folder || !req.paths.contains(&p.local));
        self.push_tab(Content::RemoteFolder(Box::new(view)), Vec::new());
        Ok(true)
    }

    fn open_live_remote_files(&mut self, request: super::remote_folder::OpenFiles) {
        let parent = self.tabs[self.active].id;
        if let Some(i) = self.tabs.iter().position(|tab| {
            tab.live_folder_origin
                .as_ref()
                .is_some_and(|(folder, path)| *folder == parent && path == &request.path)
        }) {
            self.activate_tab(i);
            return;
        }
        let count = self.tabs.len();
        let mut paths = Vec::with_capacity(request.files.len());
        let mut descriptions = Vec::with_capacity(request.files.len());
        for file in request.files {
            paths.push(file.path);
            descriptions.push(file.fetched.map(|(conn, path, fetched)| {
                let description = remote::label(&conn, &path);
                self.stage_fetch(conn, path, fetched);
                description
            }));
        }
        self.open(OpenRequest {
            paths,
            descriptions,
            read_only: request.read_only,
            rules: Some(request.rules),
            skip_recent: true,
            ..Default::default()
        });
        if self.tabs.len() > count {
            self.tabs.last_mut().unwrap().live_folder_origin = Some((parent, request.path));
        }
    }

    /// Whether a text comparison of `paths` opens on another thread: plain files (no unpacker,
    /// none missing, no compare rules, table matching, output file or frozen options) that are
    /// together at least [`Self::background_open_bytes`], unless the caller waits for the tab.
    fn opens_in_background(&self, req: &OpenRequest, paths: &[PathBuf], missing: &[bool]) -> bool {
        let plain = !req.wait
            && req.table.is_none()
            && req.rules.is_none()
            && req.snapshot_options.is_none()
            && req.output.is_none()
            && !missing.iter().any(|&m| m)
            && paths
                .iter()
                .all(|p| unpacker::find(&self.cfg.comparison_options(), p).is_none());
        let size: u64 = paths
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .sum();
        plain && size >= self.background_open_bytes
    }

    /// Loads and compares `paths` on another thread; [`Self::opening_progress`] shows it with a
    /// *Cancel* button and opens its tab when it is done. Cancelling stops the reading and the
    /// comparison at their next check, within a fraction of a second, and drops what they made.
    fn start_background_open(
        &mut self,
        req: &OpenRequest,
        paths: Vec<PathBuf>,
        source: Vec<PathBuf>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (stop, cfg) = (cancel.clone(), self.cfg.clone());
        let read_only = req.read_only.clone();
        let descriptions = req.descriptions.clone();
        let names = paths
            .iter()
            .map(|p| {
                p.file_name().map_or_else(
                    || p.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            })
            .collect::<Vec<_>>()
            .join(" ↔ ");
        let job_paths = paths.clone();
        let job_descriptions = descriptions.clone();
        std::thread::spawn(move || {
            let made = crate::core::cancel::run(stop, || -> anyhow::Result<Made> {
                let mut docs = Vec::new();
                for (i, p) in job_paths.iter().enumerate() {
                    let mut d = text::load_doc(p, None)?;
                    if let Some(Some(desc)) = job_descriptions.get(i) {
                        d.description = Some(desc.clone());
                    }
                    if read_only.get(i).copied().unwrap_or(false) {
                        d.read_only = true;
                    }
                    docs.push(d);
                    crate::core::cancel::check();
                }
                Ok(Made::Text(Box::new(TextView::new(docs, &cfg))))
            });
            let _ = tx.send(made);
        });
        self.next_open += 1;
        let (temps, remote) = self.take_pending_remote(&source);
        self.opening.push(PendingOpen {
            id: self.next_open,
            names,
            started: std::time::Instant::now(),
            rx,
            cancel,
            source,
            descriptions,
            recent: None,
            pins: [None, None],
            archives: None,
            temps,
            remote,
            from_folder: None,
        });
    }

    /// Unpacks the archives `paths` on another thread, to compare them as folders once done
    /// (see [`Self::opening_progress`]), with a *Cancel* button meanwhile: a large archive can
    /// take minutes. The passwords given for them are taken now, as they are forgotten once
    /// this open returns.
    fn start_archive_open(&mut self, req: &OpenRequest, paths: Vec<PathBuf>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let names = paths
            .iter()
            .map(|p| {
                p.file_name().map_or_else(
                    || p.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            })
            .collect::<Vec<_>>()
            .join(" ↔ ");
        let jobs: Vec<(PathBuf, Option<archive::GivenPassword>)> = paths
            .iter()
            .map(|p| (p.clone(), archive::given_password(p)))
            .collect();
        let stop = cancel.clone();
        std::thread::spawn(move || {
            let made = crate::core::cancel::run(stop, || -> anyhow::Result<Made> {
                let mut temps = Vec::new();
                for (p, password) in jobs {
                    temps.push(archive::extract_to_temp_with(&p, password)?);
                }
                Ok(Made::Archives(temps))
            });
            let _ = tx.send(made);
        });
        self.next_open += 1;
        let mut retry = req.clone();
        retry.paths = paths;
        self.opening.push(PendingOpen {
            id: self.next_open,
            names,
            started: std::time::Instant::now(),
            rx,
            cancel,
            source: Vec::new(),
            descriptions: req.descriptions.clone(),
            recent: None,
            pins: [None, None],
            archives: Some(retry),
            temps: Vec::new(),
            remote: Vec::new(),
            from_folder: None,
        });
    }

    /// Gives `temps` and `remote` to what an open just started made: its tab, or the open still
    /// running on another thread, which hands them to its tab.
    fn give_staged(
        &mut self,
        (tabs, opening): (usize, usize),
        temps: Vec<std::sync::Arc<tempfile::TempDir>>,
        remote: Vec<Option<RemoteFile>>,
    ) {
        let (to_temps, to_remote) = if self.tabs.len() > tabs {
            let t = self.tabs.last_mut().unwrap();
            (&mut t.temps, &mut t.remote)
        } else if self.opening.len() > opening {
            let o = self.opening.last_mut().unwrap();
            (&mut o.temps, &mut o.remote)
        } else {
            return;
        };
        to_temps.extend(temps);
        to_remote.resize(remote.len().max(to_remote.len()), None);
        for (slot, r) in to_remote.iter_mut().zip(remote) {
            if slot.is_none() {
                *slot = r;
            }
        }
    }

    /// Cancels the comparison being opened with `id`; nothing it sends afterwards is used.
    fn cancel_open(&mut self, id: u64) {
        if let Some(at) = self.opening.iter().position(|o| o.id == id) {
            let o = self.opening.remove(at);
            o.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            self.push_toast(trf("open.cancelled", &[("name", o.names)]), false, None);
        }
    }

    /// Opens the tabs of the comparisons finished on other threads, and shows the ones still
    /// running, each with how long it has run and a *Cancel* button. The window is not modal:
    /// the other tabs stay usable meanwhile.
    fn opening_progress(&mut self, ctx: &egui::Context) {
        let mut done = Vec::new();
        for (k, o) in self.opening.iter().enumerate() {
            match o.rx.try_recv() {
                Ok(r) => done.push((k, r)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    done.push((k, Some(Err(anyhow::anyhow!("{}", tr("status.error"))))));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        for (k, result) in done.into_iter().rev() {
            let o = self.opening.remove(k);
            if let Some(req) = o.archives {
                match result {
                    Some(Ok(Made::Archives(temps))) => {
                        // Compared by the open that started this, now with the folders.
                        self.extracted = Some((req.paths.clone(), temps));
                        let before = (self.tabs.len(), self.opening.len());
                        let opened = self.open_quietly(req, o.recent);
                        self.extracted = None;
                        // Staged copies handed to this open go to its tab, as for text.
                        self.give_staged(before, o.temps, o.remote);
                        // The archive's own folder compare: opened again from the same item,
                        // it comes back here.
                        if let (Some(from), true) = (&o.from_folder, self.tabs.len() > before.0) {
                            let item = (from.origin.folder, from.origin.rel.clone());
                            self.tabs.last_mut().unwrap().folder_item = Some(item);
                            self.finish_folder_file_pending(
                                from.origin.folder,
                                &from.origin.rel.clone(),
                            );
                        }
                        if let Opened::Failed(e) = opened {
                            self.error(e);
                        }
                    }
                    Some(Err(e)) => match e.downcast_ref::<archive::NeedsPassword>() {
                        Some(n) => {
                            self.archive_password = Some(ArchivePrompt {
                                archive: n.archive.clone(),
                                wrong: n.wrong,
                                req,
                                recent: o.recent,
                                password: Default::default(),
                                focus: true,
                                from_folder: o.from_folder,
                            });
                        }
                        None => self.error(format!("{e:#}")),
                    },
                    Some(Ok(Made::Text(_))) | None => {}
                }
                continue;
            }
            match result {
                Some(Ok(Made::Text(view))) => {
                    let opening = self.opening.len();
                    self.push_tab(Content::Text(*view), o.source);
                    self.tabs.last_mut().unwrap().descriptions = o.descriptions;
                    self.give_staged((self.tabs.len() - 1, opening), o.temps, o.remote);
                    // Read on another thread, it learns where it came from now, as it would
                    // have when opened at once.
                    if let Some(from) = o.from_folder {
                        let t = self.tabs.last_mut().unwrap();
                        if let Content::Text(view) = t.content.view_mut() {
                            let show_review = review_drawer_for(&from.review);
                            view.review_decision = Some(Box::new(from.review));
                            view.restore_review_cursor();
                            // Open the hunk review panel only when inspecting a reviewed file.
                            if show_review {
                                view.drawer_open = true;
                                view.drawer_tab = crate::ui::text_view::TextPanel::Review;
                            }
                        }
                        t.origin = Some(from.origin.clone());
                        t.temps.extend(from.temps.clone());
                        self.finish_folder_file_pending(from.origin.folder, &from.origin.rel);
                    }
                    if let Some(r) = o.recent {
                        self.remember_tab_recent(&r);
                        self.cfg.add_recent_compare(&r);
                        self.forget_closed_matching(&r);
                    }
                    self.remember_tab_pins(o.pins);
                }
                Some(Err(e)) => self.error(format!("{e:#}")),
                Some(Ok(Made::Archives(_))) | None => {}
            }
        }
        if self.opening.is_empty() {
            return;
        }
        let mut stop = None;
        // Background progress toast (not a blocking modal): same title weight as dialog_heading.
        widgets::dialog_window(ctx, tr("open.title"))
            .id(egui::Id::unique("opening_progress"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -40.0))
            .show(ctx, |ui| {
                widgets::dialog_heading(ui, tr("open.title"));
                for o in &self.opening {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        // Not a live region: its seconds would be read out every second.
                        let key = if o.archives.is_some() {
                            "open.unpacking"
                        } else {
                            "open.comparing"
                        };
                        ui.label(trf(
                            key,
                            &[
                                ("name", o.names.clone()),
                                ("secs", o.started.elapsed().as_secs().to_string()),
                            ],
                        ));
                        if widgets::secondary_button(ui, tr("btn.cancel")).clicked() {
                            stop = Some(o.id);
                        }
                    });
                }
            });
        if let Some(id) = stop {
            self.cancel_open(id);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// Shows that a revision is being read, with a button to stop, and opens its tab once read.
    fn rev_load_dialog(&mut self, ctx: &egui::Context) {
        let Some(load) = self.rev_load.take() else {
            return;
        };
        let result = match load.rx.try_recv() {
            Ok(r) => Some(r),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("{}", tr("status.error"))))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
        };
        let Some(result) = result else {
            let label = format!("{} @ {}", load.path.display(), load.rev);
            if widgets::progress_modal(
                ctx,
                egui::Id::unique("rev_load_dialog"),
                tr("open.title"),
                &trf("msg.reading_revision", &[("name", label)]),
                true,
            ) {
                load.cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            self.rev_load = Some(load);
            return;
        };
        let stopped = load.cancel.load(std::sync::atomic::Ordering::Relaxed);
        let shown = result.and_then(|(temp, copy)| {
            self.show_revision_with(&load.path, &load.rev, &load.settings, temp, copy)
        });
        if let Err(e) = shown {
            if !stopped {
                self.error(e.to_string());
            }
            self.git_dlg = load.dialog;
        }
    }

    /// The "Save as workspace..." dialog: a name for the open tabs, saved under
    /// [`Config::workspaces`] on confirm (see [`App::save_workspace`]).
    fn workspace_save_dialog(&mut self, ctx: &egui::Context) {
        if self.workspace_save_dlg.is_none() {
            return;
        }
        let savable = !self.session_tabs().is_empty();
        let Some((name, focus)) = &mut self.workspace_save_dlg else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        let empty = name.trim().is_empty() || !savable;
        let existing = self
            .cfg
            .workspaces
            .iter()
            .find(|w| w.is_named(name))
            .map(|w| w.name.clone());
        let modal =
            widgets::modal(ctx, egui::Id::unique("workspace_save_dialog")).show(ctx, |ui| {
                widgets::fixed_dialog(ui, widgets::dialog_size::SMALL);
                let keys = widgets::DialogKeys::begin(ui);
                let moved = keys.moved();
                if widgets::dialog_title(ui, &plain(tr("menu.save_workspace"))) {
                    cancel = true;
                }
                let field = ui
                    .add(
                        egui::TextEdit::singleline(name)
                            .char_limit(MAX_WORKSPACE_NAME)
                            .desired_width(f32::INFINITY)
                            .hint_text(tr("msg.workspace_name_hint")),
                    )
                    .accessible_name(tr("msg.workspace_name_hint"));
                if *focus {
                    field.request_focus();
                    *focus = false;
                }
                if !savable {
                    ui.label(tr("msg.workspace_nothing"));
                } else if let Some(existing) = &existing {
                    ui.label(trf("msg.workspace_exists", &[("name", existing.clone())]));
                }
                // Replacing a workspace takes a click on Replace, not just Enter.
                if !moved
                    && field.lost_focus()
                    && ui.input(|i| i.key_pressed(Key::Enter))
                    && !empty
                    && existing.is_none()
                {
                    save = true;
                }
                let mut ok_r = None;
                let mut cancel_r = None;
                widgets::dialog_footer(ui, |ui| {
                    let ok = ui
                        .add_enabled_ui(!empty, |ui| {
                            let label = if existing.is_some() {
                                tr("btn.replace")
                            } else {
                                tr("btn.save")
                            };
                            widgets::primary_button(ui, label)
                        })
                        .inner;
                    if ok.clicked() {
                        save = true;
                    }
                    let cancel_btn = widgets::secondary_button(ui, tr("btn.cancel"));
                    if cancel_btn.clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        cancel = true;
                    }
                    ok_r = Some(ok);
                    cancel_r = Some(cancel_btn);
                });
                if let (Some(ok), Some(cancel_btn)) = (ok_r.as_ref(), cancel_r.as_ref()) {
                    keys.end(ui.ctx(), &[&field, ok, cancel_btn]);
                }
            });
        if modal.should_close() {
            cancel = true;
        }
        if save {
            if let Some((name, _)) = self.workspace_save_dlg.take() {
                self.save_workspace(name.trim().to_string());
            }
        } else if cancel {
            self.workspace_save_dlg = None;
        }
    }

    /// The "Manage workspaces..." dialog: every saved workspace, each with a button to open or
    /// delete it. Fixed size so a single workspace does not collapse the window.
    fn manage_workspaces_dialog(&mut self, ctx: &egui::Context) {
        if !self.manage_workspaces {
            return;
        }
        let mut open = None;
        let mut delete = None;
        let mut close = false;
        // Room for several card rows even when only one workspace is saved.
        const LIST_HEIGHT: f32 = 240.0;
        let modal =
            widgets::modal(ctx, egui::Id::unique("manage_workspaces_dialog")).show(ctx, |ui| {
                widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
                if widgets::dialog_title_info(ui, &plain(tr("menu.manage_workspaces"))) {
                    close = true;
                }
                widgets::dialog_hint(ui, tr("workspaces.hint"));
                ui.add_space(widgets::SECTION_GAP);
                let p = pal(ui);
                if self.cfg.workspaces.is_empty() {
                    // Nothing to list: the note alone, not a tall empty list under it.
                    widgets::dialog_empty(ui, tr("workspaces.none"));
                } else {
                    let list_h = widgets::list_height(ui.ctx(), LIST_HEIGHT);
                    egui::ScrollArea::vertical()
                        .max_height(list_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_min_height(list_h);
                            ui.set_width(ui.available_width());
                            // Same row gap as the Settings navigation and search results.
                            ui.spacing_mut().item_spacing.y = f32::from(theme::space::XXS);
                            let list_w = ui.available_width();
                            let pad_x = f32::from(theme::space::CONTROL);
                            for (i, w) in self.cfg.workspaces.iter().enumerate() {
                                let tabs = w.tabs.len();
                                let hovered_id = ui.scope_id().with(("workspace_hover", i));
                                let hovered = ui
                                    .ctx()
                                    .data(|d| d.get_temp::<bool>(hovered_id))
                                    .unwrap_or(false);
                                let mut row_open = false;
                                let mut row_delete = false;
                                let mut trash_rect = egui::Rect::NOTHING;
                                // Flat row, the same face as a Settings result: control-size name,
                                // small detail, hover fill, no card border.
                                let row = egui::Frame::new()
                                    .fill(if hovered {
                                        p.item_hover
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    })
                                    .corner_radius(theme::radius::MD)
                                    .inner_margin(Margin::symmetric(
                                        theme::space::CONTROL,
                                        theme::space::XS,
                                    ))
                                    .show(ui, |ui| {
                                        ui.set_min_width((list_w - 2.0 * pad_x).max(1.0));
                                        widgets::button_row(ui, |ui| {
                                            widgets::inline_icon(
                                                ui,
                                                Icon::TabsHorizontal,
                                                p.text_dim,
                                            );
                                            let trash_slot = theme::icon_px(30.0);
                                            let text_w =
                                                (ui.available_width() - trash_slot).max(80.0);
                                            ui.vertical(|ui| {
                                                ui.set_width(text_w);
                                                ui.spacing_mut().item_spacing.y =
                                                    f32::from(theme::space::XXS);
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(&w.name).font(
                                                            FontId::proportional(
                                                                theme::size::control(),
                                                            ),
                                                        ),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.label(
                                                    egui::RichText::new(trf(
                                                        "workspaces.tabs",
                                                        &[("n", tabs.to_string())],
                                                    ))
                                                    .size(theme::size::small())
                                                    .color(p.text_dim),
                                                );
                                            });
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let trash = widgets::icon_button(
                                                        ui,
                                                        Icon::Trash,
                                                        tr(Cmd::DeleteWorkspace(i).label()),
                                                    );
                                                    trash_rect = trash.rect;
                                                    if trash.clicked() {
                                                        row_delete = true;
                                                    }
                                                },
                                            );
                                        });
                                    });
                                // Open hit target stops before Trash so the later interact cannot
                                // steal the delete click (egui gives input to the topmost widget).
                                let mut open_rect = row.response.rect;
                                if trash_rect.is_positive() {
                                    open_rect.max.x =
                                        trash_rect.min.x - f32::from(theme::space::XS);
                                }
                                let hit = ui.interact(
                                    open_rect,
                                    ui.scope_id().with(("workspace_open", i)),
                                    Sense::click(),
                                );
                                if hit.has_focus() {
                                    widgets::focus_ring(
                                        ui,
                                        &hit,
                                        row.response.rect,
                                        theme::radius::MD,
                                    );
                                }
                                if hit.clicked() {
                                    row_open = true;
                                }
                                if hit.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                hit.on_hover_text(tr("workspaces.open"));
                                if row_open {
                                    open = Some(i);
                                }
                                if row_delete {
                                    delete = Some(i);
                                }
                                let over = ui.rect_contains_pointer(row.response.rect);
                                ui.ctx().data_mut(|d| d.insert_temp(hovered_id, over));
                            }
                        });
                }
                widgets::dialog_footer(ui, |ui| {
                    if widgets::secondary_button(ui, tr("btn.close")).clicked()
                        || ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        close = true;
                    }
                });
            });
        if modal.should_close() {
            close = true;
        }
        if let Some(i) = delete {
            self.delete_workspace(i);
        }
        if let Some(i) = open {
            self.open_workspace(i);
            self.manage_workspaces = false;
        }
        if close {
            self.manage_workspaces = false;
        }
    }

    /// Opens the tab comparing `path` with `copy`, its copy as of revision `rev` in `temp`.
    #[cfg(test)]
    fn show_revision(
        &mut self,
        path: &Path,
        rev: &str,
        temp: tempfile::TempDir,
        copy: PathBuf,
    ) -> anyhow::Result<()> {
        self.show_revision_with(path, rev, &RevSettings::default(), temp, copy)
    }

    /// Like [`Self::show_revision`], comparing with `settings` where they are given.
    fn show_revision_with(
        &mut self,
        path: &Path,
        rev: &str,
        settings: &RevSettings,
        temp: tempfile::TempDir,
        copy: PathBuf,
    ) -> anyhow::Result<()> {
        let [left, right] = settings.labels.clone();
        let label = left.unwrap_or_else(|| format!("{} @ {rev}", path.display()));
        if path.is_dir() {
            let display = vec![label, right.unwrap_or_else(|| path.display().to_string())];
            let filter = settings.filter.as_deref().unwrap_or(&self.cfg.filter);
            // What Git ignores in the working folder, such as build output, is in no revision:
            // it is left out rather than listed as new.
            let mut v = FolderView::against_revision(
                vec![copy, path.to_path_buf()],
                display,
                filter,
                &self.named_filters,
                &self.cfg,
                path.to_path_buf(),
                rev,
            );
            if let Some(r) = settings.recursive {
                v.set_recursive(r);
            }
            if let Some(m) = settings.method {
                v.set_method(m);
            }
            if let Some(r) = &settings.rules {
                v.set_rules(&self.cfg, r.clone());
            }
            // --wr: nothing may be copied to or deleted from the working folder either.
            if settings.work_read_only {
                if let Some(work) = v.read_only.get_mut(1) {
                    *work = true;
                }
            }
            v.start_compare();
            self.push_tab(Content::Folder(v), Vec::new());
        } else {
            // A file is opened as any two files are, the revision's copy on the left: the
            // same views, whatever the file is (text, a document read as text with its other
            // views, a table, an image, a web page, or bytes). Only the left side differs:
            // it cannot be changed, and is named by its revision, not by where its copy is.
            let (work_temp, work) = crate::core::vcs::working_side_of_revision(path)?;
            let work_read_only = settings.work_read_only || work_temp.is_some();
            let tabs = self.tabs.len();
            self.try_open(OpenRequest {
                paths: vec![copy.clone(), work],
                descriptions: vec![Some(label), right],
                read_only: vec![true, work_read_only],
                skip_recent: true,
                rules: settings.rules.clone(),
                kind: settings.kind,
                table: settings.table.clone(),
                output: settings.output.clone(),
                wait: true,
                ..Default::default()
            })?;
            // The copy is gone with its tab: not a path to offer again.
            let copy_name = copy.display().to_string();
            self.cfg.recent_paths.retain(|p| *p != copy_name);
            anyhow::ensure!(self.tabs.len() > tabs, "{}", tr("status.error"));
            self.cfg.add_recent_path(&path.display().to_string());
            if let Some(t) = self.tabs.last_mut() {
                t.temps = vec![std::sync::Arc::new(temp)];
                if let Some(work_temp) = work_temp {
                    t.temps.push(std::sync::Arc::new(work_temp));
                }
                t.revision = Some((path.to_path_buf(), rev.to_string()));
            }
            return Ok(());
        }
        self.cfg.add_recent_path(&path.display().to_string());
        if let Some(t) = self.tabs.last_mut() {
            t.temps = vec![std::sync::Arc::new(temp)];
            t.revision = Some((path.to_path_buf(), rev.to_string()));
        }
        Ok(())
    }

    fn open_conflict(&mut self, path: &Path) -> anyhow::Result<()> {
        let doc = text::load_doc(path, None)?;
        let parts = conflict::parse(&doc.lines)
            .ok_or_else(|| anyhow::anyhow!("{}", tr("msg.no_conflicts")))?;
        let mk = |lines: Vec<String>, desc: String, ro: bool, p: Option<PathBuf>| {
            let mut d = TextDoc::empty(p);
            d.lines = lines;
            d.eol = doc.eol;
            d.encoding = doc.encoding;
            d.bom = doc.bom;
            d.final_newline = doc.final_newline;
            d.description = Some(desc);
            d.read_only = ro;
            d
        };
        let name = path.display().to_string();
        let docs = vec![
            mk(
                parts.mine,
                format!("{} ({name})", tr("conflict.mine")),
                true,
                None,
            ),
            mk(
                parts.base,
                format!("{} → {name}", tr("conflict.merged")),
                false,
                Some(path.to_path_buf()),
            ),
            mk(
                parts.theirs,
                format!("{} ({name})", tr("conflict.theirs")),
                true,
                None,
            ),
        ];
        let mut v = TextView::new(docs, &self.cfg);
        // Without the base's text (diff2 style), the middle holds only the common lines.
        v.middle_is_base = parts.has_base;
        if parts.has_base {
            v.auto_merge();
            v.bulk_edit = None;
        }
        v.status = trf("msg.conflicts_found", &[("n", parts.conflicts.to_string())]);
        self.push_tab(Content::Text(v), vec![path.to_path_buf()]);
        Ok(())
    }

    fn open_captured(&mut self, comparison: super::baseline_panel::CapturedComparison) {
        use super::baseline_panel::CapturedComparison;
        match comparison {
            CapturedComparison::Text(docs) => {
                let view = TextView::new(docs, &self.cfg);
                self.push_tab(Content::Text(view), Vec::new());
            }
            CapturedComparison::Source { docs, line } => {
                let mut view = TextView::new(docs, &self.cfg);
                view.goto_line(line);
                self.push_tab(Content::Text(view), Vec::new());
            }
            CapturedComparison::Bytes(files) => {
                let result = (|| -> anyhow::Result<_> {
                    let temp = tempfile::Builder::new()
                        .prefix("oxidemerge-baseline-view-")
                        .tempdir()?;
                    let mut paths = Vec::new();
                    for (side, (label, bytes)) in files.iter().enumerate() {
                        let dir = temp.path().join(side.to_string());
                        std::fs::create_dir(&dir)?;
                        let name = Path::new(label)
                            .file_name()
                            .unwrap_or_else(|| std::ffi::OsStr::new("captured.bin"));
                        let path = dir.join(name);
                        std::fs::write(&path, bytes)?;
                        paths.push(path);
                    }
                    let content = if paths.iter().all(|p| text::is_image_path(p)) {
                        match ImageView::load(paths.clone(), &self.cfg) {
                            Ok(mut view) => {
                                view.read_only.fill(true);
                                view.descriptions =
                                    files.iter().map(|(label, _)| Some(label.clone())).collect();
                                Content::Image(view)
                            }
                            Err(_) => {
                                let mut view = BinaryView::load(paths.clone())?;
                                view.read_only.fill(true);
                                Content::Binary(view)
                            }
                        }
                    } else {
                        let mut view = BinaryView::load(paths.clone())?;
                        view.read_only.fill(true);
                        Content::Binary(view)
                    };
                    Ok((content, temp))
                })();
                match result {
                    Ok((content, temp)) => {
                        self.push_tab(content, Vec::new());
                        if let Some(tab) = self.tabs.last_mut() {
                            tab.temps.push(std::sync::Arc::new(temp));
                        }
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
        }
    }

    fn push_tab(&mut self, mut content: Content, source: Vec<PathBuf>) {
        self.next_tab_id += 1;
        let (temps, remote) = self.take_pending_remote(&source);
        if let Content::Folder(v) = &mut content {
            for (i, r) in remote.iter().enumerate() {
                if r.as_ref().is_some_and(|r| r.manifest.is_some()) {
                    v.set_remote_side(i);
                }
            }
            // A side fetched with a filter has nothing of what it left out: every side shows only
            // what that filter keeps, whatever filter is chosen after. Each filter once, so that
            // sides fetched with the same one name it as the comparison's own.
            let mut specs: Vec<String> = Vec::new();
            for spec in
                (remote.iter().flatten()).filter_map(|r| r.manifest.as_ref()?.filter.clone())
            {
                if !specs.contains(&spec) {
                    specs.push(spec);
                }
            }
            let fetched = (specs.iter())
                .map(|spec| FileFilter::resolve(spec, &self.named_filters))
                .reduce(|a, b| FileFilter::Both(Box::new(a), Box::new(b)));
            let limited = fetched.is_some();
            if let Some(filter) = fetched {
                v.limit_to_fetched(filter, specs.join(", "));
            }
            // A side fetched without subfolders has them empty: the comparison stays without
            // them, whatever is chosen after.
            let mut shallow = false;
            for (s, r) in remote.iter().enumerate() {
                if r.as_ref()
                    .is_some_and(|r| r.manifest.as_ref().is_some_and(|m| m.shallow))
                {
                    v.limit_to_top_level(s);
                    shallow = true;
                }
            }
            // Sides holding only some of a server's folder: every side shows only those.
            let chosen: Vec<String> = (remote.iter().flatten())
                .filter_map(|r| r.manifest.as_ref())
                .flat_map(|m| m.chosen.iter().cloned())
                .collect();
            if !chosen.is_empty() {
                v.show_only(&chosen);
                // Entries chosen inside folders are compared where they are, whatever the
                // folder options say: they were chosen to be compared, and are all there is.
                if !shallow {
                    v.set_recursive(true);
                }
            }
            // Compared again, once, with all of these.
            if limited || shallow || !chosen.is_empty() {
                v.start_compare();
            }
        }
        self.tabs.push(Tab {
            id: self.next_tab_id,
            content,
            source,
            descriptions: Vec::new(),
            origin: None,
            folder_item: None,
            live_folder_origin: None,
            temps,
            remote,
            no_recovery: false,
            pinned: false,
            recovered: None,
            revision: None,
            recent: None,
            pins: [None, None],
        });
        self.activate_tab(self.tabs.len() - 1);
    }

    /// Claims the fetches of [`Self::pending_remote`] that `source` was staged from (by the
    /// local path each was staged to): the temporary folders to keep as long as the new tab
    /// does, and for each side the connection *Save* writes it back to.
    fn take_pending_remote(
        &mut self,
        source: &[PathBuf],
    ) -> (
        Vec<std::sync::Arc<tempfile::TempDir>>,
        Vec<Option<RemoteFile>>,
    ) {
        let mut temps = Vec::new();
        let mut remote = vec![None; source.len()];
        self.pending_remote.retain(|p| {
            let Some(i) = source.iter().position(|s| s == &p.local) else {
                return true;
            };
            temps.push(p.temp.clone());
            remote[i] = Some(p.file.clone());
            false
        });
        (temps, remote)
    }

    /// Drops a fetch of [`Self::pending_remote`] that no longer sits in any path field it
    /// could still be claimed from: the Open dialog it staged a path for was cancelled (or
    /// closed without comparing), or that path field was overwritten by a later fetch or a
    /// browsed path before a tab ever opened from it. Without this, its temporary folder (and
    /// the disk space it uses) would sit unclaimed for the rest of the session, since nothing
    /// else ever revisits [`Self::pending_remote`] once [`Self::use_remote_fetch`] adds to it.
    /// Run once a frame, alongside the dialogs that can add to or replace it.
    fn gc_pending_remote(&mut self) {
        // A path field still naming a fetched copy that is gone, deleted with the tab that
        // showed it, is emptied: the path leads nowhere and would only be marked as missing.
        for (path, fetched) in self.start_paths.iter_mut().zip(&mut self.start_fetched) {
            match fetched {
                Some(copy) if copy != path => *fetched = None,
                Some(copy) if !Path::new(copy).exists() => {
                    path.clear();
                    *fetched = None;
                }
                _ => {}
            }
        }
        if self.pending_remote.is_empty() {
            return;
        }
        let mut live: Vec<&Path> = self.start_paths.iter().map(Path::new).collect();
        if let Some(d) = &self.open_dlg {
            live.extend(d.paths.iter().map(Path::new));
        }
        self.pending_remote
            .retain(|p| live.iter().any(|l| *l == p.local));
    }

    /// Moves on from the active tab to the next or previous file with differences in the folder
    /// compare it was opened from, or with `conflicts`, that both sides changed.
    fn step_file(&mut self, forward: bool, conflicts: bool) {
        let ti = self.active;
        let Some(Origin { folder, rel, .. }) = self.tabs.get(ti).and_then(|t| t.origin.clone())
        else {
            return;
        };
        let Some(Content::Folder(f)) = self
            .tabs
            .iter()
            .find(|t| t.id == folder)
            .map(|t| t.content.view())
        else {
            return;
        };
        if adjacent_file(f, &self.cfg, &rel, forward, conflicts).is_none() {
            let message = f.no_more_files(forward, conflicts);
            self.notify(tr(message));
        } else if self.tabs[ti].is_modified() {
            self.prompt = Some(Prompt::SwitchFile(self.tabs[ti].id, forward, conflicts));
        } else {
            self.switch_file(ti, forward, conflicts);
        }
    }

    fn switch_file(&mut self, ti: usize, forward: bool, conflicts: bool) {
        let Some(Origin { folder, rel, .. }) = self.tabs.get(ti).and_then(|t| t.origin.clone())
        else {
            return;
        };
        let temps = self.tabs[ti].temps.clone();
        // A file that cannot be opened is passed over, rather than tried again at every step;
        // the files passed over are named once, with why. A file missing on a side is not one
        // of these: next and previous do not stop there.
        let mut from = rel;
        let mut skipped: Vec<String> = Vec::new();
        let (mut tab, rel, origin_roots, origin_archives) = loop {
            let cfg = &self.cfg;
            let Some(Content::Folder(f)) = self
                .tabs
                .iter_mut()
                .find(|t| t.id == folder)
                .map(|t| t.content.view_mut())
            else {
                return;
            };
            let (origin_roots, origin_archives): (_, Vec<_>) = (
                f.roots.clone(),
                (0..f.n())
                    .map(|s| f.archive_source(s).map(Path::to_path_buf))
                    .collect(),
            );
            let Some(FolderAction::OpenFiles {
                paths,
                missing,
                read_only,
                descriptions,
                kind,
                rel,
                rules,
                snapshot_options,
            }) = adjacent_file(f, cfg, &from, forward, conflicts)
                .and_then(|i| f.reveal_and_open(i, cfg))
            else {
                // The folders were compared again while the tab waited for an answer, or the
                // files left could not be opened.
                let message = f.no_more_files(forward, conflicts);
                self.notify(tr(message));
                self.report_skipped(&skipped);
                return;
            };
            let count = self.tabs.len();
            let request = OpenRequest {
                paths,
                missing,
                read_only,
                descriptions,
                kind,
                skip_recent: true,
                rules: Some(rules),
                snapshot_options,
                ..Default::default()
            };
            match self.open_quietly(request, None) {
                Opened::Failed(e) => {
                    skipped.push(format!("{rel}: {e}"));
                    from = rel;
                    continue;
                }
                // Still opening (a large file read in the background) or waiting for a
                // password: it opens in a tab of its own, as before.
                Opened::Pending => {
                    self.report_skipped(&skipped);
                    return;
                }
                Opened::Done => {}
            }
            self.report_skipped(&skipped);
            if self.tabs.len() == count {
                return;
            }
            let Some(tab) = self.tabs.pop() else {
                return;
            };
            break (tab, rel, origin_roots, origin_archives);
        };
        let mut pass = false;
        match tab.content.view_mut() {
            Content::Text(v) if conflicts => {
                if !v.edge_conflict(forward) {
                    pass = true;
                    if forward {
                        v.first_diff();
                    } else {
                        v.last_diff();
                    }
                }
            }
            Content::Text(v) if forward => v.first_diff(),
            Content::Text(v) => v.last_diff(),
            Content::Binary(v) if forward => v.first_diff(),
            Content::Binary(v) => v.last_diff(),
            Content::Image(v) if forward => v.first_diff(),
            Content::Image(v) => v.last_diff(),
            // Pages are loaded in the background; they open there once loaded.
            Content::Web(v) => v.land = Some(forward),
            _ => {}
        }
        // A file without open conflicts is passed over on the next frame, unless it is the last.
        let next = pass
            .then(|| {
                self.tabs
                    .iter()
                    .find(|t| t.id == folder)
                    .and_then(|t| match t.content.view() {
                        Content::Folder(f) => Some((
                            f.adjacent_conflict_file(&self.cfg, &rel, forward).is_some(),
                            f.no_more_files(forward, true),
                        )),
                        _ => None,
                    })
            })
            .flatten();
        match next {
            Some((true, _)) => self.pass_on = Some((tab.id, forward)),
            Some((false, message)) => {
                self.notify(trf("msg.file_switched", &[("file", rel.clone())]));
                self.notify(tr(message));
            }
            None => self.notify(trf("msg.file_switched", &[("file", rel.clone())])),
        }
        tab.origin = Some(Origin {
            folder,
            rel,
            roots: origin_roots,
            archives: origin_archives,
        });
        tab.temps = temps;
        // The tab keeps its place, its pin and whether it is kept for recovery.
        tab.pinned = self.tabs[ti].pinned;
        tab.no_recovery = self.tabs[ti].no_recovery;
        self.tabs[ti] = tab;
        self.activate_tab(ti);
    }

    /// Says which files stepping passed over and why, in one message.
    fn report_skipped(&mut self, skipped: &[String]) {
        if !skipped.is_empty() {
            self.error(skipped.join("\n"));
        }
    }

    /// Moves on from a file passed over without open conflicts, as [`Self::pass_on`] asks.
    fn pass_on(&mut self) {
        let Some((id, forward)) = self.pass_on.take() else {
            return;
        };
        if let Some(ti) = self.tabs.iter().position(|t| t.id == id) {
            if !self.tabs[ti].is_modified() {
                self.switch_file(ti, forward, true);
            }
        }
    }

    fn close_tab(&mut self, i: usize, force: bool) {
        if i >= self.tabs.len() {
            return;
        }
        if !force && self.tabs[i].is_modified() {
            self.close_queue.clear();
            self.prompt = Some(Prompt::CloseTab(self.tabs[i].id));
            return;
        }
        self.take_review_updates();
        self.refresh_saved_folders();
        let closed = self.tabs.remove(i);
        self.hand_down_remote(&closed);
        self.remember_closed_tab(&closed);
        drop(closed);
        archive::forget_removed();
        self.invalidate_tab_reveal();
        if i < self.active {
            self.active -= 1;
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        if self.tabs.is_empty() {
            self.showing_start = false;
        }
        // Focus mode hides the tab bar. With no tabs left, leave it so the next compare
        // does not open with the bar still hidden.
        if self.tabs.is_empty() && self.focus_diff {
            self.toggle_focus_diff();
        }
    }

    /// After the folder compare `closed` closed: gives each tab still open from it, for its
    /// files on a side fetched from a server, that file's own place on the server, so saving
    /// one still uploads it, as the folder's write-back did while it was open.
    fn hand_down_remote(&mut self, closed: &Tab) {
        if !matches!(closed.content.view(), Content::Folder(_)) {
            return;
        }
        for (s, r) in closed.remote.iter().enumerate() {
            let Some(RemoteFile {
                conn,
                remote_path,
                manifest: Some(manifest),
                ..
            }) = r
            else {
                continue;
            };
            let Some(root) = closed.source.get(s) else {
                continue;
            };
            for t in &mut self.tabs {
                if t.origin.as_ref().map(|o| o.folder) != Some(closed.id) {
                    continue;
                }
                let paths = t.paths();
                t.remote.resize(paths.len(), None);
                for (slot, p) in t.remote.iter_mut().zip(&paths) {
                    let Some(rel) = p.strip_prefix(root).ok().and_then(|r| {
                        r.components()
                            .map(|c| c.as_os_str().to_str())
                            .collect::<Option<Vec<_>>>()
                    }) else {
                        continue;
                    };
                    if slot.is_some() || rel.is_empty() {
                        continue;
                    }
                    let rel = rel.join("/");
                    let fetched = manifest.files.get(&rel);
                    *slot = Some(RemoteFile {
                        conn: conn.clone(),
                        remote_path: remote::join(remote_path, &rel),
                        manifest: None,
                        stamp: fetched.map(|(stamp, _)| *stamp),
                        sent: fetched.map(|(_, hash)| *hash),
                        pending: false,
                    });
                }
            }
        }
    }

    /// Closes the tabs selected by `close`. Tabs with unsaved changes stay open and ask, one after
    /// the other, whether to save.
    /// [`Self::close_tabs`], leaving the pinned tabs open.
    fn close_unpinned(&mut self, close: impl Fn(usize) -> bool) {
        let pinned: Vec<bool> = self.tabs.iter().map(|t| t.pinned).collect();
        self.close_tabs(|i| close(i) && !pinned.get(i).copied().unwrap_or(false));
    }

    /// Pins tab `i`, or unpins it. Either way it goes to the end of the pinned tabs, which
    /// is where the others start.
    fn toggle_pin(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let active = self.tabs.get(self.active).map(|t| t.id);
        let mut tab = self.tabs.remove(i);
        tab.pinned = !tab.pinned;
        let pins = self.tabs.iter().filter(|t| t.pinned).count();
        self.tabs.insert(pins, tab);
        if let Some(a) = self.tabs.iter().position(|t| Some(t.id) == active) {
            self.active = a;
        }
        self.shown_active = None;
    }

    /// Puts the pinned tabs first, in their order, after tabs were opened with their pins.
    fn keep_pinned_first(&mut self) {
        let active = self.tabs.get(self.active).map(|t| t.id);
        self.tabs.sort_by_key(|t| !t.pinned);
        if let Some(a) = self.tabs.iter().position(|t| Some(t.id) == active) {
            self.active = a;
        }
    }

    fn close_tabs(&mut self, close: impl Fn(usize) -> bool) {
        let mut kept = Vec::new();
        let mut active = 0;
        let mut ask = Vec::new();
        let mut closed = Vec::new();
        for (i, t) in std::mem::take(&mut self.tabs).into_iter().enumerate() {
            if close(i) {
                if !t.is_modified() {
                    closed.push(t);
                    continue;
                }
                ask.push(t.id);
            }
            if i <= self.active {
                active = kept.len();
            }
            kept.push(t);
        }
        self.tabs = kept;
        for t in &closed {
            self.hand_down_remote(t);
        }
        for t in &closed {
            self.remember_closed_tab(t);
        }
        drop(closed);
        archive::forget_removed();
        self.active = active;
        self.invalidate_tab_reveal();
        self.close_queue = ask;
        self.ask_next_close();
    }

    /// Asks about the next tab of [`Self::close_queue`] still unsaved.
    fn ask_next_close(&mut self) {
        while !self.close_queue.is_empty() {
            let id = self.close_queue.remove(0);
            if let Some(i) = self.tabs.iter().position(|t| t.id == id && t.is_modified()) {
                self.showing_start = false;
                self.active = i;
                self.prompt = Some(Prompt::CloseTab(id));
                return;
            }
        }
    }

    /// The config to write: options given on the command line are for this run only, so
    /// those not changed since are written as they were loaded.
    fn stored_cfg(&self) -> Config {
        let mut c = self.cfg.clone();
        if let Some(d) = &self.options_dlg {
            // The live appearance may differ from the saved System fallback, even on exit.
            c.dark_mode = d.original_dark_mode;
        }
        self.without_cli_overrides(c)
    }

    /// Drops command-line overrides so a settings file or export keeps what was loaded.
    fn without_cli_overrides(&self, mut c: Config) -> Config {
        if let Some((cli, loaded)) = &self.cli_options {
            if c.language == cli.language {
                c.language = loaded.language.clone();
            }
            c.diff = unchanged_as_loaded(&c.diff, &cli.diff, &loaded.diff);
            if c.folder.method == cli.folder.method {
                c.folder.method = loaded.folder.method;
            }
            if c.folder.recursive == cli.folder.recursive {
                c.folder.recursive = loaded.folder.recursive;
            }
        }
        c
    }

    // ---------- commands ----------

    /// While the colors follow KDE Plasma, reads its color scheme again whenever `kdeglobals`
    /// changes, looking every two seconds.
    fn follow_kde(&mut self, ctx: &egui::Context, on: bool) {
        if !on {
            (self.kde, self.kde_checked) = (None, None);
            return;
        }
        const EVERY: f64 = 2.0;
        let now = ctx.input(|i| i.time);
        if self.kde_checked.is_none_or(|t| now - t >= EVERY || now < t) {
            self.kde_checked = Some(now);
            let changed = theme_import::kdeglobals_changed();
            if self.kde.as_ref().is_none_or(|(when, _)| *when != changed) {
                self.kde = Some((changed, theme_import::kde_current()));
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(EVERY));
    }

    /// The light colors on screen, for a printed report: the KDE scheme already read while the
    /// colors follow it, read now otherwise.
    fn shown_light(&self) -> crate::ui::theme_file::CustomTheme {
        match &self.kde {
            Some((_, kde)) if self.cfg.kde_colors => {
                theme_import::shown_themes(&self.cfg, kde.as_ref())
                    .0
                    .into_owned()
            }
            _ => theme_import::shown_light(&self.cfg),
        }
    }

    /// Takes the colors of the theme editor, should the program end while it is open: they are
    /// kept, as the editor's own window kept them. The rest of an Options draft is dropped.
    fn take_theme_edits(&mut self) {
        let Some(d) = self.options_dlg.take_if(|d| d.tab == OptTab::Theme) else {
            return;
        };
        let c = d.cfg;
        self.cfg.light_colors = c.light_colors;
        self.cfg.dark_colors = c.dark_colors;
        self.cfg.theme = c.theme;
        self.cfg.kde_colors = c.kde_colors;
        self.cfg.previous_theme = c.previous_theme;
        self.cfg.migrated_accessible_kde = c.migrated_accessible_kde;
        self.cfg.dark_mode = c.dark_mode;
    }

    /// Opens the dedicated Theme editor dialog.
    fn open_theme_editor(&mut self) {
        match &mut self.options_dlg {
            Some(d) if d.tab != OptTab::Theme => {
                d.theme_return = Some((d.tab, d.cfg.clone()));
                d.tab = OptTab::Theme;
            }
            Some(_) => {}
            None => self.open_options(OptTab::Theme),
        }
    }

    /// Makes the code font `step` points bigger or smaller, from the size in use, or goes back
    /// to the desktop's size when `None`. An open Options dialog takes the size too: its
    /// settings are those shown, and OK would put back the size of before.
    fn zoom_code(&mut self, step: Option<f32>) {
        let system = crate::ui::system_fonts::code();
        let range = crate::config::FontChoice::SIZES;
        let dialog = self.options_dlg.as_mut().map(|d| &mut d.cfg.code_font);
        for font in std::iter::once(&mut self.cfg.code_font).chain(dialog) {
            match step {
                Some(step) => font.step(system, step, &range),
                None => font.size = 0.0,
            }
        }
    }

    fn open_options(&mut self, tab: OptTab) {
        self.options_dlg = Some(OptionsDialog {
            original_dark_mode: self.cfg.dark_mode,
            cfg: self.cfg.clone(),
            tab,
            search: String::new(),
            rule_sets: rules::list(),
            rule_edit: None,
            rule_discard: false,
            rule_delete: None,
            rule_error: None,
            rule_note: None,
            rules_touched: false,
            rules_renamed: Vec::new(),
            theme: None,
            theme_return: None,
        });
    }

    /// Write chip-menu compare fields into settings and rescan other folder tabs.
    /// The active folder already applied the edit locally and started its own rescan.
    fn apply_chip_diff_options(&mut self, opts: &crate::core::diff::DiffOptions) {
        crate::ui::compare_profile::apply_profile_fields(&mut self.cfg.diff, opts);
        let active = self.active;
        let cfg = self.cfg.clone();
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if i == active {
                continue;
            }
            if let Content::Folder(v) = &mut t.content {
                v.apply_menu_diff_from_cfg(&cfg);
            }
        }
    }

    /// Apply a folder chip's pending edit before opening Options (same pulldown as More…).
    fn drain_folder_pending_diff(&mut self) {
        let opts = self
            .tabs
            .get_mut(self.active)
            .and_then(|t| match t.content.view_mut() {
                Content::Folder(v) => v.pending_diff.take(),
                _ => None,
            });
        if let Some(opts) = opts {
            self.apply_chip_diff_options(&opts);
        }
    }

    /// Compare rules file of tab `i` (a name or path, "" = none), for the compares that use one.
    fn tab_rules(&self, i: usize) -> Option<String> {
        match self.tabs.get(i).map(|t| t.content.view())? {
            Content::Text(v) => Some(v.rules.clone().unwrap_or_else(|| self.cfg.rules.clone())),
            Content::Folder(v) => Some(v.rules.clone()),
            _ => None,
        }
    }

    /// Makes tab `i` compare with the rules file `name` ("" = none).
    fn use_rules(&mut self, i: usize, name: String) {
        match self.tabs.get_mut(i).map(|t| t.content.view_mut()) {
            Some(Content::Text(v)) => v.set_rules(Some(name)),
            Some(Content::Folder(v)) => {
                v.rules = name;
                v.refresh(&self.cfg, &self.named_filters);
            }
            _ => {}
        }
    }

    /// Points the options and the compares that use the rules file `old` at `new` ("" = none).
    fn rules_renamed(&mut self, old: &RuleSet, new: &str) {
        let all = rules::list();
        let uses = |r: &str| rules::picks(r, old, &all);
        if uses(&self.cfg.rules) {
            self.cfg.rules = new.to_string();
        }
        let cfg = self.cfg.clone();
        for t in &mut self.tabs {
            match t.content.view_mut() {
                Content::Text(v) if v.rules.as_deref().is_some_and(uses) => {
                    v.set_rules(Some(new.to_string()));
                }
                Content::Folder(f) if uses(&f.rules) => f.set_rules(&cfg, new.to_string()),
                Content::Diffs(v) if uses(v.rules()) => v.rules_renamed(new),
                _ => {}
            }
        }
    }

    /// Rules files were changed: the options and the text compares use them at once, folder
    /// compares when refreshed.
    fn rules_changed(&mut self) {
        rules::apply_selected(&mut self.cfg);
        for t in &mut self.tabs {
            match t.content.view_mut() {
                Content::Text(v) => v.reload_rules(),
                Content::RemoteFolder(v) => v.reload_rules(&self.cfg),
                _ => {}
            }
        }
    }

    fn open_rule_dialog(&mut self, i: usize, draft: RuleDraft) {
        let Some(id) = self.tabs.get(i).map(|t| t.id) else {
            return;
        };
        let target = self
            .tab_rules(i)
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| rules::DEFAULT_NAME.to_string());
        self.rule_dlg = Some(RuleDialog {
            tab: id,
            draft,
            names: rules::list().into_iter().map(|s| s.name).collect(),
            target,
        });
    }

    /// Adds the rule of the dialog to its rules file, which the compare it was picked in then
    /// uses, and so does the folder compare that file compare was opened from when they used the
    /// same rules: its name, and whether that folder compare has to be refreshed.
    fn save_rule(&mut self, d: &RuleDialog) -> std::io::Result<(String, bool)> {
        let target = Path::new(&d.target);
        // Only a whole path names a file; anything else is a name, made fit to be one.
        let is_file = target.is_absolute() && rules::is_rules_file(target);
        let name = if is_file {
            rules::display_name(&d.target).to_string()
        } else {
            rules::file_name(&d.target)
        };
        let found = match rules::find(&d.target) {
            None if !is_file => rules::find(&name),
            found => found,
        };
        let mut set = match found {
            Some(set) => set,
            None => {
                let set = if is_file {
                    RuleSet {
                        name,
                        path: target.to_path_buf(),
                        ..RuleSet::default()
                    }
                } else {
                    let dir =
                        rules::dir().ok_or_else(|| std::io::Error::other(tr("msg.no_config")))?;
                    RuleSet::new(&dir, &name)
                };
                if set.path.exists() {
                    return Err(std::io::Error::other(trf(
                        "rules.unreadable",
                        &[("name", set.name)],
                    )));
                }
                set
            }
        };
        set.add(&d.draft);
        set.save()?;
        // The name, unless it finds other rules (or none): then the file.
        let spec = if rules::find(&set.name).is_some_and(|s| s.path == set.path) {
            set.name.clone()
        } else {
            set.path.display().to_string()
        };
        self.rules_changed();
        let cfg = self.cfg.clone();
        let mut folder_stale = false;
        if let Some(i) = self.tabs.iter().position(|t| t.id == d.tab) {
            let before = self.tab_rules(i);
            let origin = self.tabs[i].origin.as_ref().map(|o| o.folder);
            let folder = self.tabs.iter_mut().find(|t| Some(t.id) == origin);
            if let Some(Content::Folder(f)) = folder.map(|t| t.content.view_mut()) {
                if Some(&f.rules) == before.as_ref() || f.rules == spec {
                    f.set_rules(&cfg, spec.clone());
                    folder_stale = true;
                }
            }
            let follows =
                matches!(self.tabs[i].content.view(), Content::Text(v) if v.rules.is_none());
            if !(follows && self.cfg.rules == spec) {
                self.use_rules(i, spec);
            }
        }
        Ok((set.name, folder_stale))
    }

    fn rule_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.rule_dlg.take() else {
            return;
        };
        let mut keep = true;
        let mut save = false;
        let problem = d.draft.problem();
        let modal = widgets::modal(ctx, egui::Id::unique("rule_dialog")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::LARGE);
            if widgets::dialog_title(ui, tr("cmd.add_rule")) {
                keep = false;
            }
            let kinds: Vec<(RuleKind, &str)> =
                RuleKind::ALL.iter().map(|&k| (k, tr(k.key()))).collect();
            widgets::segmented(ui, &mut d.draft.kind, &kinds);
            ui.add_space(widgets::SECTION_GAP);
            let (a, b) = match d.draft.kind {
                RuleKind::IgnoreLine => ("rules.lines", None),
                RuleKind::Substitute => ("rules.find", Some("rules.replace")),
                RuleKind::IgnoreBlock => ("rules.block_start", Some("rules.block_end")),
            };
            egui::Grid::new("rule_grid")
                .num_columns(2)
                .spacing(widgets::FORM_SPACING)
                .show(ui, |ui| {
                    let field = |ui: &mut egui::Ui, caption: &'static str, text: &mut String| {
                        let caption = ui.label(tr(caption)).id;
                        ui.add(
                            egui::TextEdit::singleline(text)
                                .code_editor()
                                .desired_width(widgets::field_width(ui, RULE_FIELD, 0.0)),
                        )
                        .labelled_by(caption);
                        ui.end_row();
                    };
                    field(ui, a, &mut d.draft.a);
                    if let Some(b) = b {
                        field(ui, b, &mut d.draft.b);
                    }
                    let caption = ui.label(tr("rules.file")).id;
                    let shown = rules::display_name(&d.target).to_string();
                    egui::ComboBox::from_id_salt("rule_target")
                        .icon(widgets::combo_chevron)
                        .selected_text(&shown)
                        .width(widgets::field_width(ui, RULE_FIELD, 0.0))
                        .show_ui(ui, |ui| {
                            for name in &d.names {
                                widgets::combo_value(ui, &mut d.target, name.clone(), name);
                            }
                        })
                        .response
                        .labelled_by(caption);
                    ui.end_row();
                    let caption = ui.label(tr("rules.new_file")).id;
                    let w = widgets::field_width(ui, RULE_FIELD, 0.0);
                    ui.add(egui::TextEdit::singleline(&mut d.target).desired_width(w))
                        .labelled_by(caption);
                    ui.end_row();
                });
            let shown_name = rules::display_name(&d.target);
            let new_file = !Path::new(&d.target).is_file()
                && !d.names.iter().any(|n| rules::same_name(n, shown_name));
            let note = match &problem {
                Some(p) if p.trim().is_empty() => Some(tr("rules.need_pattern").to_string()),
                Some(p) => Some(trf("opt.invalid_regex", &[("pattern", p.clone())])),
                None => None,
            };
            if let Some(note) = note {
                ui.label(egui::RichText::new(note).small().color(pal(ui).danger));
            } else if new_file {
                ui.label(
                    egui::RichText::new(trf(
                        "rules.will_create",
                        &[("name", rules::file_name(shown_name))],
                    ))
                    .small()
                    .color(pal(ui).text_dim),
                );
            }
            ui.label(
                egui::RichText::new(tr("rules.add_hint"))
                    .small()
                    .color(pal(ui).text_dim),
            );
            widgets::dialog_footer(ui, |ui| {
                let ok = ui
                    .add_enabled_ui(problem.is_none() && !d.target.trim().is_empty(), |ui| {
                        widgets::primary_button(ui, tr("btn.ok")).clicked()
                    });
                if ok.inner {
                    save = true;
                }
                if widgets::secondary_button(ui, tr("btn.cancel")).clicked() {
                    keep = false;
                }
            });
        });
        if modal.should_close() {
            keep = false;
        }
        if save {
            match self.save_rule(&d) {
                Ok((name, refresh)) => self.notify(trf(
                    if refresh {
                        "msg.rule_added_refresh"
                    } else {
                        "msg.rule_added"
                    },
                    &[("name", name)],
                )),
                Err(e) => {
                    self.error(e.to_string());
                    self.rule_dlg = Some(d);
                }
            }
        } else if keep {
            self.rule_dlg = Some(d);
        }
    }

    fn palette_entries(&self) -> Vec<PaletteEntry<PaletteAction>> {
        // The English label is searched too, unless it is the label itself.
        let entry = |icon, label: String, alias: String, detail: String, action| PaletteEntry {
            icon,
            alias: if alias == label { String::new() } else { alias },
            label,
            detail,
            action,
        };
        // Only what does something in the active tab.
        let menus = self.menus();
        let mut out: Vec<_> = commands::PALETTE
            .iter()
            .filter(|&&c| menus.enabled(c))
            .map(|&c| {
                let label = plain(tr(c.label()));
                let alias = plain(tr_en(c.label()));
                entry(c.icon(), label, alias, c.shown_key(), PaletteAction::Cmd(c))
            })
            .collect();
        let compare_as = plain(tr("cmd.compare_as"));
        let compare_as_en = plain(tr_en("cmd.compare_as"));
        for (k, key) in [
            (FileKind::Text, "kind.text"),
            (FileKind::Binary, "kind.binary"),
            (FileKind::Image, "kind.image"),
            (FileKind::Web, "kind.web"),
        ] {
            let c = Cmd::CompareAs(k);
            if !menus.enabled(c) {
                continue;
            }
            let label = format!("{compare_as}: {}", kind_label(Some(k)));
            let alias = format!("{compare_as_en}: {}", tr_en(key));
            out.push(entry(
                c.icon(),
                label,
                alias,
                String::new(),
                PaletteAction::Cmd(c),
            ));
        }
        let on = tr("palette.on").to_string();
        if let Some(Content::Text(v)) = self.tabs.get(self.active).map(|t| t.content.view()) {
            if v.n() == 2 && !v.table_mode {
                let detail = if v.unified { on.clone() } else { String::new() };
                let label = plain(tr("cmd.inline_view"));
                let alias = plain(tr_en("cmd.inline_view"));
                out.push(entry(
                    Icon::Inline,
                    label,
                    alias,
                    detail,
                    PaletteAction::Inline,
                ));
            }
        }
        let view_group = plain(tr("palette.group_view"));
        let toggles: [(&str, ConfigFlag); 16] = [
            ("view.line_numbers", |c| &mut c.show_line_numbers),
            ("view.location_pane", |c| &mut c.show_location_pane),
            ("view.line_detail", |c| &mut c.show_line_detail),
            ("view.edit_markers", |c| &mut c.show_edit_markers),
            ("view.change_signs", |c| &mut c.show_change_signs),
            ("view.folder_file_pane", |c| &mut c.folder_file_pane),
            ("view.whitespace", |c| &mut c.show_whitespace),
            ("view.syntax", |c| &mut c.syntax_highlight),
            ("view.tree_mode", |c| &mut c.tree_mode),
            ("menu.open_reports", |c| &mut c.open_reports),
            ("menu.pdf_letter", |c| &mut c.pdf_letter),
            ("menu.report_hide_paths", |c| &mut c.report_hide_paths),
            ("menu.remote_in_place", |c| &mut c.remote_in_place),
            ("opt.high_contrast", |c| &mut c.high_contrast),
            ("opt.reduce_motion", |c| &mut c.reduce_motion),
            ("opt.compact", |c| &mut c.compact_density),
        ];
        let mut cfg = self.cfg.clone();
        for (key, f) in toggles {
            // High contrast shows the signs whatever the toggle says, as the View menu tells.
            if key == "view.change_signs" && self.cfg.high_contrast {
                continue;
            }
            let detail = if *f(&mut cfg) {
                format!("{view_group} · {on}")
            } else {
                view_group.clone()
            };
            out.push(entry(
                Icon::Check,
                plain(tr(key)),
                plain(tr_en(key)),
                detail,
                PaletteAction::Toggle(f),
            ));
        }
        let theme = plain(tr("view.theme"));
        for (m, icon) in [
            (ThemeMode::System, Icon::Settings),
            (ThemeMode::Light, Icon::Sun),
            (ThemeMode::Dark, Icon::Moon),
        ] {
            let detail = if self.cfg.theme == m {
                on.clone()
            } else {
                String::new()
            };
            let label = format!("{theme}: {}", tr(m.key()));
            let alias = format!("{}: {}", plain(tr_en("view.theme")), tr_en(m.key()));
            out.push(entry(icon, label, alias, detail, PaletteAction::Theme(m)));
        }
        let recent = plain(tr("label.recent"));
        for paths in &self.cfg.recent_compares {
            let label = recent_title(&self.cfg, paths);
            let icon = if paths.first().is_some_and(|p| web::is_url(p)) {
                Icon::Globe
            } else {
                Icon::Clock
            };
            out.push(entry(
                icon,
                label,
                String::new(),
                recent.clone(),
                PaletteAction::Compare(paths.clone()),
            ));
        }
        let options = plain(tr("menu.options"));
        for &(tab, key) in OPT_INDEX {
            let (icon, tab_key) = OptTab::ALL
                .iter()
                .find(|(t, ..)| *t == tab)
                .map(|&(_, i, k)| (i, k))
                .unwrap_or((Icon::Settings, "opt.tab_general"));
            let detail = format!("{options} › {}", tr(tab_key));
            out.push(entry(
                icon,
                plain(tr(key)),
                plain(tr_en(key)),
                detail,
                PaletteAction::Settings(tab),
            ));
        }
        out
    }

    fn palette_ui(&mut self, ctx: &egui::Context) {
        let Some((palette, entries)) = &mut self.palette else {
            return;
        };
        match palette.show(ctx, entries) {
            PaletteOutcome::Keep => {}
            PaletteOutcome::Close => self.palette = None,
            PaletteOutcome::Pick(action) => {
                self.palette = None;
                match action {
                    PaletteAction::Cmd(c) => self.run(c, ctx),
                    PaletteAction::Compare(paths) => self.open_recent(paths),
                    PaletteAction::Settings(tab) => self.open_options(tab),
                    PaletteAction::Theme(m) => self.cfg.theme = m,
                    PaletteAction::Toggle(f) => {
                        let v = f(&mut self.cfg);
                        *v = !*v;
                    }
                    PaletteAction::Inline => {
                        if let Some(Content::Text(v)) =
                            self.tabs.get_mut(self.active).map(|t| t.content.view_mut())
                        {
                            v.unified = !v.unified;
                        }
                    }
                }
            }
        }
    }

    /// Folding and wrapping are shared by every text compare, so a toggle in one view, the
    /// menu, the palette or the options applies to all of them.
    fn sync_text_layout(&mut self) {
        let mut want = (self.cfg.collapse_unchanged, self.cfg.word_wrap);
        if want == self.text_layout {
            if let Some(Content::Text(v)) = self.tabs.get(self.active).map(|t| t.content.view()) {
                want = (v.collapse, v.wrap);
            }
        }
        (self.cfg.collapse_unchanged, self.cfg.word_wrap) = want;
        self.text_layout = want;
        for t in &mut self.tabs {
            if let Content::Text(v) = t.content.view_mut() {
                if v.collapse != want.0 {
                    v.set_collapse(want.0);
                }
                v.wrap = want.1;
            }
        }
    }

    /// Long folder compares that finish while the window is in the background or their tab
    /// is hidden ask for attention and leave a toast. Also keeps All differences and remote
    /// folder tabs loading while another tab or the start page is in front.
    fn announce_finished(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.focused);
        let showing_start = self.showing_start;
        let active = self.active;
        let mut running = false;
        let mut done = Vec::new();
        let mut remote_opens = Vec::new();
        for (i, t) in self.tabs.iter_mut().enumerate() {
            match &mut t.content {
                Content::Folder(v) => {
                    v.poll_background();
                    running |= v.is_running();
                    let unattended = !focused || i != active || showing_start;
                    if v.take_finished().is_some_and(|d| d >= LONG_COMPARE) && unattended {
                        done.push((t.id, v.title()));
                    }
                }
                Content::Diffs(v) => {
                    // Painted tabs already poll in ui(); this covers hidden ones.
                    if showing_start || i != active {
                        v.poll_background(ctx);
                    }
                    running |= matches!(v.outcome(), Outcome::Busy);
                }
                Content::RemoteFolder(v) => {
                    if showing_start || i != active {
                        if let Some(files) = v.poll_background() {
                            remote_opens.push(files);
                        }
                    }
                    running |= v.job_running();
                }
                _ => {}
            }
        }
        if running {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if !done.is_empty() && !focused {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
        for (id, name) in done {
            self.push_toast_action(
                trf("msg.compare_done", &[("name", name)]),
                false,
                None,
                Some(ToastAction::GoToTab {
                    id,
                    label: tr("msg.compare_done_go").to_string(),
                }),
            );
        }
        for files in remote_opens {
            self.open_live_remote_files(files);
        }
    }

    fn run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        if cmd == Cmd::Refresh {
            self.rules_changed();
        }
        if matches!(
            cmd,
            Cmd::HtmlReport
                | Cmd::Slideshow
                | Cmd::ExportPdf
                | Cmd::Print
                | Cmd::Patch
                | Cmd::Statistics
                | Cmd::SaveComparison
        ) {
            if let Some(Content::Text(v)) =
                self.tabs.get_mut(self.active).map(|t| t.content.view_mut())
            {
                v.commit_pending_edit();
            }
        }
        let cfg = self.cfg.clone();
        match cmd {
            Cmd::New => {
                let mut v = TextView::new(vec![blank_doc(), blank_doc()], &self.cfg);
                v.status = tr("msg.new_hint").to_string();
                self.push_tab(Content::Text(v), Vec::new());
            }
            Cmd::CompareClipboard => self.start_clipboard_read(),
            Cmd::SaveWorkspace => self.workspace_save_dlg = Some((String::new(), true)),
            Cmd::OpenWorkspace(i) => self.open_workspace(i),
            Cmd::ManageWorkspaces => self.manage_workspaces = true,
            Cmd::DeleteWorkspace(i) => self.delete_workspace(i),
            Cmd::OpenProject => {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title(tr("menu.open_project"))
                    .add_filter(
                        tr("label.project"),
                        &[project::EXT, "WinMerge", project::WINMERGE_EXT],
                    )
                    .add_filter(
                        tr("label.saved_compare"),
                        &[saved::EXT, crate::core::review::EXT],
                    )
                    .ask_file()
                {
                    self.open(OpenRequest {
                        paths: vec![p],
                        ..Default::default()
                    });
                }
            }
            Cmd::SaveProject => self.save_project(),
            Cmd::SaveJob => self.begin_save_job(),
            Cmd::RunJob => {
                if self.run_job.as_ref().is_some_and(|r| r.is_running()) {
                    return;
                }
                if let Some(p) = rfd::FileDialog::new()
                    .set_title(tr("dlg.run_job"))
                    .add_filter(tr("label.job"), &["oxjob", "json"])
                    .ask_file()
                {
                    self.start_run_job(p);
                }
            }
            Cmd::ApplyPatch => self.apply_patch(),
            Cmd::Open => self.open_dlg = Some(self.new_open_dialog(None)),
            Cmd::OpenConflict => {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title(tr("menu.open_conflict"))
                    .ask_file()
                {
                    if let Err(e) = self.open_conflict(&p) {
                        self.error(e.to_string());
                    }
                }
            }
            Cmd::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::Help => self.help = true,
            Cmd::Options => self.open_options(OptTab::General),
            Cmd::CompareOptions => self.open_options(OptTab::Compare),
            Cmd::ToggleCollapse => self.cfg.collapse_unchanged ^= true,
            Cmd::ToggleWrap => self.cfg.word_wrap ^= true,
            Cmd::ToggleFilePane => self.cfg.folder_file_pane ^= true,
            Cmd::Palette => {
                let entries = self.palette_entries();
                self.palette = Some((Palette::default(), entries));
            }
            Cmd::Filters => (self.filters_dlg, self.filters_active) = (true, true),
            Cmd::EditRules => self.open_options(OptTab::Rules),
            Cmd::EditTheme => self.open_theme_editor(),
            Cmd::ZoomIn => self.zoom_code(Some(1.0)),
            Cmd::ZoomOut => self.zoom_code(Some(-1.0)),
            Cmd::ZoomReset => self.zoom_code(None),
            Cmd::NextTab => {
                if !self.tabs.is_empty() {
                    self.activate_tab((self.active + 1) % self.tabs.len());
                }
            }
            Cmd::PrevTab => {
                if !self.tabs.is_empty() {
                    self.activate_tab((self.active + self.tabs.len() - 1) % self.tabs.len());
                }
            }
            Cmd::SwitchTabs => {
                if self.switcher_available() {
                    self.open_switch_tabs(ctx);
                }
            }
            Cmd::FocusDiff => self.toggle_focus_diff(),
            Cmd::CloseTab => {
                // The start page is in front: close only from a tab's own control (CloseTabAt).
                if !self.showing_start {
                    self.close_tab(self.active, false);
                }
            }
            Cmd::CloseTabAt(i) => self.close_tab(i, false),
            // Pinned tabs stay open, closed only one at a time.
            Cmd::CloseOtherTabs(keep) => self.close_unpinned(|i| i != keep),
            Cmd::CloseTabsToRight(keep) => self.close_unpinned(|i| i > keep),
            Cmd::CloseAllTabs => self.close_unpinned(|_| true),
            Cmd::SaveAll => {
                let mut errors = Vec::new();
                let mut saved = Vec::new();
                for i in 0..self.tabs.len() {
                    if !self.tabs[i].is_modified() {
                        continue;
                    }
                    if let Err(e) = self.tabs[i].save() {
                        errors.push(e.to_string());
                        self.active = i;
                    }
                    // What was written is uploaded even when another side failed to save.
                    saved.push(self.tabs[i].id);
                }
                errors.extend(self.after_save(&saved));
                if !errors.is_empty() {
                    self.error(errors.join("\n"));
                }
            }
            Cmd::Patch | Cmd::HtmlReport | Cmd::Slideshow | Cmd::ExportPdf | Cmd::Print
                if matches!(self.tabs.get(self.active).map(|t| t.content.view()),
                    Some(Content::Folder(v)) if v.is_running()) =>
            {
                self.notify(tr("msg.comparing"));
            }
            Cmd::Patch => {
                self.patch_dlg = Some(PatchDialog {
                    style: self.cfg.patch_style,
                    context: self.cfg.patch_context,
                    path: String::new(),
                })
            }
            Cmd::HtmlReport => self.save_html_report(),
            Cmd::AllDiffs => self.show_all_diffs(),
            Cmd::Slideshow => self.save_slideshow(),
            Cmd::ExportPdf => self.save_pdf(false),
            Cmd::Print => self.save_pdf(true),
            Cmd::SaveComparison => self.save_comparison(),
            Cmd::Statistics => self.show_statistics(),
            Cmd::ComparisonDiagnostics => self.show_comparison_diagnostics(),
            Cmd::CopyChangeLocation => self.copy_change_location(ctx),
            Cmd::ExportSettings => {
                let cfg = self.stored_cfg();
                self.export_settings(cfg);
            }
            Cmd::ImportSettings => match self.import_settings() {
                Ok(Some(installed)) => {
                    self.named_filters = filter::load_all_filters();
                    self.cli_options = None;
                    self.apply_options(installed.cfg, true);
                    self.settings_imported(&installed.backup);
                }
                Ok(None) => {}
                Err(err) => self.error(format!("{err:#}")),
            },
            Cmd::OperationHistory => {
                self.operation_history =
                    Some(super::operation_history::OperationHistoryDialog::open());
            }
            Cmd::OpenRemote => {
                if self.open_dlg.is_none() {
                    let mut d = self.new_open_dialog(None);
                    d.paths = self.start_paths.clone();
                    d.three_way = self.start_three_way;
                    self.open_dlg = Some(d);
                }
                self.start_remote_connect(RemoteTarget::Open(0));
            }
            Cmd::ReloadRemote => self.reload_remote(false),
            Cmd::GitCompare => {
                let path = self
                    .tabs
                    .get(self.active)
                    .and_then(|t| t.source.last())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.git_dlg = Some(GitDialog {
                    path,
                    rev: String::new(),
                    commits: Vec::new(),
                    commits_for: String::new(),
                    commits_job: None,
                    typed: (String::new(), std::time::Instant::now()),
                    rev_hint: vcs::Vcs::Git.rev_hint(),
                    hint_for: String::new(),
                    hint_job: None,
                });
            }
            Cmd::CompareRevisions => {
                // The file or folder in front, if it is one on disk rather than a copy.
                let path = self
                    .tabs
                    .get(self.active)
                    .filter(|t| t.temps.is_empty())
                    .and_then(|t| t.source.last())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.revisions_dlg = Some(super::revisions_dialog::RevisionsDialog::new(path));
            }
            Cmd::CompareAs(kind) => {
                if let Some(tab) = self.tabs.get(self.active) {
                    if !matches!(tab.content, Content::Folder(_)) && tab.source.len() >= 2 {
                        let paths = tab.source.clone();
                        let rules = match tab.content.view() {
                            Content::Text(v) => v.rules.clone(),
                            _ => None,
                        };
                        // The new tab shows the same staged copies: it keeps them, and writes a
                        // remote side back to its server, as this one does.
                        let (temps, remote) = (tab.temps.clone(), tab.remote.clone());
                        let before = (self.tabs.len(), self.opening.len());
                        self.open(OpenRequest {
                            paths,
                            kind: Some(kind),
                            rules,
                            ..Default::default()
                        });
                        self.give_staged(before, temps, remote);
                    }
                }
            }
            _ => {
                let named = self.named_filters.clone();
                let Some(tab) = self.tabs.get_mut(self.active) else {
                    return;
                };
                if let Content::Web(w) = &mut tab.content {
                    if cmd == Cmd::Refresh {
                        w.reload(&cfg);
                        return;
                    }
                }
                let mut err: Option<String> = None;
                if let Content::Text(v) = tab.content.view_mut() {
                    // Commands read the comparison, which typing may have put off.
                    v.settle_diff();
                }
                match tab.content.view_mut() {
                    Content::Text(v) => match cmd {
                        Cmd::Save => {
                            if let Err(e) = v.save_command() {
                                err = Some(e.to_string());
                            }
                        }
                        Cmd::SaveAs(p) if p < v.n() => {
                            if let Err(e) = v.save_pane_as(p) {
                                err = Some(e.to_string());
                            }
                        }
                        Cmd::Undo => v.undo(),
                        Cmd::Redo => v.redo(),
                        Cmd::Find => v.open_find(),
                        Cmd::Replace => v.open_replace(),
                        Cmd::FindNext => v.find_next(true),
                        Cmd::FindPrev => v.find_next(false),
                        Cmd::GotoLine => v.goto = Some(String::new()),
                        Cmd::NextDiff
                        | Cmd::PrevDiff
                        | Cmd::FirstDiff
                        | Cmd::LastDiff
                        | Cmd::NextConflict
                        | Cmd::PrevConflict
                            if !v.difference_navigation_available() => {}
                        Cmd::NextDiff if !v.next_diff(false) => v.step_file = Some(true),
                        Cmd::PrevDiff if !v.prev_diff(false) => v.step_file = Some(false),
                        Cmd::FirstDiff => v.first_diff(),
                        Cmd::LastDiff => v.last_diff(),
                        Cmd::NextConflict if !v.next_diff(true) => v.step_conflict = Some(true),
                        Cmd::PrevConflict if !v.prev_diff(true) => v.step_conflict = Some(false),
                        Cmd::CopyRight => v.copy_current(true),
                        Cmd::CopyLeft => v.copy_current(false),
                        Cmd::CopyAllRight => v.copy_all(0, 1),
                        Cmd::CopyAllLeft => {
                            let n = v.n();
                            v.copy_all(n - 1, n - 2);
                        }
                        Cmd::AutoMerge => v.auto_merge(),
                        Cmd::Refresh => v.refresh(),
                        Cmd::ToggleBookmark => v.toggle_bookmark(),
                        Cmd::NextBookmark => v.goto_bookmark(true),
                        Cmd::PrevBookmark => v.goto_bookmark(false),
                        Cmd::ClearBookmarks => v.clear_bookmarks(),
                        Cmd::SyncPoint => v.set_sync_point(),
                        Cmd::ClearSyncPoints => v.clear_sync_points(),
                        Cmd::TakeBoth(left_first) => v.take_both(left_first),
                        Cmd::Indent(outdent) => v.indent(outdent),
                        Cmd::DuplicateLines => v.duplicate_lines(),
                        Cmd::MoveLines(up) => v.move_lines(up),
                        Cmd::BookmarkComment => v.edit_note(),
                        Cmd::ShowView(mode) => v.show_view(mode),
                        _ => {}
                    },
                    Content::Binary(v) => match cmd {
                        Cmd::Save => {
                            if let Err(e) = v.save() {
                                err = Some(e.to_string());
                            }
                        }
                        Cmd::Undo => v.undo(),
                        Cmd::Redo => v.redo(),
                        Cmd::Find => v.open_find(),
                        Cmd::FindNext => v.find_next(true),
                        Cmd::FindPrev => v.find_next(false),
                        Cmd::GotoLine => v.goto = Some(String::new()),
                        Cmd::NextDiff if !v.next_diff() => v.step_file = Some(true),
                        Cmd::PrevDiff if !v.prev_diff() => v.step_file = Some(false),
                        Cmd::FirstDiff => v.first_diff(),
                        Cmd::LastDiff => v.last_diff(),
                        Cmd::CopyRight => v.copy_current(true),
                        Cmd::CopyLeft => v.copy_current(false),
                        Cmd::CopyAllRight => v.copy_all(true),
                        Cmd::CopyAllLeft => v.copy_all(false),
                        _ => {}
                    },
                    Content::Image(v) => match cmd {
                        Cmd::Save => {
                            if let Err(e) = v.save() {
                                err = Some(e.to_string());
                            }
                        }
                        Cmd::Undo => v.undo(),
                        Cmd::NextDiff if !v.next_diff() => v.step_file = Some(true),
                        Cmd::PrevDiff if !v.prev_diff() => v.step_file = Some(false),
                        Cmd::FirstDiff => v.first_diff(),
                        Cmd::LastDiff => v.last_diff(),
                        Cmd::CopyRight => v.copy_current(true),
                        Cmd::CopyLeft => v.copy_current(false),
                        _ => {}
                    },
                    Content::Folder(v) => match cmd {
                        Cmd::Save => {
                            let errors = v.save_archives().1;
                            if !errors.is_empty() {
                                err = Some(errors.join("\n"));
                            }
                        }
                        Cmd::Refresh => v.refresh(&cfg, &named),
                        Cmd::Find => v.focus_search(),
                        Cmd::GotoLine => v.open_goto_location(),
                        Cmd::CopyRight => v.copy_selected(true, &cfg),
                        Cmd::CopyLeft => v.copy_selected(false, &cfg),
                        Cmd::AutoMerge => v.request_merge(),
                        Cmd::SyncFolders => v.request_sync(),
                        Cmd::SelectPattern => v.open_select_pattern(),
                        Cmd::NextDiff => v.step_diff(true, &cfg),
                        Cmd::PrevDiff => v.step_diff(false, &cfg),
                        Cmd::NextConflict => v.step_conflict(true, &cfg),
                        Cmd::PrevConflict => v.step_conflict(false, &cfg),
                        Cmd::FirstDiff => v.edge_diff(true, &cfg),
                        Cmd::LastDiff => v.edge_diff(false, &cfg),
                        _ => {}
                    },
                    Content::Diffs(v) => match cmd {
                        Cmd::Save => {
                            if let Err(e) = v.save_modified() {
                                err = Some(e.to_string());
                            }
                        }
                        Cmd::Undo => v.undo(),
                        Cmd::Find => v.focus_search(),
                        Cmd::GotoLine => v.open_goto_location(),
                        Cmd::Refresh => v.refresh(&cfg),
                        Cmd::NextDiff => v.step(true),
                        Cmd::PrevDiff => v.step(false),
                        Cmd::FirstDiff => v.first(),
                        Cmd::LastDiff => v.last(),
                        Cmd::CopyRight => v.copy_current(true),
                        Cmd::CopyLeft => v.copy_current(false),
                        _ => {}
                    },
                    Content::RemoteFolder(v) => {
                        if cmd == Cmd::Refresh {
                            v.refresh(&named);
                        }
                    }
                    Content::Web(v) => {
                        if let Some(f) = &mut v.formatted {
                            match cmd {
                                Cmd::NextDiff if !f.next_diff() => f.step_file = Some(true),
                                Cmd::PrevDiff if !f.prev_diff() => f.step_file = Some(false),
                                Cmd::FirstDiff => f.first_diff(),
                                Cmd::LastDiff => f.last_diff(),
                                _ => {}
                            }
                        }
                    }
                }
                let mut errors: Vec<String> = err.into_iter().collect();
                if cmd == Cmd::Save {
                    // What was written is uploaded even when another side failed to save.
                    if let Some(id) = self.tabs.get(self.active).map(|t| t.id) {
                        errors.extend(self.after_save(&[id]));
                    }
                }
                if !errors.is_empty() {
                    self.error(errors.join("\n"));
                }
                self.take_step_file();
            }
        }
    }

    /// Acts on a view of the active tab having run past its last or first difference.
    fn take_step_file(&mut self) {
        let mut notice = None;
        let step = self
            .tabs
            .get_mut(self.active)
            .and_then(|t| match t.content.view_mut() {
                Content::Text(v) => match v.step_conflict.take() {
                    Some(forward) => Some((forward, true)),
                    None => v.step_file.take().map(|f| (f, false)),
                },
                Content::Binary(v) => v.step_file.take().map(|f| (f, false)),
                Content::Image(v) => v.step_file.take().map(|f| (f, false)),
                Content::Web(v) => v
                    .formatted
                    .as_mut()
                    .and_then(|f| f.step_file.take())
                    .map(|f| (f, false)),
                Content::Folder(v) => {
                    notice = v.take_notice();
                    None
                }
                _ => None,
            });
        if let Some(msg) = notice {
            self.notify(tr(msg));
        }
        if let Some((forward, conflicts)) = step {
            self.step_file(forward, conflicts);
        }
    }

    /// Saves the report of the active text or folder compare. HTML has every difference, of
    /// every changed text file for a folder; the save dialog also offers XML, and for a folder
    /// CSV and plain text, which list the files.
    fn save_html_report(&mut self) {
        let title = tr("menu.export_html").replace("...", "");
        match self.tabs.get(self.active).map(|t| t.content.view()) {
            Some(Content::Text(v)) => {
                let name = report::html_file_name(&v.titles());
                let Some(path) = self.report_path(&title, &name, &[HTML, XML]) else {
                    return;
                };
                let Some(Content::Text(v)) = self.tabs.get(self.active).map(|t| t.content.view())
                else {
                    return;
                };
                match ReportFormat::from_path(&path) {
                    ReportFormat::Xml => {
                        let job = v.report_job(
                            ReportFormat::Xml,
                            &self.cfg.rules,
                            self.cfg.report_detail,
                        );
                        self.spawn_report(path, job);
                    }
                    _ => self.export_text_html_to(path),
                }
            }
            Some(Content::Folder(v)) => {
                let name = report::html_file_name(&v.display_roots);
                let filters = [HTML, ("CSV", &["csv"][..]), ("Text", &["txt"][..]), XML];
                let Some(path) = self.report_path(&title, &name, &filters) else {
                    return;
                };
                let Some(Content::Folder(v)) = self.tabs.get(self.active).map(|t| t.content.view())
                else {
                    return;
                };
                match ReportFormat::from_path(&path) {
                    ReportFormat::Html | ReportFormat::Slideshow => {
                        let job = v.report_with_diffs_job(&self.cfg);
                        self.spawn_report(path, job);
                    }
                    format => {
                        let text = v.report(format, &self.cfg);
                        self.spawn_report(path, move || text);
                    }
                }
            }
            _ => self.error(tr("msg.report_folder_only")),
        }
    }

    /// Saves the PDF report of the active text or folder compare, with every difference; to
    /// `print`, writes it to a temporary file and opens it in the system's viewer instead.
    fn save_pdf(&mut self, print: bool) {
        use crate::core::pdf_report::{Layout, PageSize, PdfOptions};
        if self.report_job.is_some() {
            self.notify(tr("msg.report_writing"));
            return;
        }
        let mut pdf = PdfOptions {
            theme: Some(self.shown_light()),
            page: if self.cfg.pdf_letter {
                PageSize::Letter
            } else {
                PageSize::A4
            },
            ..Default::default()
        };
        let lang = crate::i18n::current_language().to_string();
        let (name, job): (String, crate::core::pdf_report::PdfJob) =
            match self.tabs.get(self.active).map(|t| t.content.view()) {
                Some(Content::Text(v)) => {
                    // The inline view prints as one column, on portrait pages.
                    if v.unified && v.titles().len() == 2 {
                        pdf.layout = Layout::Unified;
                        pdf.portrait = true;
                    }
                    (
                        report::html_file_name(&v.titles()),
                        v.pdf_job(&self.cfg.rules, pdf, lang),
                    )
                }
                Some(Content::Folder(v)) => (
                    report::html_file_name(&v.display_roots),
                    Box::new(v.pdf_job(&self.cfg, pdf, lang)),
                ),
                _ => {
                    self.error(tr("msg.report_folder_only"));
                    return;
                }
            };
        let stem = name.strip_suffix(".html").unwrap_or(&name).to_string();
        let mut print_file = None;
        let path = if print {
            let made = tempfile::Builder::new()
                .prefix("oxidemerge-print-")
                .suffix(&format!("-{stem}.pdf"))
                .tempfile();
            let (file, temp) = match made {
                Ok(f) => f.into_parts(),
                Err(e) => {
                    self.error(format!("{}: {e}", std::env::temp_dir().display()));
                    return;
                }
            };
            let path = temp.to_path_buf();
            self.prints.push(temp);
            print_file = Some(file);
            path
        } else {
            let title = tr("menu.export_pdf");
            let Some(path) = rfd::FileDialog::new()
                .set_title(title)
                .add_filter("PDF", &["pdf"])
                .set_file_name(&stem)
                .ask_save()
            else {
                return;
            };
            if crate::core::text::extension(&path) == "pdf" {
                path
            } else {
                let mut p = path.into_os_string();
                p.push(".pdf");
                PathBuf::from(p)
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let file = path.clone();
        std::thread::spawn(move || {
            let written = job().and_then(|bytes| match print_file {
                Some(mut f) => std::io::Write::write_all(&mut f, &bytes)
                    .map_err(|e| format!("{}: {e}", file.display())),
                None => crate::core::fsutil::write_atomic_with(&file, &bytes, false)
                    .map_err(|e| format!("{e:#}")),
            });
            let _ = tx.send(written);
        });
        self.report_job = Some((path, rx));
        self.report_opens = print;
        self.notify(tr("msg.report_writing"));
    }

    /// Saves an HTML slideshow of the active text or folder compare: one difference per slide.
    fn save_slideshow(&mut self) {
        let (name, job): (String, Box<dyn FnOnce() -> String + Send>) =
            match self.tabs.get(self.active).map(|t| t.content.view()) {
                Some(Content::Text(v)) => (
                    report::html_file_name(&v.titles()),
                    v.report_job(
                        ReportFormat::Slideshow,
                        &self.cfg.rules,
                        self.cfg.report_detail,
                    ),
                ),
                Some(Content::Folder(v)) => (
                    report::html_file_name(&v.display_roots),
                    Box::new(v.slideshow_job(&self.cfg)),
                ),
                _ => {
                    self.error(tr("msg.report_folder_only"));
                    return;
                }
            };
        // "a vs b.html" becomes "a vs b_slides.html".
        let name = match name.strip_suffix(".html") {
            Some(stem) => format!("{stem}_slides.html"),
            None => name,
        };
        self.write_html_report(tr("menu.slideshow"), &name, job);
    }

    /// Selects in the folder compare the file its tab of all differences moved to, so both
    /// show the same file.
    fn sync_diffs_selection(&mut self) {
        let Some(Content::Diffs(v)) = self.tabs.get_mut(self.active).map(|t| &mut t.content) else {
            return;
        };
        let (Some(rel), folder) = (v.take_moved_to(), v.folder) else {
            return;
        };
        let cfg = &self.cfg;
        if let Some(Content::Folder(f)) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == folder)
            .map(|t| t.content.view_mut())
        {
            f.select_rel(&rel, cfg);
        }
    }

    /// Opens the differences of every changed file of the active folder compare in one tab.
    fn show_all_diffs(&mut self) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let Content::Folder(f) = tab.content.view() else {
            return;
        };
        if f.is_running() {
            self.notify(tr("msg.comparing"));
            return;
        }
        let folder = tab.id;
        let src = f.diffs_source(&self.cfg);
        let at = f.cursor_position();
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| matches!(&t.content, Content::Diffs(v) if v.folder == folder))
        {
            self.activate_tab(i);
            let Content::Diffs(v) = &mut self.tabs[i].content else {
                return;
            };
            let mut outdated = false;
            if v.lists_all(&src) {
                v.set_stopped(src.stopped);
            } else if v.is_modified() || v.can_undo() {
                outdated = true;
            } else {
                v.update_from(src);
            }
            if let Some((rel, at)) = at {
                v.show_file(&rel, at);
            }
            if outdated {
                self.notify(tr("diffs.outdated"));
            }
            return;
        }
        let mut view = DiffsView::new(src, folder);
        if view.is_empty() {
            self.notify(tr("diffs.empty"));
            return;
        }
        if let Some((rel, at)) = at {
            view.show_file(&rel, at);
        }
        let temps = tab.temps.clone();
        self.push_tab(Content::Diffs(view), Vec::new());
        if let Some(t) = self.tabs.last_mut() {
            t.temps = temps;
        }
    }

    /// Shows the errors of tabs of all differences, and after they saved files, compares their
    /// folder compares again and has text compares notice the files that changed.
    fn take_review_updates(&mut self) {
        let mut updates = Vec::new();
        for tab in &mut self.tabs {
            if let (Some(origin), Content::Text(view)) = (&tab.origin, tab.content.view_mut()) {
                if std::mem::take(&mut view.review_dirty) {
                    if let Some(review) = &view.review_decision {
                        updates.push((origin.clone(), (**review).clone()));
                    }
                }
            }
        }
        for (origin, review) in updates {
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == origin.folder) {
                if let Content::Folder(view) = &mut tab.content {
                    view.accept_review_update(origin.rel, review);
                }
            }
        }
    }

    /// If the tab at `idx` was opened from an archive-backed folder compare, repacks every
    /// archive side of that folder right away, so saving the tab also saves the archive it
    /// came from in the same step — not only once the folder tab is itself saved later, by
    /// `SaveAll`, say. Call after successfully saving a tab (this does not track which side
    /// exactly changed, only that the tab it came from did, so every archive side of the
    /// folder is repacked, not only the one the tab's file is on).
    /// What follows saving the tabs in `ids`: repacks the archives their files came from, and
    /// uploads their sides fetched over SFTP (and the archives just repacked, for an archive
    /// fetched that way) on another thread. Returns the errors to show.
    fn after_save(&mut self, ids: &[u64]) -> Vec<String> {
        let (mut errors, folders, slow) = self.save_origin_folder_archives(ids);
        for t in &mut self.tabs {
            if ids.contains(&t.id) {
                if let Content::Text(v) = t.content.view_mut() {
                    // Handled here; `refresh_saved_folders` need not repack again.
                    v.saved = false;
                }
            }
        }
        for &id in ids {
            if self
                .tabs
                .iter()
                .any(|tab| tab.id == id && tab.remote.iter().any(Option::is_none))
            {
                self.invalidate_live_folder_row(id);
            }
        }
        let mut up = ids.to_vec();
        up.extend(folders);
        up.extend(self.mark_origin_remote_folders(ids));
        if slow.is_empty() && self.repack.is_none() {
            errors.extend(self.queue_uploads(&up));
        } else {
            self.start_repacks(slow, up);
        }
        errors
    }

    fn invalidate_live_folder_row(&mut self, child: u64) {
        let Some((parent, path)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == child)
            .and_then(|tab| tab.live_folder_origin.clone())
        else {
            return;
        };
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == parent) {
            if let Content::RemoteFolder(view) = &mut tab.content {
                view.invalidate(&path, &self.named_filters);
            }
        }
    }

    /// The archive sides of the folder tabs in `folders` that saving left as slow to repack
    /// (see [`FolderView::slow_archives`]).
    fn slow_archives(&self, folders: &[u64]) -> Vec<Repack> {
        let mut slow = Vec::new();
        for t in self.tabs.iter().filter(|t| folders.contains(&t.id)) {
            if let Content::Folder(v) = t.content.view() {
                slow.extend(
                    v.slow_archives()
                        .into_iter()
                        .map(|(s, archive, root)| Repack {
                            side: Some((t.id, s)),
                            archive,
                            root,
                        }),
                );
            }
        }
        slow
    }

    /// Writes the archives `slow` back on another thread (after those already under way),
    /// then uploads the tabs in `up`.
    fn start_repacks(&mut self, slow: Vec<Repack>, up: Vec<u64>) {
        if let Some(run) = &mut self.repack {
            for r in slow {
                if !run.later.iter().any(|l| l.archive == r.archive) {
                    run.later.push(r);
                }
            }
            run.up.extend(up);
            return;
        }
        let names = slow
            .iter()
            .map(|r| match r.archive.file_name() {
                Some(n) => n.to_string_lossy().into_owned(),
                None => r.archive.display().to_string(),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let keep = self.tabs.iter().flat_map(Tab::shown_temps).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for r in slow {
                let result = archive::repack_all(&r.archive, &r.root).map_err(|e| format!("{e:#}"));
                if tx.send((r.side, result)).is_err() {
                    return;
                }
            }
        });
        self.repack = Some(RepackRun {
            rx,
            names,
            done: Vec::new(),
            later: Vec::new(),
            up,
            then: None,
            queued: false,
            _keep: keep,
        });
    }

    /// Shows the archives being written back, and once they are, takes in how each went and
    /// uploads what they touched.
    fn repack_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut run) = self.repack.take() else {
            return;
        };
        let finished = loop {
            match run.rx.try_recv() {
                Ok(done) => run.done.push(done),
                Err(std::sync::mpsc::TryRecvError::Empty) => break false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break true,
            }
        };
        if !finished {
            let _ = widgets::progress_modal(
                ctx,
                egui::Id::unique("repack_dialog"),
                tr("open.title"),
                &trf("msg.archive_writing", &[("name", run.names.clone())]),
                false,
            );
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            self.repack = Some(run);
            return;
        }
        let mut errors = Vec::new();
        let mut up = std::mem::take(&mut run.up);
        let mut closed = Vec::new();
        for (side, result) in std::mem::take(&mut run.done) {
            if let Err(e) = &result {
                errors.push(e.clone());
            }
            match side {
                Some((id, s)) => {
                    let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) else {
                        continue;
                    };
                    if let Content::Folder(v) = t.content.view_mut() {
                        if result.as_ref().is_ok_and(|w| !w.is_empty()) {
                            up.push(id);
                        }
                        v.archive_repacked(s, result);
                    }
                }
                None => closed.extend(result.unwrap_or_default()),
            }
        }
        up.extend(self.outer_archive_tabs(&closed));
        let later = std::mem::take(&mut run.later);
        if !later.is_empty() {
            self.start_repacks(later, up);
        } else {
            errors.extend(self.queue_uploads(&up));
        }
        let failed = !errors.is_empty();
        if failed {
            self.error(errors.join("\n"));
        }
        let Some(then) = run.then else {
            return;
        };
        if failed {
            self.close_queue.clear();
        } else if !self.after_uploads(then, run.queued) {
            self.after_written(then, run.queued, ctx);
        }
    }

    /// Marks the sides fetched from a server of the folder compares the tabs in `ids` were
    /// opened from, those the tabs' files are in, as edited; returns those folder tabs, for
    /// their write-back to upload the files just saved.
    fn mark_origin_remote_folders(&mut self, ids: &[u64]) -> Vec<u64> {
        let mut marked = Vec::new();
        for &id in ids {
            let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
                continue;
            };
            let Some(origin) = tab.origin.clone() else {
                continue;
            };
            let paths = tab.paths();
            let Some(folder) = self.tabs.iter_mut().find(|t| t.id == origin.folder) else {
                continue;
            };
            let Content::Folder(v) = folder.content.view_mut() else {
                continue;
            };
            for (s, root) in origin.roots.iter().enumerate() {
                if v.is_remote_side(s) && paths.iter().any(|p| p.starts_with(root)) {
                    v.mark_remote_dirty(s);
                    marked.push(origin.folder);
                }
            }
        }
        marked
    }

    /// Repacks every archive touched while saving the tabs in `ids`, each archive written at
    /// most once even when several of its tabs were saved together (`SaveAll`, or saving every
    /// tab before exit, with several files open from the same archive). Returns the errors,
    /// the folder tabs whose archives were written, and the archives slow to repack left to
    /// write on another thread (those of the folder tabs in `ids` too).
    fn save_origin_folder_archives(&mut self, ids: &[u64]) -> (Vec<String>, Vec<u64>, Vec<Repack>) {
        let mut folders = std::collections::HashSet::new();
        let mut closed = std::collections::HashSet::new();
        for &id in ids {
            let Some(origin) = self
                .tabs
                .iter()
                .find(|t| t.id == id)
                .and_then(|t| t.origin.clone())
            else {
                continue;
            };
            if self.tabs.iter().any(|t| t.id == origin.folder) {
                folders.insert(origin.folder);
            } else {
                // The folder tab this file was opened from was closed meanwhile, so there is
                // no live `FolderView` left to mark dirty and save: repack straight from how
                // its sides looked when this tab was opened, recorded in `origin` for exactly
                // this case. Dedupe by archive path too, in case several sibling tabs from the
                // same now-closed folder are saved together.
                for (root, archive) in origin.roots.iter().zip(&origin.archives) {
                    if let Some(archive) = archive {
                        closed.insert((archive.clone(), root.clone()));
                    }
                }
            }
        }
        let mut errors = Vec::new();
        let mut written = Vec::new();
        let mut slow_from: Vec<u64> = ids.to_vec();
        slow_from.extend(&folders);
        for folder in folders {
            if let Some(Content::Folder(v)) = self
                .tabs
                .iter_mut()
                .find(|t| t.id == folder)
                .map(|t| t.content.view_mut())
            {
                for s in 0..v.n() {
                    if v.is_archive_side(s) {
                        v.mark_archive_dirty(s);
                    }
                }
                let (w, failed) = v.save_archives();
                if !w.is_empty() {
                    written.push(folder);
                }
                errors.extend(failed);
            }
        }
        let mut slow = self.slow_archives(&slow_from);
        let mut closed_written = Vec::new();
        for (archive, root) in closed {
            if archive::slow_to_repack(&archive) {
                slow.push(Repack {
                    side: None,
                    archive,
                    root,
                });
                continue;
            }
            match archive::repack_all(&archive, &root) {
                Ok(w) => closed_written.extend(w),
                Err(e) => errors.push(e.to_string()),
            }
        }
        written.extend(self.outer_archive_tabs(&closed_written));
        (errors, written, slow)
    }

    /// The folder tabs with a side extracted from an archive file that saving just wrote
    /// from another tab, an archive nested in it having been saved there (or from a closed
    /// tab, the archives in `also`): each is compared again, and returned to be uploaded
    /// if it came over SFTP. So is a folder tab with a side fetched from a server that such
    /// an archive is in, that side marked edited.
    fn outer_archive_tabs(&mut self, also: &[PathBuf]) -> Vec<u64> {
        let mut written: Vec<(Option<u64>, PathBuf)> =
            also.iter().map(|p| (None, p.clone())).collect();
        for t in &mut self.tabs {
            let id = t.id;
            if let Content::Folder(v) = t.content.view_mut() {
                written.extend(v.take_written().into_iter().map(|p| (Some(id), p)));
            }
        }
        if written.is_empty() {
            return Vec::new();
        }
        let (cfg, named) = (self.cfg.clone(), self.named_filters.clone());
        let mut tabs = Vec::new();
        for t in &mut self.tabs {
            let id = t.id;
            let Content::Folder(v) = t.content.view_mut() else {
                continue;
            };
            let holds = (0..v.n())
                .filter_map(|s| v.archive_source(s))
                .any(|a| written.iter().any(|(by, p)| *by != Some(id) && p == a));
            let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            let remote: Vec<usize> = (0..v.n())
                .filter(|&s| v.is_remote_side(s))
                .filter(|&s| {
                    let root = real(&v.roots[s]);
                    written
                        .iter()
                        .any(|(by, p)| *by != Some(id) && real(p).starts_with(&root))
                })
                .collect();
            for &s in &remote {
                v.mark_remote_dirty(s);
            }
            if holds || !remote.is_empty() {
                v.refresh(&cfg, &named);
                tabs.push(id);
            }
        }
        tabs
    }

    /// Uploads the sides of the tabs in `ids` fetched over SFTP whose local copy changed since
    /// it was last sent, on another thread (or after the uploads already under way). Returns
    /// the errors to show.
    fn queue_uploads(&mut self, ids: &[u64]) -> Vec<String> {
        let mut errors = Vec::new();
        let mut jobs = Vec::new();
        let mut queued = std::collections::HashSet::new();
        for &id in ids {
            // A tab saved and also holding an archive written back is uploaded once.
            if !queued.insert(id) {
                continue;
            }
            let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
                continue;
            };
            if tab.remote.iter().all(Option::is_none) {
                continue;
            }
            let paths = tab.paths();
            let source = tab.source.clone();
            let keep = tab.shown_temps();
            for (i, local) in paths.iter().enumerate() {
                if source.get(i) != Some(local) {
                    // Save As moved this side to a local path of its own; it is no longer
                    // read from or written to the server.
                    continue;
                }
                let Some(file) = tab.remote.get_mut(i).and_then(Option::as_mut) else {
                    continue;
                };
                if let Some(manifest) = &file.manifest {
                    let edited = match tab.content.view_mut() {
                        Content::Folder(v) => v.take_remote_dirty(i),
                        _ => false,
                    };
                    if !edited && !file.pending {
                        continue;
                    }
                    file.pending = true;
                    jobs.push(UploadJob {
                        tab: id,
                        side: i,
                        conn: file.conn.clone(),
                        local: local.clone(),
                        remote_path: file.remote_path.clone(),
                        expected: None,
                        sent: None,
                        manifest: Some(manifest.clone()),
                        hash: 0,
                        _keep: keep.clone(),
                    });
                    continue;
                }
                let Some(hash) = file_hash(local) else {
                    errors.push(trf(
                        "msg.sftp_cannot_read",
                        &[("path", local.display().to_string())],
                    ));
                    continue;
                };
                if Some(hash) == file.sent && !file.pending {
                    continue;
                }
                file.pending = true;
                jobs.push(UploadJob {
                    tab: id,
                    side: i,
                    conn: file.conn.clone(),
                    local: local.clone(),
                    remote_path: file.remote_path.clone(),
                    expected: file.stamp,
                    sent: file.sent,
                    manifest: None,
                    hash,
                    _keep: keep.clone(),
                });
            }
        }
        self.start_uploads(jobs);
        errors
    }

    fn start_uploads(&mut self, mut jobs: Vec<UploadJob>) {
        if jobs.is_empty() {
            return;
        }
        for job in &mut jobs {
            job.conn.options.in_place = self.cfg.remote_in_place;
        }
        if self.upload.is_some() {
            for job in jobs {
                self.upload_queue
                    .retain(|q| (q.tab, q.side) != (job.tab, job.side));
                self.upload_queue.push(job);
            }
            return;
        }
        let names = jobs
            .iter()
            .map(|j| remote::label(&j.conn, &j.remote_path))
            .collect::<Vec<_>>()
            .join("\n");
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancel.clone();
        let run = move || {
            for job in jobs {
                let result = match &job.manifest {
                    Some(manifest) => remote_sync::save_folder(
                        &job.conn,
                        &job.local,
                        &job.remote_path,
                        manifest,
                        &stop,
                    )
                    .map(Uploaded::Folder),
                    None => remote::upload(
                        &job.conn,
                        &job.local,
                        &job.remote_path,
                        job.expected,
                        job.sent,
                        &stop,
                    )
                    .map(Uploaded::File),
                };
                let done = UploadDone {
                    tab: job.tab,
                    side: job.side,
                    hash: job.hash,
                    label: remote::label(&job.conn, &job.remote_path),
                    result,
                };
                if tx.send(done).is_err() {
                    return;
                }
            }
        };
        // Tests stand in for the network with a thread-local fake server, which a spawned
        // thread would not see (see `open_remote`).
        #[cfg(test)]
        let on_this_thread = remote::fake::installed();
        #[cfg(not(test))]
        let on_this_thread = false;
        if on_this_thread {
            run();
        } else {
            std::thread::spawn(run);
        }
        self.upload = Some(UploadRun {
            rx,
            cancel,
            names,
            then: None,
            queued: false,
            errors: Vec::new(),
        });
    }

    /// *Reload from server*: fetches the active tab's sides that came from a server again,
    /// on another thread, once the user agreed (`confirmed`) to lose its changes, if it has any.
    fn reload_remote(&mut self, confirmed: bool) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let sides = reload_sides(tab);
        if sides.is_empty() || self.upload.is_some() || self.reload.is_some() {
            return;
        }
        if !confirmed && tab.is_modified() {
            self.reload_prompt = Some(tab.id);
            return;
        }
        let names = sides
            .iter()
            .map(|(_, conn, path, ..)| remote::label(conn, path))
            .collect::<Vec<_>>()
            .join("\n");
        let (tab_id, keep) = (tab.id, tab.shown_temps());
        let named = self.named_filters.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancel.clone();
        let run = move || {
            for (side, conn, path, local, chosen, spec, shallow) in sides {
                let filter = spec.as_deref().map(|s| FileFilter::resolve(s, &named));
                let scope = remote::FetchScope {
                    filter: filter.as_ref(),
                    subfolders: !shallow,
                };
                let fetched = remote::refetch(&conn, &path, &local, &chosen, scope, &stop).map(
                    |mut staged| {
                        if let Some(m) = staged.manifest.as_mut() {
                            m.filter = spec.clone();
                        }
                        staged
                    },
                );
                if tx.send((side, fetched)).is_err() {
                    return;
                }
            }
        };
        // Tests stand in for the network with a thread-local fake server, which a spawned
        // thread would not see (see `open_remote`).
        #[cfg(test)]
        let on_this_thread = remote::fake::installed();
        #[cfg(not(test))]
        let on_this_thread = false;
        if on_this_thread {
            run();
        } else {
            std::thread::spawn(run);
        }
        self.reload = Some(ReloadRun {
            tab: tab_id,
            rx,
            cancel,
            names,
            done: Vec::new(),
            _keep: keep,
        });
    }

    /// Asks whether to replace a tab's changes with the server's copy, for *Reload from server*.
    fn reload_prompt_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.reload_prompt else {
            return;
        };
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else {
            self.reload_prompt = None;
            return;
        };
        let (mut go, mut cancel) = (false, false);
        let modal = widgets::modal(ctx, egui::Id::unique("reload_prompt")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::SMALL);
            widgets::dialog_heading(ui, tr("menu.reload_remote"));
            ui.label(tr("msg.reload_remote_discards"));
            widgets::dialog_footer(ui, |ui| {
                // Reloading throws away unsaved remote edits — same weight as Discard.
                if widgets::commit_button(ui, tr("btn.reload_remote"), true).clicked() {
                    go = true;
                }
                if widgets::secondary_button(ui, tr("btn.cancel")).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    cancel = true;
                }
            });
        });
        if go {
            self.reload_prompt = None;
            self.activate_tab(i);
            self.reload_remote(true);
        } else if cancel || modal.should_close() {
            self.reload_prompt = None;
        }
    }

    /// Shows *Reload from server* under way, with a button to stop it, and once it is done
    /// shows the tab's sides as the server now has them.
    fn reload_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut run) = self.reload.take() else {
            return;
        };
        let finished = loop {
            match run.rx.try_recv() {
                Ok(done) => run.done.push(done),
                Err(std::sync::mpsc::TryRecvError::Empty) => break false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break true,
            }
        };
        if !finished {
            if widgets::progress_modal(
                ctx,
                egui::Id::unique("reload_dialog"),
                tr("open.title"),
                &trf("msg.fetching_remote", &[("name", run.names.clone())]),
                true,
            ) {
                run.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            self.reload = Some(run);
            return;
        }
        let stopped = run.cancel.load(std::sync::atomic::Ordering::Relaxed);
        let (cfg, named) = (self.cfg.clone(), self.named_filters.clone());
        let mut errors = Vec::new();
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == run.tab) {
            let paths = tab.paths();
            let mut reloaded = Vec::new();
            for (side, result) in run.done {
                match result {
                    Ok(staged) => {
                        if let Some(Some(r)) = tab.remote.get_mut(side) {
                            r.stamp = staged.stamp;
                            r.manifest = staged.manifest;
                            r.sent = if staged.is_dir {
                                None
                            } else {
                                paths.get(side).and_then(|p| file_hash(p))
                            };
                            r.pending = false;
                        }
                        reloaded.push(side);
                    }
                    Err(e) if stopped => drop(e),
                    Err(e) => errors.push(format!("{e:#}")),
                }
            }
            if !reloaded.is_empty() {
                match tab.content.view_mut() {
                    Content::Folder(v) => {
                        for &s in &reloaded {
                            v.take_remote_dirty(s);
                        }
                        v.refresh(&cfg, &named);
                    }
                    Content::Text(v) => {
                        let files: Vec<PathBuf> = reloaded
                            .iter()
                            .filter_map(|&s| paths.get(s).map(|p| p.to_path_buf()))
                            .collect();
                        v.reload_from_disk(&files);
                    }
                    Content::Binary(v) => {
                        let read_only = v.read_only.clone();
                        match BinaryView::load(tab.source.clone()) {
                            Ok(mut new) => {
                                new.read_only = read_only;
                                *v = new;
                            }
                            Err(e) => errors.push(format!("{e:#}")),
                        }
                    }
                    Content::Image(v) => {
                        let read_only = v.read_only.clone();
                        match ImageView::load(tab.source.clone(), &cfg) {
                            Ok(mut new) => {
                                new.read_only = read_only;
                                *v = new;
                            }
                            Err(e) => errors.push(format!("{e:#}")),
                        }
                    }
                    Content::Web(_) | Content::Diffs(_) | Content::RemoteFolder(_) => {}
                }
            }
        }
        // Files opened from a folder fetched again notice theirs changed.
        for t in &mut self.tabs {
            if let Content::Text(v) = t.content.view_mut() {
                v.check_disk();
            }
        }
        if !errors.is_empty() {
            self.error(errors.join("\n"));
        }
    }

    /// After the archives being written back and the uploads now under way succeed, does what
    /// `then` asked for (closing a tab or the program); returns false, doing nothing, when
    /// there are none.
    fn after_uploads(&mut self, then: Prompt, queued: bool) -> bool {
        if let Some(run) = &mut self.repack {
            run.then = Some(then);
            run.queued = queued;
            return true;
        }
        match &mut self.upload {
            Some(run) => {
                run.then = Some(then);
                run.queued = queued;
                true
            }
            None => false,
        }
    }

    /// Shows the uploads under way, with a button to stop them, and takes in how each ended.
    fn upload_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut run) = self.upload.take() else {
            return;
        };
        let mut left_over = Vec::new();
        let finished = loop {
            match run.rx.try_recv() {
                Ok(done) => {
                    let queued = self
                        .upload_queue
                        .iter()
                        .any(|q| (q.tab, q.side) == (done.tab, done.side));
                    let file = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == done.tab)
                        .and_then(|t| t.remote.get_mut(done.side))
                        .and_then(Option::as_mut);
                    let cancelled = run.cancel.load(std::sync::atomic::Ordering::Relaxed);
                    match done.result {
                        Ok(Uploaded::File(saved)) => {
                            let stamp = saved.stamp;
                            if let Some(left) = saved.left_over {
                                left_over.push(format!("{}: {left}", done.label));
                            }
                            // A later upload of this side expects the server's file as this
                            // one left it, not as it was before.
                            for q in &mut self.upload_queue {
                                if (q.tab, q.side) == (done.tab, done.side) {
                                    q.expected = Some(stamp);
                                    q.sent = Some(done.hash);
                                }
                            }
                            if let Some(file) = file {
                                file.stamp = Some(stamp);
                                file.sent = Some(done.hash);
                                file.pending = queued;
                            }
                            self.invalidate_live_folder_row(done.tab);
                        }
                        Ok(Uploaded::Folder(saved)) => {
                            for q in &mut self.upload_queue {
                                if (q.tab, q.side) == (done.tab, done.side) {
                                    q.manifest = Some(saved.manifest.clone());
                                }
                            }
                            left_over.extend(
                                (saved.left_over.iter())
                                    .chain(&saved.kept)
                                    .map(|l| format!("{}: {l}", done.label)),
                            );
                            let failed = !saved.errors.is_empty();
                            if failed && !cancelled {
                                run.errors.push(trf(
                                    "msg.sftp_upload_failed",
                                    &[("name", done.label), ("error", saved.errors.join("\n"))],
                                ));
                            }
                            if let Some(file) = file {
                                file.manifest = Some(saved.manifest);
                                file.pending = queued || failed;
                            }
                        }
                        Err(e) => {
                            // Half written by this upload, the file is expected as it left
                            // it, so saving again finishes it rather than being refused.
                            let partly = e.downcast_ref::<remote::PartlyWritten>();
                            if let Some(stamp) = partly.and_then(|p| p.stamp) {
                                for q in &mut self.upload_queue {
                                    if (q.tab, q.side) == (done.tab, done.side) {
                                        q.expected = Some(stamp);
                                        q.sent = None;
                                    }
                                }
                                if let Some(file) = file {
                                    file.stamp = Some(stamp);
                                    file.sent = None;
                                }
                            }
                            // What a stopped upload left on the server is named all the same.
                            let uncertain = e
                                .downcast_ref::<crate::core::remote_stage::Uncertain>()
                                .is_some();
                            if partly.is_some() || uncertain {
                                self.invalidate_live_folder_row(done.tab);
                            }
                            let left = e
                                .downcast_ref::<crate::core::remote_stage::LeftOver>()
                                .is_some()
                                || uncertain;
                            if !cancelled || left {
                                run.errors.push(trf(
                                    "msg.sftp_upload_failed",
                                    &[("name", done.label), ("error", format!("{e:#}"))],
                                ));
                            }
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break true,
            }
        };
        // Saved all the same: a warning, which neither fails the save nor stops the queue.
        for l in left_over {
            self.push_toast(l, true, None);
        }
        if !finished {
            if widgets::progress_modal(
                ctx,
                egui::Id::unique("upload_dialog"),
                tr("open.title"),
                &trf("msg.sftp_uploading", &[("name", run.names.clone())]),
                true,
            ) {
                run.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                self.upload_queue.clear();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            self.upload = Some(run);
            return;
        }
        let failed =
            !run.errors.is_empty() || run.cancel.load(std::sync::atomic::Ordering::Relaxed);
        for e in std::mem::take(&mut run.errors) {
            self.error(e);
        }
        if !self.upload_queue.is_empty() && !failed {
            let jobs = std::mem::take(&mut self.upload_queue);
            self.start_uploads(jobs);
            if let Some(then) = run.then {
                self.after_uploads(then, run.queued);
            }
            return;
        }
        self.upload_queue.clear();
        let Some(then) = run.then else {
            return;
        };
        if failed {
            self.close_queue.clear();
            return;
        }
        self.after_written(then, run.queued, ctx);
    }

    /// Does what `then` asked for once what it saved was written back and uploaded: closes the
    /// tab, or the program, unless something is still not saved. `queued`: whether more tabs
    /// wait to be asked about closing.
    fn after_written(&mut self, then: Prompt, queued: bool, ctx: &egui::Context) {
        match then {
            Prompt::Exit => {
                if !self.tabs.iter().any(|t| t.is_modified()) {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Prompt::CloseTab(id) | Prompt::SwitchFile(id, ..) => {
                let Some(i) = self.tabs.iter().position(|t| t.id == id) else {
                    return;
                };
                if self.tabs[i].is_modified() {
                    self.close_queue.clear();
                    return;
                }
                match then {
                    Prompt::SwitchFile(_, forward, conflicts) => {
                        self.switch_file(i, forward, conflicts)
                    }
                    _ => self.close_tab(i, true),
                }
                if queued {
                    self.ask_next_close();
                }
            }
        }
    }

    fn refresh_saved_folders(&mut self) {
        let mut reused = Vec::new();
        let mut folders = Vec::new();
        let mut text_saved = Vec::new();
        let mut errors = Vec::new();
        for t in &mut self.tabs {
            match &mut t.content {
                Content::Diffs(v) => {
                    if let Some((roots, items)) = v.take_statistics() {
                        reused.push((v.folder, roots, items));
                    }
                    if std::mem::take(&mut v.saved) {
                        folders.push(v.folder);
                    }
                    errors.extend(v.error.take());
                }
                Content::Text(v) => {
                    if std::mem::take(&mut v.saved) {
                        text_saved.push(t.id);
                    }
                }
                _ => {}
            }
        }
        for (folder, roots, items) in reused {
            if !folders.contains(&folder) {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == folder) {
                    if let Content::Folder(view) = tab.content.view_mut() {
                        view.accept_reused_statistics(&roots, items);
                    }
                }
            }
        }
        // A text tab's own buttons (the 3-way merge view's "Save result", say) can write a
        // pane straight to disk without going through `Cmd::Save`; repack the archive this
        // tab was opened from here too, the same as the `Cmd::Save` dispatch itself does.
        // Batched so saving several panes from the same archive in one frame repacks it only
        // once.
        errors.extend(self.after_save(&text_saved));
        if folders.is_empty() {
            for e in errors {
                self.error(e);
            }
            return;
        }
        let (cfg, named) = (self.cfg.clone(), self.named_filters.clone());
        let mut repacked = Vec::new();
        for t in &mut self.tabs {
            let id = t.id;
            match t.content.view_mut() {
                Content::Folder(f) if folders.contains(&id) => {
                    // "All differences" writes straight into the extracted copy, the same
                    // way a child file tab's own save does; repack any archive side it
                    // touched before refreshing the listing (see `save_origin_folder_archive`
                    // for the same pattern keyed by a tab's `Origin` instead of `DiffsView`'s
                    // `folder`).
                    for s in 0..f.n() {
                        if f.is_archive_side(s) {
                            f.mark_archive_dirty(s);
                        }
                        f.mark_remote_dirty(s);
                    }
                    let (w, failed) = f.save_archives();
                    if !w.is_empty() || f.has_remote_changes() {
                        repacked.push(id);
                    }
                    errors.extend(failed);
                    f.refresh(&cfg, &named);
                }
                Content::Text(v) => v.check_disk(),
                _ => {}
            }
        }
        repacked.extend(self.outer_archive_tabs(&[]));
        let slow = self.slow_archives(&folders);
        if slow.is_empty() && self.repack.is_none() {
            errors.extend(self.queue_uploads(&repacked));
        } else {
            self.start_repacks(slow, repacked);
        }
        for e in errors {
            self.error(e);
        }
    }

    /// Writes the HTML report of the active text compare to `path`, on another thread.
    fn export_text_html_to(&mut self, path: PathBuf) {
        let Some(Content::Text(v)) = self.tabs.get(self.active).map(|t| t.content.view()) else {
            return;
        };
        let job = v.html_report_job(&self.cfg.rules, self.cfg.report_detail);
        self.spawn_report(path, job);
    }

    /// Asks where to save an HTML report, suggesting `name`, then writes what `job` makes on
    /// another thread.
    fn write_html_report(
        &mut self,
        title: &str,
        name: &str,
        job: impl FnOnce() -> String + Send + 'static,
    ) {
        if let Some(path) = self.html_report_path(title, name) {
            self.spawn_report(path, job);
        }
    }

    /// Where to save an HTML report, unless one is still being written.
    fn html_report_path(&mut self, title: &str, name: &str) -> Option<PathBuf> {
        self.report_path(title, name, &[HTML])
    }

    /// Where to save a report of one of the types `filters` (name, extensions), unless one is
    /// still being written. A path without one of their extensions gets ".html".
    fn report_path(
        &mut self,
        title: &str,
        name: &str,
        filters: &[(&str, &[&str])],
    ) -> Option<PathBuf> {
        if self.report_job.is_some() {
            self.notify(tr("msg.report_writing"));
            return None;
        }
        // Without an extension, the dialog adds the one of the type picked.
        let mut dlg = rfd::FileDialog::new().set_title(title);
        for (kind, exts) in filters {
            dlg = dlg.add_filter(*kind, exts);
        }
        let path = dlg
            .set_file_name(name.strip_suffix(".html").unwrap_or(name))
            .ask_save()?;
        let ext = crate::core::text::extension(&path);
        let known = filters.iter().any(|(_, exts)| exts.contains(&ext.as_str()));
        Some(if known { path } else { with_html_ext(path) })
    }

    fn spawn_report(&mut self, path: PathBuf, job: impl FnOnce() -> String + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let file = path.clone();
        std::thread::spawn(move || {
            let written = crate::core::fsutil::write_atomic_with(&file, job().as_bytes(), false);
            let _ = tx.send(written.map_err(|e| format!("{e:#}")));
        });
        self.report_job = Some((path, rx));
        self.notify(tr("msg.report_writing"));
    }

    /// Announces a saved report, and opens it in the browser when it is HTML and set to.
    fn report_saved(&mut self, path: &Path) {
        let print = std::mem::take(&mut self.report_opens);
        if !print {
            self.notify(trf("msg.saved", &[("file", path.display().to_string())]));
        }
        let html = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"));
        if print || (html && self.cfg.open_reports) {
            if let Err(e) = crate::ui::folder_view::system_open(path) {
                self.error(e);
            }
        }
    }

    /// Announces a report written on another thread once it is done.
    fn poll_report(&mut self, ctx: &egui::Context) {
        let Some((path, rx)) = &self.report_job else {
            return;
        };
        let done = match rx.try_recv() {
            Ok(r) => Some(r),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err(format!("{}: {}", path.display(), tr("status.error"))))
            }
        };
        let path = path.clone();
        match done {
            None => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            Some(Ok(())) => {
                self.report_job = None;
                self.report_saved(&path);
            }
            Some(Err(e)) => {
                self.report_job = None;
                self.report_opens = false;
                self.error(e);
            }
        }
    }

    /// Saves the active text compare with its bookmarks and their comments as one file.
    fn save_comparison(&mut self) {
        if matches!(
            self.tabs.get(self.active).map(|t| &t.content),
            Some(Content::Folder(_))
        ) {
            self.save_folder_review(false);
            return;
        }
        let Some(Content::Text(v)) = self.tabs.get(self.active).map(|t| t.content.view()) else {
            self.error(tr("msg.text_compare_only"));
            return;
        };
        let Some(mut path) = rfd::FileDialog::new()
            .set_title(tr("menu.save_comparison"))
            .add_filter(tr("label.saved_compare"), &[saved::EXT])
            .set_file_name(format!("comparison.{}", saved::EXT))
            .ask_save()
        else {
            return;
        };
        if text::extension(&path) != saved::EXT {
            path.set_extension(saved::EXT);
        }
        match v.saved_compare().save(&path) {
            Ok(warning) => self.notify(crate::core::fsutil::saved_status(
                path.display().to_string(),
                warning,
            )),
            Err(e) => self.error(e.to_string()),
        }
    }

    fn save_folder_review(&mut self, selected_only: bool) {
        let Some(Content::Folder(view)) = self.tabs.get(self.active).map(|t| &t.content) else {
            return;
        };
        let title = view
            .review_export_size_hint(selected_only)
            .map(|bytes| {
                crate::i18n::trf(
                    "review.save_with_estimate",
                    &[("size", crate::core::report::fmt_size(Some(bytes)))],
                )
            })
            .unwrap_or_else(|| tr("review.save").to_string());
        let Some(mut path) = rfd::FileDialog::new()
            .set_title(&title)
            .add_filter(tr("review.label"), &[crate::core::review::EXT])
            .set_file_name(format!("review.{}", crate::core::review::EXT))
            .ask_save()
        else {
            return;
        };
        path.set_extension(crate::core::review::EXT);
        match view.save_review(&path, selected_only) {
            Ok(warning) => self.notify(crate::core::fsutil::saved_status(
                path.display().to_string(),
                warning,
            )),
            Err(e) => self.error(format!("{e:#}")),
        }
    }

    fn show_statistics(&mut self) {
        self.stats_dlg = match self.tabs.get(self.active).map(|t| t.content.view()) {
            Some(Content::Text(v)) => {
                let stats = v.statistics();
                let row = |key: &'static str, f: fn(&crate::core::diff::Stats) -> usize| {
                    (
                        tr(key).to_string(),
                        stats.iter().map(|(_, s)| f(s).to_string()).collect(),
                    )
                };
                Some(StatsDialog {
                    columns: stats.iter().map(|(name, _)| name.clone()).collect(),
                    rows: vec![
                        row("stats.identical_lines", |s| s.identical),
                        row("stats.changed_lines", |s| s.changed),
                        row("stats.added_lines", |s| s.added),
                        row("stats.removed_lines", |s| s.removed),
                        row("stats.ignored_lines", |s| s.ignored),
                        row("stats.differences", |s| s.differences),
                    ],
                })
            }
            Some(Content::Folder(v)) => Some(StatsDialog {
                columns: vec![String::new()],
                rows: v
                    .statistics()
                    .into_iter()
                    .map(|(k, v)| (k, vec![v]))
                    .collect(),
            }),
            _ => {
                self.error(tr("msg.stats_unavailable"));
                None
            }
        };
    }

    /// Relative change location for the active tab selection, if one can be named safely.
    fn current_change_location(&self) -> Option<crate::core::change_explorer::ChangeLocation> {
        use crate::core::change_explorer::ChangeLocation;
        let tab = self.tabs.get(self.active)?;
        match tab.content.view() {
            Content::Text(v) => {
                // Prefer the folder-relative path when this tab was opened from a folder
                // compare; otherwise a basename that both folder and text Go to can match.
                let file = tab
                    .origin
                    .as_ref()
                    .map(|o| o.rel.replace('\\', "/"))
                    .or_else(|| {
                        tab.folder_item
                            .as_ref()
                            .map(|(_, rel)| rel.replace('\\', "/"))
                    })
                    .or_else(|| {
                        tab.source
                            .first()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                            .or_else(|| {
                                v.panes.iter().find_map(|p| {
                                    p.doc.path.as_ref().and_then(|path| {
                                        path.file_name().map(|n| n.to_string_lossy().into_owned())
                                    })
                                })
                            })
                    })
                    .filter(|s| !s.is_empty())?;
                if let Some(loc) = v.structured_or_table_location(file.clone()) {
                    return Some(loc);
                }
                Some(match v.cur_block {
                    Some(block) => ChangeLocation::TextHunk { file, block },
                    None => ChangeLocation::FolderFile { file },
                })
            }
            Content::Folder(v) => {
                let file = v.selected_rel_path()?;
                Some(match v.docked_block() {
                    Some(block) => ChangeLocation::TextHunk { file, block },
                    None => ChangeLocation::FolderFile { file },
                })
            }
            Content::Diffs(v) => {
                let (f, h) = v.current_change_anchor()?;
                let file = v.file_rel(f)?;
                Some(match v.block_at(f, h) {
                    Some(block) => ChangeLocation::TextHunk { file, block },
                    None => ChangeLocation::FolderFile { file },
                })
            }
            Content::Binary(v) => {
                let file = tab
                    .origin
                    .as_ref()
                    .map(|o| o.rel.replace('\\', "/"))
                    .or_else(|| {
                        tab.folder_item
                            .as_ref()
                            .map(|(_, rel)| rel.replace('\\', "/"))
                    })
                    .or_else(|| {
                        tab.source
                            .first()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                    })
                    .filter(|s| !s.is_empty())?;
                v.change_location(file)
            }
            _ => None,
        }
    }

    fn copy_change_location(&mut self, ctx: &egui::Context) {
        match self.current_change_location() {
            Some(loc) => {
                ctx.copy_text(crate::core::change_explorer::encode_location(&loc));
                self.push_toast(tr("msg.change_location_copied").into(), false, None);
            }
            None => {
                self.push_toast(tr("msg.change_location_unavailable").into(), true, None);
            }
        }
    }

    fn show_comparison_diagnostics(&mut self) {
        use crate::core::diagnostics::{DiagnosticResult, RawEquality};
        self.diagnostics_dlg = match self.tabs.get(self.active).map(|t| t.content.view()) {
            Some(Content::Text(v)) => {
                let (d, rules) = v.comparison_diagnostics();
                let raw = match d.raw_bytes {
                    RawEquality::Equal => tr("diagnostics.equal"),
                    RawEquality::Different => tr("diagnostics.different"),
                    RawEquality::Unavailable => tr("diagnostics.unavailable"),
                };
                let result = match d.result {
                    DiagnosticResult::Identical => tr("diagnostics.result_identical"),
                    DiagnosticResult::IdenticalAfterIgnore => {
                        tr("diagnostics.result_identical_ignored")
                    }
                    DiagnosticResult::Different => tr("diagnostics.result_different"),
                };
                let rules_text = if rules.is_empty() {
                    tr("diagnostics.defaults").to_string()
                } else {
                    rules.join("; ")
                };
                let ignored = trf(
                    "diagnostics.ignored_value",
                    &[
                        ("blocks", d.ignored_blocks.to_string()),
                        ("lines", d.ignored_lines.to_string()),
                    ],
                );
                let mut rows = vec![
                    (tr("diagnostics.raw_bytes").to_string(), raw.to_string()),
                    (
                        tr("diagnostics.encodings").to_string(),
                        d.encodings.join(" / "),
                    ),
                    (
                        tr("diagnostics.line_endings").to_string(),
                        d.line_endings.join(" / "),
                    ),
                    (tr("diagnostics.effective_rules").to_string(), rules_text),
                    (tr("diagnostics.ignored_blocks").to_string(), ignored),
                    (
                        tr("diagnostics.effective_differences").to_string(),
                        d.effective_differences.to_string(),
                    ),
                    (tr("diagnostics.result").to_string(), result.to_string()),
                ];
                for note in &d.notes {
                    rows.push((tr("diagnostics.note").to_string(), tr(note).to_string()));
                }
                for extra in &d.extras {
                    rows.push((tr(extra.label).to_string(), extra.value.clone()));
                }
                // Clipboard must match the dialog (localized), not English keys from summary_text.
                let summary = rows
                    .iter()
                    .map(|(k, v)| format!("{k}\t{v}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                Some(DiagnosticsDialog { rows, summary })
            }
            _ => {
                self.error(tr("msg.diagnostics_unavailable"));
                None
            }
        };
    }

    fn diagnostics_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = &self.diagnostics_dlg else {
            return;
        };
        let mut keep = true;
        let modal = widgets::modal(ctx, egui::Id::unique("diagnostics_dialog")).show(ctx, |ui| {
            // A value wraps rather than hiding its end: the note is a sentence.
            fn cell(ui: &mut egui::Ui, width: f32, text: egui::RichText, wrap: bool) {
                let height = ui.spacing().interact_size.y.max(22.0);
                ui.allocate_ui_with_layout(
                    vec2(width, height),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(width);
                        ui.set_max_width(width);
                        let label = egui::Label::new(text);
                        ui.add(if wrap { label.wrap() } else { label.truncate() });
                    },
                );
            }
            widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
            if widgets::dialog_title_info(ui, &plain(tr("menu.comparison_diagnostics"))) {
                keep = false;
            }
            widgets::dialog_hint(ui, tr("diagnostics.hint"));
            ui.add_space(widgets::SECTION_GAP);
            let p = pal(ui);
            let avail = ui.available_width();
            let label_w = (avail * 0.38).max(140.0);
            let val_w = (avail - label_w - 16.0).max(120.0);
            egui::ScrollArea::vertical()
                .max_height(widgets::list_height(ui.ctx(), 320.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(avail);
                    egui::Grid::new("diagnostics_grid")
                        .num_columns(2)
                        .striped(true)
                        .spacing([16.0, 8.0])
                        .show(ui, |ui| {
                            for (label, value) in &d.rows {
                                let highlight = label == tr("diagnostics.result");
                                let name = if highlight {
                                    egui::RichText::new(label)
                                        .font(theme::semibold(theme::size::control()))
                                } else {
                                    egui::RichText::new(label)
                                };
                                cell(ui, label_w, name, false);
                                let mut num = egui::RichText::new(value);
                                if highlight {
                                    num = num.color(p.accent).strong();
                                }
                                cell(ui, val_w, num, true);
                                ui.end_row();
                            }
                        });
                });
            widgets::dialog_footer(ui, |ui| {
                if widgets::secondary_button(ui, tr("btn.close")).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    keep = false;
                }
                if widgets::secondary_button(ui, tr("btn.copy")).clicked() {
                    ui.ctx().copy_text(d.summary.clone());
                }
            });
        });
        if !keep || modal.should_close() {
            self.diagnostics_dlg = None;
        }
    }

    /// Offers the active folder comparison to save as a job file.
    fn begin_save_job(&mut self) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let Content::Folder(v) = tab.content.view() else {
            self.error(tr("msg.job_folder_only"));
            return;
        };
        // A web page, an archive or two revisions are compared through temporary copies,
        // which a job run later would not find; a folder compared with a revision is not.
        let temps = tab.shown_temps();
        let temps: Vec<&std::path::Path> = temps.iter().map(|t| t.path()).collect();
        if v.job_needs_copies(&temps) {
            self.error(tr("msg.job_temp_folders"));
            return;
        }
        let name = report::html_file_name(&v.display_roots);
        let stem = name.strip_suffix(".html").unwrap_or(&name).to_string();
        self.save_job = Some(crate::ui::job_dialog::SaveJob::new(
            v.as_job(&self.cfg),
            &stem,
        ));
    }

    fn save_job_dialog(&mut self, ctx: &egui::Context) {
        use crate::ui::job_dialog::SaveStep;
        let Some(d) = self.save_job.as_mut() else {
            return;
        };
        match d.show(ctx) {
            Some(SaveStep::Close) => self.save_job = None,
            Some(SaveStep::Save) => {
                let name = format!("{}.oxjob", d.name.trim()).replace(['/', '\\'], "_");
                let Some(path) = rfd::FileDialog::new()
                    .set_title(tr("dlg.save_job"))
                    .add_filter(tr("label.job"), &["oxjob"])
                    .set_file_name(name)
                    .ask_save()
                else {
                    return;
                };
                match d.write(&path) {
                    Ok(warning) => {
                        self.save_job = None;
                        self.notify(crate::core::fsutil::saved_status(
                            path.display().to_string(),
                            warning,
                        ));
                    }
                    Err(e) => d.failed(e),
                }
            }
            None => {}
        }
    }

    /// Reads the job file at `path` and runs it, or first asks when it changes folders.
    pub fn start_run_job(&mut self, path: PathBuf) {
        let mut run = crate::ui::job_dialog::RunJob::new(path);
        if !run.needs_confirmation() {
            run.start(self.stored_cfg(), false);
        }
        self.run_job = Some(run);
    }

    fn run_job_dialog(&mut self, ctx: &egui::Context) {
        use crate::ui::job_dialog::RunStep;
        let cfg = self.stored_cfg();
        let Some(d) = self.run_job.as_mut() else {
            return;
        };
        match d.show(ctx) {
            Some(RunStep::Close) => self.run_job = None,
            Some(RunStep::Start { yes }) => d.start(cfg, yes),
            Some(RunStep::Open(path)) => {
                if let Err(e) = crate::ui::folder_view::system_open(&path) {
                    self.error(e);
                }
            }
            Some(RunStep::Compare(paths)) => {
                self.run_job = None;
                self.open(OpenRequest {
                    paths,
                    ..Default::default()
                });
            }
            Some(RunStep::CompareRevision(path, rev)) => {
                self.run_job = None;
                self.open_git_revision(&path, &rev, None);
            }
            None => {}
        }
    }

    fn stats_dialog(&mut self, ctx: &egui::Context) {
        /// Full-width label or value cell so every row fills the dialog (no shrink-to-text).
        fn stats_cell(
            ui: &mut egui::Ui,
            width: f32,
            text: egui::RichText,
            right: bool,
        ) -> egui::Response {
            let height = ui.spacing().interact_size.y.max(22.0);
            let layout = if right {
                Layout::right_to_left(Align::Center)
            } else {
                Layout::left_to_right(Align::Center)
            };
            ui.allocate_ui_with_layout(vec2(width, height), layout, |ui| {
                ui.set_min_width(width);
                ui.add(egui::Label::new(text).truncate())
            })
            .inner
        }

        let Some(d) = &self.stats_dlg else {
            return;
        };
        let mut keep = true;
        let n_vals = d.columns.len().max(1);
        let has_headers = d.columns.iter().any(|c| !c.is_empty());
        let modal = widgets::modal(ctx, egui::Id::unique("stats_dialog")).show(ctx, |ui| {
            // Tier by how many pair columns we show; never shrink to the numbers alone.
            let width = match n_vals {
                1 => widgets::dialog_size::SMALL,
                2 => widgets::dialog_size::FORM,
                _ => widgets::dialog_size::LARGE,
            };
            widgets::fixed_dialog(ui, width);
            if widgets::dialog_title_info(ui, &plain(tr("menu.statistics"))) {
                keep = false;
            }
            widgets::dialog_hint(ui, tr("stats.hint"));
            ui.add_space(widgets::SECTION_GAP);
            let p = pal(ui);
            let col_gap = 16.0_f32;
            let avail = ui.available_width();
            // Value columns share the right side equally; the metric label takes the rest.
            let val_w = ((avail * 0.48) / n_vals as f32).max(72.0);
            let gaps = col_gap * n_vals as f32;
            let label_w = (avail - gaps - val_w * n_vals as f32).max(140.0);
            let diff_label = tr("stats.differences");
            let different_label = tr("stats.different");
            egui::ScrollArea::vertical()
                .max_height(widgets::list_height(ui.ctx(), 280.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(avail);
                    egui::Grid::new("stats_grid")
                        .num_columns(n_vals + 1)
                        .striped(true)
                        .spacing([col_gap, 8.0])
                        .min_col_width(0.0)
                        .show(ui, |ui| {
                            if has_headers {
                                stats_cell(ui, label_w, egui::RichText::new(""), false);
                                for c in &d.columns {
                                    stats_cell(
                                        ui,
                                        val_w,
                                        egui::RichText::new(c)
                                            .font(theme::semibold(theme::size::small()))
                                            .color(p.text_dim),
                                        true,
                                    );
                                }
                                ui.end_row();
                            }
                            for (label, values) in &d.rows {
                                let highlight = label == diff_label || label == different_label;
                                let name = if highlight {
                                    egui::RichText::new(label)
                                        .font(theme::semibold(theme::size::control()))
                                } else {
                                    egui::RichText::new(label)
                                };
                                stats_cell(ui, label_w, name, false);
                                for v in values {
                                    let mut num = egui::RichText::new(v).monospace();
                                    if highlight {
                                        num = num.color(p.accent).strong();
                                    }
                                    stats_cell(ui, val_w, num, true);
                                }
                                ui.end_row();
                            }
                        });
                });
            widgets::dialog_footer(ui, |ui| {
                if widgets::secondary_button(ui, tr("btn.close")).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    keep = false;
                }
                if widgets::secondary_button(ui, tr("btn.copy")).clicked() {
                    let mut text = String::new();
                    if has_headers {
                        text.push_str(&format!("\t{}\n", d.columns.join("\t")));
                    }
                    for (label, values) in &d.rows {
                        text.push_str(&format!("{label}\t{}\n", values.join("\t")));
                    }
                    ui.ctx().copy_text(text);
                }
            });
        });
        if !keep || modal.should_close() {
            self.stats_dlg = None;
        }
    }

    fn git_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.git_dlg.take() else {
            return;
        };
        let path = PathBuf::from(d.path.trim());
        if let Some(job) = &d.commits_job {
            match job.rx.try_recv() {
                Ok(commits) => {
                    d.commits = commits;
                    d.commits_for = job.path.clone();
                    d.commits_job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => d.commits_job = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
        }
        if let Some((for_path, rx)) = &d.hint_job {
            match rx.try_recv() {
                Ok(hint) => {
                    // a hint for a path typed over since is not shown
                    if *for_path == d.path {
                        d.rev_hint = hint;
                    }
                    d.hint_for = for_path.clone();
                    d.hint_job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => d.hint_job = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
            }
        }
        if d.typed.0 != d.path {
            d.typed = (d.path.clone(), std::time::Instant::now());
        }
        // The hint looks through every parent folder (slow on a network share), so it is found
        // once typing pauses, one path at a time, as the log is.
        let hint_wait = GIT_LOG_DELAY.saturating_sub(d.typed.1.elapsed());
        if d.hint_for != d.path && d.hint_job.is_none() {
            if hint_wait.is_zero() {
                let (tx, rx) = std::sync::mpsc::channel();
                let p = path.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(vcs::Vcs::of(&p).rev_hint());
                });
                d.hint_job = Some((d.path.clone(), rx));
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            } else {
                ctx.request_repaint_after(hint_wait);
            }
        }
        let started_for = d.commits_job.as_ref().map(|j| j.path.as_str());
        let pending = d.commits_for != d.path && started_for != Some(d.path.as_str());
        let running = d.commits_job.as_ref().map(|j| j.started.elapsed());
        match log_step(pending, d.typed.1.elapsed(), running) {
            LogStep::Idle => {}
            LogStep::WaitFor(wait) => ctx.request_repaint_after(wait),
            LogStep::Start => {
                let (tx, rx) = std::sync::mpsc::channel();
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let (p, stop) = (path.clone(), cancel.clone());
                std::thread::spawn(move || {
                    let commits = if p.exists() {
                        vcs::recent_revisions(&p, 20, &stop)
                    } else {
                        Vec::new()
                    };
                    let _ = tx.send(commits);
                });
                // replacing an earlier path's job drops it, which stops its process
                d.commits_job = Some(LogJob {
                    path: d.path.clone(),
                    rx,
                    started: std::time::Instant::now(),
                    cancel,
                });
            }
        }
        if d.commits_for != d.path {
            d.commits.clear();
        }
        let (mut keep, mut go) = (true, false);
        let modal = widgets::modal(ctx, egui::Id::unique("git_dialog")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::LARGE);
            let covered = egui::Popup::is_any_open(ui.ctx());
            let keys = (!covered).then(|| widgets::DialogKeys::begin(ui));
            let moved = keys.as_ref().is_some_and(widgets::DialogKeys::moved);
            if widgets::dialog_title(ui, &plain(tr("menu.git_compare"))) {
                keep = false;
            }
            widgets::dialog_hint(ui, tr("hint.git_compare"));
            ui.add_space(widgets::SECTION_GAP);
            let mut path_r = None;
            let mut rev_r = None;
            egui::Grid::new("git_grid")
                .num_columns(2)
                .spacing(widgets::FORM_SPACING)
                .show(ui, |ui| {
                    // The buttons after each field are as wide as a control is tall, so the
                    // fields stop at one edge and the buttons line up in columns.
                    let button_w = widgets::icon_button_size(ui).x + ui.spacing().item_spacing.x;
                    let caption = ui.label(tr("label.path")).id;
                    widgets::button_row(ui, |ui| {
                        let width = widgets::field_width(ui, f32::INFINITY, 2.0 * button_w);
                        path_r = Some(
                            ui.add(egui::TextEdit::singleline(&mut d.path).desired_width(width))
                                .labelled_by(caption),
                        );
                        if widgets::icon_button(ui, Icon::File, tr("btn.browse_file")).clicked() {
                            if let Some(p) = rfd::FileDialog::new().ask_file() {
                                d.path = p.display().to_string();
                            }
                        }
                        if widgets::icon_button(ui, Icon::Folder, tr("btn.browse_folder")).clicked()
                        {
                            if let Some(p) = rfd::FileDialog::new().ask_folder() {
                                d.path = p.display().to_string();
                            }
                        }
                    });
                    ui.end_row();
                    let caption = ui.label(tr("label.revision")).id;
                    widgets::button_row(ui, |ui| {
                        let width = widgets::field_width(ui, f32::INFINITY, button_w);
                        let r = ui
                            .add(
                                egui::TextEdit::singleline(&mut d.rev)
                                    .hint_text(d.rev_hint)
                                    .desired_width(width),
                            )
                            .labelled_by(caption);
                        if !moved && r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            go = true;
                        }
                        rev_r = Some(r);
                        // In the column of the folder button above.
                        let commits = widgets::icon_button_enabled(
                            ui,
                            !d.commits.is_empty(),
                            Icon::Next,
                            tr("label.recent_commits"),
                        );
                        let close = egui::PopupCloseBehavior::CloseOnClickOutside;
                        let popup = egui::Popup::menu(&commits)
                            .close_behavior(close)
                            .frame(widgets::pick_frame(ui));
                        popup.show(|ui| {
                            widgets::pick_list(ui, 440.0, |ui| {
                                widgets::pick_caption(ui, tr("label.recent_commits"));
                                for (hash, subject) in &d.commits {
                                    let text = format!("{hash}  {subject}");
                                    let on = d.rev == *hash;
                                    if widgets::pick_row(ui, on, None, &text, false).clicked() {
                                        d.rev = hash.clone();
                                        ui.close();
                                    }
                                }
                            });
                        });
                    });
                    ui.end_row();
                });
            let mut ok_r = None;
            let mut cancel_r = None;
            widgets::dialog_footer(ui, |ui| {
                let ok = widgets::primary_button(ui, tr("btn.compare"));
                if ok.clicked() {
                    go = true;
                }
                let cancel = widgets::secondary_button(ui, tr("btn.cancel"));
                if cancel.clicked() || (!covered && ui.input(|i| i.key_pressed(Key::Escape))) {
                    keep = false;
                }
                ok_r = Some(ok);
                cancel_r = Some(cancel);
            });
            if let (Some(keys), Some(path), Some(rev), Some(ok), Some(cancel)) = (
                keys,
                path_r.as_ref(),
                rev_r.as_ref(),
                ok_r.as_ref(),
                cancel_r.as_ref(),
            ) {
                keys.end(ui.ctx(), &[path, rev, ok, cancel]);
            }
        });
        if modal.should_close() {
            keep = false;
        }
        if go && !d.path.trim().is_empty() {
            let rev = d.rev.clone();
            self.open_git_revision(&path, &rev, Some(d));
        } else if keep {
            self.git_dlg = Some(d);
        }
    }

    /// *Compare Revisions…*: the form, and starting the capture it asks for.
    fn revisions_dialog(&mut self, ctx: &egui::Context) {
        use super::revisions_dialog::Action;
        let Some(mut d) = self.revisions_dlg.take() else {
            return;
        };
        match d.ui(ctx) {
            Action::Keep => self.revisions_dlg = Some(d),
            Action::Close => {}
            Action::Compare(req) => self.start_revisions(req, d),
        }
    }

    /// Captures the two revisions `req` names on another thread; `d` is the form to show
    /// again should that fail.
    fn start_revisions(
        &mut self,
        req: crate::core::revisions::Request,
        d: super::revisions_dialog::RevisionsDialog,
    ) {
        // One capture at a time: another started meanwhile waits its turn, not replacing it.
        if self.revisions_load.is_some() {
            self.pending_revisions.push_back(PendingRevision {
                req,
                activate: true,
                pinned: false,
                persist: false,
                insert_at: None,
            });
            return;
        }
        let label = format!(
            "{} @ {} … {}",
            req.path.display(),
            req.left.trim(),
            req.right.trim()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancel.clone();
        let captured = req.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::core::revisions::capture(&captured, &stop));
        });
        self.revisions_load = Some(RevisionsLoad {
            label,
            rx,
            cancel,
            dialog: d,
            activate: true,
            req,
            pinned: false,
            persist: false,
            insert_at: None,
        });
    }

    fn start_revisions_with(
        &mut self,
        pending: PendingRevision,
        d: super::revisions_dialog::RevisionsDialog,
    ) {
        self.start_revisions(pending.req, d);
        if let Some(load) = self.revisions_load.as_mut() {
            load.activate = pending.activate;
            load.pinned = pending.pinned;
            load.persist = pending.persist;
            load.insert_at = pending.insert_at;
        }
    }

    /// Shows that two revisions are being captured, with a button to stop, and opens their
    /// compare once both are.
    fn revisions_load_dialog(&mut self, ctx: &egui::Context) {
        if self.revisions_load.is_none() && self.revisions_dlg.is_none() {
            if let Some(pending) = self.pending_revisions.pop_front() {
                let d = super::revisions_dialog::RevisionsDialog::from_request(&pending.req);
                self.start_revisions_with(pending, d);
            }
        }
        let Some(load) = self.revisions_load.take() else {
            return;
        };
        let result = match load.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("{}", tr("status.error")))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if widgets::progress_modal(
                    ctx,
                    egui::Id::unique("revisions_load_dialog"),
                    &plain(tr("menu.compare_revisions")),
                    &trf("msg.reading_revision", &[("name", load.label.clone())]),
                    true,
                ) {
                    load.cancel
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                self.revisions_load = Some(load);
                return;
            }
        };
        let stopped = load.cancel.load(std::sync::atomic::Ordering::Relaxed);
        let mut dialog = load.dialog;
        let activate = load.activate;
        let pinned = load.pinned;
        let insert_at = load.insert_at;
        let prev = self.tabs.get(self.active).map(|t| t.id);
        if let Err(e) = result.and_then(|capture| self.show_revisions(capture)) {
            // Back to the form, which says what went wrong: never an empty compare.
            dialog.error = (!stopped).then(|| format!("{e:#}"));
            self.revisions_dlg = Some(dialog);
        } else {
            let id = self.tabs.last().map(|t| t.id);
            if let Some(at) = insert_at {
                self.place_last_tab(at);
            }
            if pinned {
                if let Some(id) = id {
                    if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                        t.pinned = true;
                    }
                }
                self.keep_pinned_first();
            }
            if activate {
                if let Some(id) = id {
                    if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                        self.active = i;
                    }
                }
            } else if let Some(id) = prev {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.active = i;
                }
            }
        }
    }

    /// Moves the tab just opened to `at`, so a restored session keeps its saved order.
    fn place_last_tab(&mut self, at: usize) {
        if self.tabs.is_empty() {
            return;
        }
        let tab = self.tabs.pop().unwrap();
        let at = at.min(self.tabs.len());
        self.tabs.insert(at, tab);
    }

    /// Opens the compare of two captured revisions: both sides read-only, labeled with the
    /// revisions, their copies kept as long as the tab is open.
    fn show_revisions(&mut self, capture: crate::core::revisions::Capture) -> anyhow::Result<()> {
        let labels = capture.labels();
        let pins = capture.pins.clone();
        let recent = capture.request.recent_entry();
        let paths = capture.paths.to_vec();
        if !capture.skipped.is_empty() {
            self.notify(trf(
                "revisions.skipped",
                &[
                    ("n", capture.skipped.len().to_string()),
                    ("paths", capture.skipped.join(", ")),
                ],
            ));
        }
        let temps = capture.into_temps();
        if paths.iter().all(|p| p.is_dir()) {
            let filter = self.cfg.filter.clone();
            let mut v = FolderView::new(
                paths,
                labels.to_vec(),
                temps,
                &filter,
                &self.named_filters,
                &self.cfg,
            );
            v.read_only.fill(true);
            self.push_tab(Content::Folder(v), Vec::new());
            if let Some(t) = self.tabs.last_mut() {
                t.recent = Some(recent.clone());
                t.pins = pins;
            }
            self.cfg.add_recent_compare(&recent);
            return Ok(());
        }
        let tabs = self.tabs.len();
        self.try_open(OpenRequest {
            paths: paths.clone(),
            descriptions: labels.iter().cloned().map(Some).collect(),
            read_only: vec![true, true],
            skip_recent: true,
            wait: true,
            ..Default::default()
        })?;
        // The copies are gone with their tab: not paths to offer again.
        for p in &paths {
            let p = p.display().to_string();
            self.cfg.recent_paths.retain(|r| *r != p);
        }
        anyhow::ensure!(self.tabs.len() > tabs, "{}", tr("status.error"));
        if let Some(t) = self.tabs.last_mut() {
            t.temps = temps.into_iter().map(std::sync::Arc::new).collect();
            t.recent = Some(recent.clone());
            t.pins = pins;
        }
        self.cfg.add_recent_compare(&recent);
        Ok(())
    }

    /// Saves what the active tab compares as a project file.
    fn save_project(&mut self) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if tab.source.len() < 2 && tab.revision.is_none() && tab.revisions().is_none() {
            self.error(tr("msg.project_needs_files"));
            return;
        }
        let Some(proj) = tab.project() else {
            return;
        };
        let Some(mut path) = rfd::FileDialog::new()
            .set_title(tr("menu.save_project"))
            .add_filter(tr("label.project"), &[project::EXT])
            .set_file_name(format!("compare.{}", project::EXT))
            .ask_save()
        else {
            return;
        };
        if text::extension(&path) != project::EXT {
            path.set_extension(project::EXT);
        }
        match proj.relative_to(&path).and_then(|p| p.save(&path)) {
            Ok(warning) => self.notify(crate::core::fsutil::saved_status(
                path.display().to_string(),
                warning,
            )),
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Applies a unified diff: every patched file opens next to its original, to be reviewed and
    /// saved.
    fn apply_patch(&mut self) {
        if let Some(patch_path) = rfd::FileDialog::new()
            .set_title(tr("menu.apply_patch"))
            .add_filter(tr("label.patch_files"), &["patch", "diff"])
            .ask_file()
        {
            self.apply_patch_file(&patch_path);
        }
    }

    /// Opens the files `patch_path` changes, patched, each in a tab to review before saving.
    fn apply_patch_file(&mut self, patch_path: &Path) {
        let parsed = std::fs::read(patch_path)
            .map_err(|e| e.to_string())
            .and_then(|b| patch::parse_unified(&text::decode(&b, None).0));
        let files = match parsed {
            Ok(f) => f,
            Err(e) => return self.error(format!("{}: {e}", patch_path.display())),
        };
        let mut base = patch_path.parent().unwrap_or(Path::new("")).to_path_buf();
        let mut targets: Vec<Option<PathBuf>> = files.iter().map(|f| f.locate(&base)).collect();
        if targets.iter().all(Option::is_none) && !files.iter().all(|f| f.creates_file()) {
            if files.len() == 1 {
                let Some(p) = rfd::FileDialog::new()
                    .set_title(trf("dlg.patch_target", &[("file", files[0].name().into())]))
                    .set_directory(&base)
                    .ask_file()
                else {
                    return;
                };
                targets[0] = Some(p);
            } else {
                let Some(dir) = rfd::FileDialog::new()
                    .set_title(tr("dlg.patch_folder"))
                    .set_directory(&base)
                    .ask_folder()
                else {
                    return;
                };
                targets = files.iter().map(|f| f.locate(&dir)).collect();
                base = dir;
            }
        }
        const MAX_TABS: usize = 20;
        let mut problems: Vec<String> = Vec::new();
        let mut opened = 0;
        for (f, target) in files.iter().zip(targets) {
            let path = match target {
                Some(p) => p,
                None if f.creates_file()
                    && Path::new(f.new_name.trim_start_matches("b/"))
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_))) =>
                {
                    base.join(f.new_name.trim_start_matches("b/"))
                }
                None => {
                    problems.push(trf("msg.patch_no_target", &[("file", f.name().into())]));
                    continue;
                }
            };
            if opened == MAX_TABS {
                problems.push(trf("msg.patch_too_many", &[("n", MAX_TABS.to_string())]));
                break;
            }
            let original = if path.exists() {
                match text::load_doc(&path, None) {
                    Ok(d) => d,
                    Err(e) => {
                        problems.push(format!("{}: {e}", path.display()));
                        continue;
                    }
                }
            } else {
                TextDoc::empty(Some(path.clone()))
            };
            let (raw, original_newline) = match patch::document_lines(&original) {
                Ok(lines) => lines,
                Err(e) => {
                    problems.push(e);
                    continue;
                }
            };
            let result = patch::apply(&raw, f);
            let mut left = original.clone();
            left.read_only = true;
            left.description = Some(format!("{} ({})", path.display(), tr("label.original")));
            let bytes = text::join_lines(
                &result.lines,
                text::Eol::Lf,
                result.final_newline.unwrap_or(original_newline),
            );
            let mut right = text::doc_from_bytes(
                original.path.clone(),
                bytes.as_bytes(),
                Some(text::TextEncoding::Utf8),
            );
            right.preserve_eols = true;
            right.modified = true;
            right.description = Some(format!("{} ({})", path.display(), tr("label.patched")));
            let mut v = TextView::new(vec![left, right], &self.cfg);
            v.status = if result.failed.is_empty() {
                trf("msg.patch_applied", &[("n", f.hunks.len().to_string())])
            } else {
                let list: Vec<String> = result.failed.iter().map(usize::to_string).collect();
                let msg = trf(
                    "msg.hunks_failed",
                    &[
                        ("file", path.display().to_string()),
                        ("hunks", list.join(", ")),
                    ],
                );
                problems.push(msg.clone());
                msg
            };
            self.push_tab(Content::Text(v), Vec::new());
            opened += 1;
        }
        if !problems.is_empty() {
            self.error(problems.join("\n"));
        } else if opened > 0 {
            self.notify(trf("msg.patch_review", &[("n", opened.to_string())]));
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // A Go to dialog is as good as typing, also with the focus on one of its buttons: the
        // keys of the view behind it, such as copying a difference, stay away.
        let going = match self.tabs.get(self.active).map(|t| t.content.view()) {
            Some(Content::Text(v)) => v.goto.is_some(),
            Some(Content::Binary(v)) => v.goto.is_some(),
            Some(Content::Folder(v)) => v.has_dialog(),
            _ => false,
        };
        let typing = going
            || widgets::typing(ctx)
            || ctx.memory(|m| m.has_focus(egui::Id::unique("vertical_tab_splitter")));
        // A More menu opened in one tab is not shown open in another.
        widgets::set_overflow_owner(ctx, self.tabs.get(self.active).map_or(0, |t| t.id));
        // Open menus, context menus, popups and toolbars' More menus take Escape to close.
        // A name being typed on the start page is dropped once a comparison covers the page.
        if !self.tabs.is_empty() {
            self.recent_rename = None;
        }
        let escape_reserved = egui::Popup::is_any_open(ctx)
            || widgets::overflow_menu_open(ctx)
            // Escape leaves the name of a recent comparison as it was.
            || self.recent_rename.is_some()
            || match self.tabs.get(self.active).map(|t| t.content.view()) {
                Some(Content::Text(v)) => v.handles_escape(),
                Some(Content::Binary(v)) => v.find.open || v.goto.is_some(),
                Some(Content::Folder(v)) => v.handles_escape(),
                // In focus mode Escape leaves it first, as in the other views.
                Some(Content::Image(v)) => v.handles_escape() && !self.focus_diff,
                _ => false,
            };
        let text_typed = matches!(
            self.tabs.get(self.active).map(|t| t.content.view()),
            Some(Content::Binary(v)) if v.takes_text()
        ) || matches!(
            self.tabs.get(self.active).map(|t| t.content.view()),
            Some(Content::Text(v)) if v.takes_text()
        );
        let types_into_pane = match self.tabs.get(self.active).map(|t| t.content.view()) {
            Some(Content::Text(v)) => v.types_into_pane(),
            _ => text_typed,
        };
        let caret = match self.tabs.get(self.active).map(|t| t.content.view()) {
            Some(Content::Text(v)) => Some(v),
            _ => None,
        };
        // keys the text caret takes (on macOS, Option+Left and Option+Right move by word)
        let caret_takes = |b: &commands::Binding| {
            caret.is_some_and(|v| v.takes_key(b.key.logical_key, b.key.modifiers))
        };
        let reserved: Vec<bool> = BINDINGS.iter().map(caret_takes).collect();
        let menus = self.menus();
        let focus_diff = self.focus_diff;
        let showing_start = self.showing_start;
        let mut exit_focus = false;
        let mut cmds = std::mem::take(&mut self.tab_keys);
        // The title bar's search box turns typing into a search, after the shortcuts: keys that
        // type a character are left to it, or `?` would open Help as well.
        let search_typing = self.search_takes_typing;
        ctx.input_mut(|i| {
            for (b, &reserved) in BINDINGS.iter().zip(&reserved) {
                if b.key.logical_key == Key::Escape && escape_reserved
                    || b.key.logical_key == Key::Questionmark && (text_typed || search_typing)
                    || (types_into_pane || search_typing) && commands::types_text(b)
                    || reserved
                {
                    continue;
                }
                let active = match b.scope {
                    Scope::Always => true,
                    Scope::View => !typing,
                    Scope::System => false,
                };
                // A key whose command does nothing here is still taken: left in, Ctrl+Shift+Z of a
                // disabled Redo would go on to match Ctrl+Z (Undo), which ignores Shift.
                if active && commands::consume(i, b) && menus.enabled(b.cmd) {
                    // Esc leaves focus mode. Ctrl+W and Ctrl+F4 still close the tab unless
                    // the start page is in front — then no CloseTab key closes the tab behind it.
                    let keep_start = showing_start && matches!(b.cmd, Cmd::CloseTab);
                    if focus_diff
                        && matches!(b.cmd, Cmd::CloseTab)
                        && b.key.logical_key == Key::Escape
                    {
                        exit_focus = true;
                    } else if !keep_start {
                        cmds.push(b.cmd);
                    }
                }
            }
        });
        if exit_focus {
            self.toggle_focus_diff();
        }
        for c in cmds {
            self.run(c, ctx);
        }
    }

    // ---------- menus ----------

    /// What the menus act on: the view of the active tab.
    fn menus(&self) -> Menus {
        let tab = self.tabs.get(self.active);
        let view = tab.map(|t| t.content.view());
        Menus {
            view: match view {
                None => ViewKind::Empty,
                Some(Content::Text(_)) => ViewKind::Text,
                Some(Content::Binary(_)) => ViewKind::Binary,
                Some(Content::Image(_)) => ViewKind::Image,
                Some(Content::Folder(_)) => ViewKind::Folder,
                Some(Content::Web(_)) => ViewKind::Web,
                Some(Content::Diffs(_)) => ViewKind::Diffs,
                Some(Content::RemoteFolder(_)) => ViewKind::RemoteFolder,
            },
            panes: match view {
                Some(Content::Text(v)) => v.n(),
                _ => 0,
            },
            sides: match view {
                Some(Content::Text(v)) => v.n(),
                Some(Content::Folder(v)) => v.n(),
                _ => 0,
            },
            can_take_both: matches!(view, Some(Content::Text(v)) if v.can_take_both()),
            inline_view: matches!(view, Some(Content::Text(v)) if v.shows_inline()),
            no_lines: matches!(view, Some(Content::Text(v)) if !v.shows_lines()),
            compare_only: matches!(view, Some(Content::Text(v)) if v.compare_only()),
            views: match view {
                Some(Content::Text(v)) => v.offered_views(),
                _ => Vec::new(),
            },
            has_sync_points: matches!(view, Some(Content::Text(v)) if v.has_sync_points()),
            has_source: tab.is_some_and(|t| t.source.len() >= 2),
            folder_busy: matches!(view, Some(Content::Folder(v)) if v.is_running()),
            folder_job: matches!(view, Some(Content::Folder(v)) if v.has_file_job()),
            unsaved: tab.is_some_and(Tab::is_modified),
            web: matches!(tab.map(|t| &t.content), Some(Content::Web(_))),
            formatted: matches!(view, Some(Content::Web(w)) if w.formatted.is_some()),
            tabs: self.tabs.len(),
            unpinned_tabs: self.tabs.iter().filter(|t| !t.pinned).count(),
            focus_diff: self.focus_diff,
            picked: None,
            rules: None,
            recent: None,
            clear_recent: false,
            has_workspaces: !self.cfg.workspaces.is_empty(),
            showing_start: self.showing_start,
            palette_query: None,
            can_reload: tab.is_some_and(|t| !reload_sides(t).is_empty())
                && self.upload.is_none()
                && self.reload.is_none(),
        }
    }

    /// Whether typed characters go nowhere else: no field or text pane has the keyboard, and
    /// no dialog is open. Then typing with the pointer on the search box starts a search.
    fn typing_free(&self, ctx: &egui::Context) -> bool {
        let view_types = match self.tabs.get(self.active).map(|t| t.content.view()) {
            Some(Content::Text(v)) => v.takes_typing(),
            // Hex digits are typed into the chosen side as well as text into its ASCII pane.
            Some(Content::Binary(v)) => v.pane.is_some(),
            _ => false,
        };
        !view_types
            && !widgets::typing(ctx)
            && !widgets::modal_open(ctx)
            && !egui::Popup::is_any_open(ctx)
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut m = self.menus();
        // Windows and Linux name the app and the compare in their own title bar, next to the
        // app's icon, so the bar repeats neither; macOS hides its title (see `show_brand`).
        // A screenshot holds only the window's inside, without the title bar and its icon, so
        // the logo starts the bar in pictures from every system, as on macOS.
        let brand = cfg!(target_os = "macos") || self.screenshot.is_some();
        let show_brand = move |available: f32, menus: f32, icons: f32| {
            brand && brand_fits(available, menus, icons)
        };
        let typing_free = self.typing_free(ctx);
        let mut search_typing = false;
        if cfg!(target_os = "macos") {
            // The menu bar is the title bar: its empty parts move and zoom the window.
            // Not a stop for Tab: it is only where the window is dragged from.
            let bar = ui.interact(
                ui.max_rect().expand2(vec2(10.0, 5.0)),
                ui.scope_id().with("title_bar"),
                Sense::CLICK | Sense::DRAG,
            );
            // Named as the app: the native window carries the compare's title.
            bar.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::TitleBar, true, super::window_title::APP_NAME)
            });
            if bar.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if bar.double_clicked() {
                let zoomed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!zoomed));
            }
        }
        let width = self.menu_width(ctx, &mut m);
        widgets::set_menu_width(ctx, width);
        egui::MenuBar::new().ui(ui, |ui| {
            // The menu titles are items on the bar, like the items in their menus.
            let colors = widgets::pal(ui);
            theme::item_states(ui.visuals_mut(), &colors);
            ui.spacing_mut().button_padding = vec2(9.0, 4.0);
            let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            if cfg!(target_os = "macos") && !fullscreen {
                // room for the window buttons
                ui.add_space(64.0);
            }
            // Narrow windows give the logo's room to the menus and icons.
            let menu_font = egui::TextStyle::Button.resolve(ui.style());
            let titles: f32 = MENUS
                .iter()
                .map(|key| {
                    ui.fonts_mut(|f| {
                        f.layout_no_wrap(
                            tr(key).to_string(),
                            menu_font.clone(),
                            egui::Color32::WHITE,
                        )
                        .size()
                        .x
                    })
                })
                .sum();
            // A button is up to two points wider than its title and padding: its outline, and
            // the title's width rounded up.
            let spaced = |ui: &egui::Ui| {
                let s = ui.spacing();
                titles + MENUS.len() as f32 * (2.0 * s.button_padding.x + s.item_spacing.x + 2.0)
            };
            // The buttons at the right end, all shown: search, open, theme, settings and help.
            let icon_slot = widgets::icon_button_size(ui).x + ui.spacing().item_spacing.x;
            let all_icons = 5.0 * icon_slot + f32::from(theme::space::MD);
            if show_brand(ui.available_width(), spaced(ui), all_icons) {
                // The title bar is hidden on macOS, so a compact logo names the app. It is
                // the first thing left out: before the menus close up or icons go. Its
                // action, About, is in the Help menu as well.
                let logo = widgets::logo(ui, BRAND_LOGO);
                let about = ui
                    .interact(logo.rect, logo.id.with("about"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(tr("menu.about"));
                about.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, tr("menu.about"))
                });
                if about.clicked() {
                    self.about = true;
                }
            }
            // Long titles in a narrow window sit closer together, so that the last one, Help
            // in most languages, stays in the window, and the search icon after it.
            if ui.available_width() < spaced(ui) + icon_slot.max(f32::from(theme::space::LG)) {
                ui.spacing_mut().button_padding.x = 4.0;
                ui.spacing_mut().item_spacing.x = 2.0;
            }
            let bar_bottom = ui.max_rect().bottom();
            for (i, key) in MENUS.into_iter().enumerate() {
                // egui draws a menu bar button as idle once the pointer moves into its menu,
                // so the open menu's highlight is painted under the button here.
                let highlight = ui.painter().add(egui::Shape::Noop);
                let shown = ui.menu_button(tr(key), |ui| {
                    widgets::bar_menu(ui, bar_bottom, |ui| self.menu(ui, &mut m, i));
                });
                if shown.inner.is_some() {
                    let open = &ui.visuals().widgets.open;
                    let fill = egui::epaint::RectShape::filled(
                        shown.response.rect,
                        open.corner_radius,
                        open.weak_bg_fill,
                    );
                    ui.painter().set(highlight, fill);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // The buttons grow with the font. Keep their full width clear of the last menu.
                let icon_slot = widgets::icon_button_size(ui).x + ui.spacing().item_spacing.x;
                let fits = |ui: &egui::Ui| ui.available_width() >= icon_slot;
                // Help, also in its menu, gives way first: the search for commands keeps room
                // for at least its icon.
                let help_fits = ui.available_width() >= 2.0 * icon_slot;
                if help_fits && widgets::bar_icon_button(ui, Icon::Help, &Cmd::Help.tip()).clicked()
                {
                    m.picked = Some(Cmd::Help);
                }
                let palette = Cmd::Palette.tip();
                // Wide windows show a search field for commands; narrow ones a search icon in
                // its place, at the left end of the buttons.
                const SEARCH_WIDTH: f32 = 230.0;
                let wide =
                    ui.available_width() > 420.0_f32.max(3.0 * icon_slot + SEARCH_WIDTH + 8.0);
                // Icons that no longer fit are left out; the menus offer the same commands. The
                // search icon of a narrow window, drawn last, keeps its room before them.
                let fits_before_search = |ui: &egui::Ui| {
                    ui.available_width() >= if wide { icon_slot } else { 2.0 * icon_slot }
                };
                let options = tr("menu.options").trim_end_matches(['.', '…']);
                if fits_before_search(ui)
                    && widgets::bar_icon_button(ui, Icon::Settings, options).clicked()
                {
                    m.picked = Some(Cmd::Options);
                }
                let theme_icon = if self.cfg.dark_mode {
                    Icon::Sun
                } else {
                    Icon::Moon
                };
                // While the KDE Plasma color scheme decides light or dark, the button would only
                // change a setting not seen until the scheme is no longer used: it says so instead.
                let kde_decides = matches!(self.kde, Some((_, Some(_))));
                if fits_before_search(ui)
                    && ui
                        .add_enabled_ui(!kde_decides, |ui| {
                            widgets::bar_icon_button(ui, theme_icon, tr("view.dark_mode"))
                        })
                        .inner
                        .on_disabled_hover_text(tr("view.dark_mode_kde"))
                        .clicked()
                {
                    self.cfg.theme = if self.cfg.dark_mode {
                        ThemeMode::Light
                    } else {
                        ThemeMode::Dark
                    };
                }
                let open = tr("menu.open").trim_end_matches(['.', '…']);
                if fits_before_search(ui)
                    && widgets::bar_icon_button(
                        ui,
                        Icon::Folder,
                        &widgets::with_key(open, Cmd::Open.key()),
                    )
                    .clicked()
                {
                    m.picked = Some(Cmd::Open);
                }
                let search = if wide {
                    ui.add_space(f32::from(theme::space::MD));
                    let hint = tr("palette.search");
                    Some(widgets::search_button(
                        ui,
                        SEARCH_WIDTH,
                        hint,
                        Cmd::Palette.key(),
                        &palette,
                    ))
                } else if fits(ui) {
                    Some(widgets::bar_icon_button(ui, Icon::Search, &palette))
                } else {
                    None
                };
                let takes_typing = search
                    .as_ref()
                    .is_some_and(|r| r.has_focus() || (r.hovered() && typing_free));
                search_typing = takes_typing;
                if let Some(search) = search {
                    if search.clicked() {
                        m.picked = Some(Cmd::Palette);
                    } else if takes_typing {
                        // It looks like a field, so typing into it opens the palette with what
                        // was typed, and the typing goes on there: when it has the keyboard, or
                        // the pointer is on it and nothing else takes typing. A space presses
                        // it instead, as it does any button.
                        let typed = ui.input_mut(|i| {
                            let mut typed = String::new();
                            i.events.retain(|e| match e {
                                egui::Event::Text(t) if !t.trim().is_empty() => {
                                    typed.push_str(t);
                                    false
                                }
                                _ => true,
                            });
                            typed
                        });
                        if !typed.is_empty() {
                            m.palette_query = Some(typed);
                            m.picked = Some(Cmd::Palette);
                        }
                    }
                }
            });
        });
        if let Some(name) = m.rules {
            self.use_rules(self.active, name);
        }
        if let Some(paths) = m.recent {
            self.open_recent(paths);
        }
        if m.clear_recent {
            self.clear_recent();
        }
        if let Some(c) = m.picked {
            self.run(c, ctx);
        }
        self.search_takes_typing = search_typing;
        if let (Some(query), Some((palette, _))) = (m.palette_query, &mut self.palette) {
            palette.set_query(query);
        }
    }

    /// The contents of menu `i` of [`MENUS`].
    fn menu(&mut self, ui: &mut egui::Ui, m: &mut Menus, i: usize) {
        match i {
            0 => self.file_menu(ui, m),
            1 => edit_menu(ui, m),
            2 => self.view_menu(ui, m),
            3 => self.compare_menu(ui, m),
            4 => merge_menu(ui, m),
            5 => self.tools_menu(ui, m),
            _ => {
                m.item(ui, Cmd::Help);
                m.item(ui, Cmd::Palette);
                ui.separator();
                if ui.button(tr("menu.about")).clicked() {
                    self.about = true;
                    ui.close();
                }
            }
        }
    }

    /// The width all menus open with, so that they match: that of the widest menu of the menu
    /// bar or of its submenus, measured once per language, fonts, text size, display scale and
    /// kind of view by laying the menus out unseen.
    fn menu_width(&mut self, ctx: &egui::Context, m: &mut Menus) -> f32 {
        let size = ctx.global_style().text_styles[&egui::TextStyle::Button].size;
        // The fonts in use: after a change of language they follow a frame later.
        let fonts = ctx.fonts(|f| egui::Id::unique(&f.definitions().families));
        // The Merge menu names its first item after the view.
        let id = egui::Id::unique("menu_width")
            .with(i18n::current_language())
            .with(fonts)
            .with(size.to_bits())
            .with(ctx.pixels_per_point().to_bits())
            .with(m.view == ViewKind::Folder);
        if let Some(width) = ctx.data(|d| d.get_temp::<f32>(id)) {
            return width;
        }
        let width = egui::Area::new(egui::Id::unique(MENU_MEASURE))
            .order(egui::Order::Background)
            .fixed_pos(egui::pos2(-10_000.0, -10_000.0))
            .constrain(false)
            .interactable(false)
            .show(ctx, |ui| {
                ui.scope_builder(egui::UiBuilder::new().invisible().sizing_pass(), |ui| {
                    // As the menus are styled (see `widgets::menu_setup`).
                    ui.spacing_mut().button_padding = widgets::MENU_ITEM_PADDING;
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    (0..MENUS.len())
                        .map(|i| ui.scope(|ui| self.menu(ui, m, i)).response.rect.width())
                        .fold(0.0, f32::max)
                })
                .inner
            })
            .inner;
        ctx.data_mut(|d| d.insert_temp(id, width));
        width
    }

    /// The File menu, grouped so it stays short: opening, the other ways to compare, files on
    /// a server, projects and workspaces, saving, output, and closing.
    fn file_menu(&mut self, ui: &mut egui::Ui, m: &mut Menus) {
        m.item(ui, Cmd::New);
        m.item(ui, Cmd::Open);
        let recent = &self.cfg.recent_compares;
        ui.add_enabled_ui(!recent.is_empty(), |ui| {
            submenu_list(ui, tr("menu.open_recent"), |ui| {
                for paths in recent.iter().take(10) {
                    if ui.button(recent_title(&self.cfg, paths)).clicked() {
                        m.recent = Some(paths.clone());
                        ui.close();
                    }
                }
                ui.separator();
                // Clearing keeps the pinned ones, so with only those it has nothing to do.
                let unpinned = recent.iter().any(|x| !self.cfg.is_pinned(x));
                if ui
                    .add_enabled(unpinned, egui::Button::new(tr("menu.clear_recent")))
                    .clicked()
                {
                    m.clear_recent = true;
                    ui.close();
                }
            });
        });
        submenu(ui, tr("menu.more_compares"), |ui| {
            m.item(ui, Cmd::CompareClipboard);
            m.item(ui, Cmd::GitCompare);
            m.item(ui, Cmd::CompareRevisions);
            m.item(ui, Cmd::OpenConflict);
            m.item(ui, Cmd::ApplyPatch);
        });
        let in_place = &mut self.cfg.remote_in_place;
        submenu(ui, tr("menu.remote_files"), |ui| {
            m.item(ui, Cmd::OpenRemote);
            m.item(ui, Cmd::ReloadRemote);
            ui.separator();
            if widgets::menu_check(ui, *in_place, tr("menu.remote_in_place"), "")
                .on_hover_text(tr("menu.remote_in_place_tip"))
                .clicked()
            {
                *in_place = !*in_place;
            }
        });
        ui.separator();
        submenu(ui, tr("menu.projects_jobs"), |ui| {
            m.item(ui, Cmd::OpenProject);
            m.item(ui, Cmd::SaveProject);
            ui.separator();
            m.item(ui, Cmd::SaveJob);
            m.item(ui, Cmd::RunJob);
        });
        let workspaces = &self.cfg.workspaces;
        submenu_list(ui, tr("menu.workspaces"), |ui| {
            m.item(ui, Cmd::SaveWorkspace);
            if !workspaces.is_empty() {
                ui.separator();
                for (i, w) in workspaces.iter().enumerate().take(MAX_WORKSPACE_MENU) {
                    m.item_as(ui, &shorten(&w.name, 40), Cmd::OpenWorkspace(i));
                }
                ui.separator();
                m.item(ui, Cmd::ManageWorkspaces);
            }
        });
        ui.separator();
        m.item(ui, Cmd::Save);
        m.item(ui, Cmd::SaveAll);
        let panes = m.panes;
        ui.add_enabled_ui(panes > 0, |ui| {
            submenu(ui, tr("menu.save_as"), |ui| {
                for p in 0..panes {
                    let side = side_name(p, panes).into();
                    m.item_as(
                        ui,
                        &trf("menu.save_side_as", &[("side", side)]),
                        Cmd::SaveAs(p),
                    );
                }
            });
        });
        m.item(ui, Cmd::SaveComparison);
        ui.separator();
        submenu(ui, tr("menu.export"), |ui| {
            m.item(ui, Cmd::HtmlReport);
            m.item(ui, Cmd::Slideshow);
            m.item(ui, Cmd::ExportPdf);
            m.item(ui, Cmd::Patch);
            ui.separator();
            check(ui, &mut self.cfg.open_reports, tr("menu.open_reports"), "");
            check(ui, &mut self.cfg.pdf_letter, tr("menu.pdf_letter"), "");
            submenu(ui, tr("menu.report_detail"), |ui| {
                for d in ReportDetail::ALL {
                    widgets::radio_value(ui, &mut self.cfg.report_detail, d, d.label())
                        .on_hover_text(crate::core::html_report::limits_text(d));
                }
            });
            let hide = &mut self.cfg.report_hide_paths;
            if widgets::menu_check(ui, *hide, tr("menu.report_hide_paths"), "")
                .on_hover_text(tr("menu.report_hide_paths_tip"))
                .clicked()
            {
                *hide = !*hide;
            }
        });
        m.item(ui, Cmd::Print);
        ui.separator();
        let history = &mut self.settings_history;
        // Not measured: its long check box would make every menu as wide as itself.
        submenu_measured(ui, tr("opt.settings_transfer"), false, |ui| {
            m.item(ui, Cmd::ImportSettings);
            m.item(ui, Cmd::ExportSettings);
            ui.separator();
            check(ui, history, tr("opt.settings_history"), "");
        });
        ui.separator();
        m.item(ui, Cmd::CloseTab);
        m.item(ui, Cmd::CloseAllTabs);
        m.item(ui, Cmd::Exit);
    }

    fn view_menu(&mut self, ui: &mut egui::Ui, m: &mut Menus) {
        let cfg = &mut self.cfg;
        submenu(ui, tr("view.folder_menu"), |ui| {
            check(ui, &mut cfg.tree_mode, tr("view.tree_mode"), "");
            check(
                ui,
                &mut cfg.folder_file_pane,
                tr("view.folder_file_pane"),
                &Cmd::ToggleFilePane.shown_key(),
            );
            submenu(ui, tr("view.columns"), |ui| {
                crate::ui::folder_view::columns_menu(ui, &mut cfg.folder_columns);
            });
            ui.separator();
            ui.label(egui::RichText::new(tr("view.show")).weak().small());
            check(ui, &mut cfg.show_identical, tr("view.identical"), "");
            check(ui, &mut cfg.show_different, tr("view.different"), "");
            check(ui, &mut cfg.show_unique[0], tr("view.left_only"), "");
            check(ui, &mut cfg.show_unique[1], tr("view.middle_only"), "");
            check(ui, &mut cfg.show_unique[2], tr("view.right_only"), "");
        });
        submenu(ui, tr("view.text_menu"), |ui| {
            check(
                ui,
                &mut cfg.show_location_pane,
                tr("view.location_pane"),
                "",
            );
            check(ui, &mut cfg.show_line_detail, tr("view.line_detail"), "");
            check(ui, &mut cfg.show_line_numbers, tr("view.line_numbers"), "");
            check(ui, &mut cfg.show_edit_markers, tr("view.edit_markers"), "");
            // High contrast shows the signs whatever this says.
            let contrast = cfg.high_contrast;
            ui.add_enabled_ui(!contrast, |ui| {
                let on = cfg.change_signs();
                if widgets::menu_check(ui, on, tr("view.change_signs"), "")
                    .on_disabled_hover_text(tr("view.change_signs_contrast"))
                    .clicked()
                {
                    cfg.show_change_signs = !cfg.show_change_signs;
                }
            });
            ui.separator();
            check(ui, &mut cfg.show_whitespace, tr("view.whitespace"), "");
            check(ui, &mut cfg.syntax_highlight, tr("view.syntax"), "");
            let collapse = Cmd::ToggleCollapse.shown_key();
            check(
                ui,
                &mut cfg.collapse_unchanged,
                tr("cmd.collapse_unchanged"),
                &collapse,
            );
            let wrap = Cmd::ToggleWrap.shown_key();
            check(ui, &mut cfg.word_wrap, tr("cmd.word_wrap"), &wrap);
        });
        submenu(ui, tr("view.layout"), |ui| {
            for layout in TextLayout::ALL {
                widgets::radio_value(ui, &mut cfg.text_layout, layout, tr(layout.key()));
            }
        });
        ui.separator();
        submenu(ui, tr("label.zoom"), |ui| {
            m.item(ui, Cmd::ZoomIn);
            m.item(ui, Cmd::ZoomOut);
            m.item(ui, Cmd::ZoomReset);
        });
        let mut edit_theme = false;
        submenu(ui, tr("view.theme"), |ui| {
            for mode in ThemeMode::ALL {
                if widgets::menu_check(ui, cfg.theme == mode, tr(mode.key()), "").clicked() {
                    cfg.theme = mode;
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(tr("theme.edit")).clicked() {
                edit_theme = true;
                ui.close();
            }
        });
        if edit_theme {
            self.open_theme_editor();
        }
        let tab_layout = self.tab_presentation().layout;
        submenu(ui, tr("tab.layout"), |ui| {
            for mode in TabLayoutMode::ALL {
                if widgets::menu_check(ui, tab_layout == mode, tr(mode.label_key()), "").clicked() {
                    self.edit_tab_presentation(|cfg| cfg.tab_layout = mode);
                    ui.close();
                }
            }
        });
        ui.separator();
        m.item(ui, Cmd::NextTab);
        m.item(ui, Cmd::PrevTab);
        m.item(ui, Cmd::SwitchTabs);
        let focus_on = self.focus_diff;
        ui.add_enabled_ui(m.enabled(Cmd::FocusDiff), |ui| {
            if widgets::menu_check(
                ui,
                focus_on,
                tr(Cmd::FocusDiff.label()),
                &Cmd::FocusDiff.shown_key(),
            )
            .clicked()
            {
                m.picked = Some(Cmd::FocusDiff);
                ui.close();
            }
        });
    }

    fn compare_menu(&mut self, ui: &mut egui::Ui, m: &mut Menus) {
        for c in [Cmd::NextDiff, Cmd::PrevDiff, Cmd::FirstDiff, Cmd::LastDiff] {
            m.item(ui, c);
        }
        m.item(ui, Cmd::NextConflict);
        m.item(ui, Cmd::PrevConflict);
        ui.separator();
        ui.add_enabled_ui(m.enabled(Cmd::CompareAs(FileKind::Text)), |ui| {
            submenu(ui, tr("cmd.compare_as"), |ui| {
                for kind in [
                    FileKind::Text,
                    FileKind::Binary,
                    FileKind::Image,
                    FileKind::Web,
                ] {
                    m.item_as(ui, kind_label(Some(kind)), Cmd::CompareAs(kind));
                }
            });
        });
        m.item(ui, Cmd::AllDiffs);
        let tab_rules = self.tab_rules(self.active);
        // Listed when the menu opens, not every frame it stays open.
        let names_id = egui::Id::unique("menu_rule_names");
        ui.add_enabled_ui(tab_rules.is_some(), |ui| {
            // Rule names are the user's, like recent paths: not measured, so a long one widens
            // this submenu only, and new ones need no measuring again.
            let shown = submenu_list(ui, tr("menu.rules"), |ui| {
                let current = tab_rules.as_deref().unwrap_or_default();
                if widgets::menu_check(ui, current.is_empty(), tr("rules.none"), "").clicked() {
                    m.rules = Some(String::new());
                }
                let names = ui.ctx().memory_mut(|mem| {
                    mem.data
                        .get_temp_mut_or_insert_with(names_id, || {
                            rules::list()
                                .into_iter()
                                .map(|s| s.name)
                                .collect::<Vec<_>>()
                        })
                        .clone()
                });
                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                let picked = rules::chosen(current, &refs).map(str::to_string);
                for name in names {
                    if widgets::menu_check(ui, picked.as_ref() == Some(&name), &name, "").clicked()
                    {
                        m.rules = Some(name);
                    }
                }
                ui.separator();
                m.item(ui, Cmd::EditRules);
                if m.rules.is_some() {
                    ui.close();
                }
            });
            if shown.inner.is_none() {
                ui.ctx()
                    .memory_mut(|mem| mem.data.remove::<Vec<String>>(names_id));
            }
        });
        let d = &mut self.cfg.diff;
        submenu(ui, tr("view.compare_menu"), |ui| {
            submenu(ui, tr("opt.whitespace"), |ui| {
                for (mode, key) in [
                    (WhitespaceMode::Compare, "opt.ws_compare"),
                    (WhitespaceMode::IgnoreChange, "opt.ws_change"),
                    (WhitespaceMode::IgnoreAll, "opt.ws_all"),
                ] {
                    if widgets::menu_check(ui, d.whitespace == mode, tr(key), "").clicked() {
                        d.whitespace = mode;
                    }
                }
            });
            submenu(ui, tr("opt.inline"), |ui| {
                for (mode, key) in [
                    (InlineMode::Off, "opt.inline_off"),
                    (InlineMode::Word, "opt.inline_word"),
                    (InlineMode::Char, "opt.inline_char"),
                ] {
                    if widgets::menu_check(ui, d.inline == mode, tr(key), "").clicked() {
                        d.inline = mode;
                    }
                }
            });
            ui.separator();
            check(ui, &mut d.ignore_case, tr("opt.ignore_case"), "");
            check(ui, &mut d.ignore_blank_lines, tr("opt.ignore_blank"), "");
            check(ui, &mut d.ignore_eol, tr("opt.ignore_eol"), "");
            check(ui, &mut d.ignore_numbers, tr("opt.ignore_numbers"), "");
            check(ui, &mut d.ignore_comments, tr("opt.ignore_comments"), "");
            ui.separator();
            check(ui, &mut d.prettify, tr("opt.prettify"), "");
            check(ui, &mut d.detect_moved, tr("opt.detect_moved"), "");
            ui.separator();
            m.item(ui, Cmd::CompareOptions);
        });
        ui.separator();
        m.item(ui, Cmd::Refresh);
    }

    fn tools_menu(&mut self, ui: &mut egui::Ui, m: &mut Menus) {
        m.item(ui, Cmd::Filters);
        m.item(ui, Cmd::Statistics);
        m.item(ui, Cmd::ComparisonDiagnostics);
        m.item(ui, Cmd::OperationHistory);
        ui.separator();
        let [add, remove, added, removed] = SHELL_KEYS;
        let registered = crate::shell::is_registered();
        if ui
            .add_enabled(!registered, egui::Button::new(tr(add)))
            .clicked()
        {
            match crate::shell::register() {
                Ok(()) => self.notify(tr(added)),
                Err(e) => self.error(e.to_string()),
            }
            ui.close();
        }
        if ui
            .add_enabled(registered, egui::Button::new(tr(remove)))
            .clicked()
        {
            let _ = crate::shell::unregister();
            self.notify(tr(removed));
            ui.close();
        }
    }

    fn tab_presentation(&self) -> TabPresentation {
        let cfg = self
            .options_dlg
            .as_ref()
            .map_or(&self.cfg, |dialog| &dialog.cfg);
        TabPresentation {
            layout: cfg.tab_layout,
            width: cfg.vertical_tab_width,
            collapsed: cfg.vertical_tabs_collapsed,
        }
    }

    /// Writes the layout the window is showing: the Options draft while that
    /// dialog is open, otherwise the saved settings.
    fn edit_tab_presentation(&mut self, edit: impl FnOnce(&mut Config)) {
        match &mut self.options_dlg {
            Some(dialog) => edit(&mut dialog.cfg),
            None => edit(&mut self.cfg),
        }
    }

    /// Clears the "active tab is in view" mark so the next paint can scroll to it.
    fn invalidate_tab_reveal(&mut self) {
        self.shown_active = None;
        self.tab_reveal_nonce = self.tab_reveal_nonce.wrapping_add(1);
    }

    /// After a drag-reorder finishes, clear shown_active once so a clipped active
    /// tab can scroll back without fighting edge auto-scroll mid-gesture.
    fn finish_tab_drag_reveal(&mut self, ui: &mut egui::Ui) {
        let id = egui::Id::unique("tab_drag_needs_reveal");
        let pending = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        if pending && !ui.input(|i| i.pointer.is_decidedly_dragging()) {
            ui.data_mut(|d| d.remove_temp::<bool>(id));
            self.invalidate_tab_reveal();
        }
    }

    /// Selects a tab and schedules scrolling it into view in the tab strip/list.
    fn activate_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.showing_start = false;
        if self.active != index {
            if let Some(prev) = self.tabs.get_mut(self.active) {
                prev.content.release_recomputable_caches();
            }
            self.active = index;
        }
        if let Some(id) = self.tabs.get(index).map(|t| t.id) {
            self.tab_seen.insert(id, std::time::Instant::now());
        }
        self.invalidate_tab_reveal();
    }

    /// Opens a file of the folder compare `folder` in a tab of its own, as `open` (an
    /// [`FolderAction::OpenFiles`]) asks, unless a tab of that compare shows it already. The new
    /// tab knows where it came from, for stepping on to other files and for review decisions.
    fn open_folder_file(
        &mut self,
        folder: Option<u64>,
        temps: Option<Vec<std::sync::Arc<tempfile::TempDir>>>,
        open: FolderAction,
    ) -> FolderOpen {
        let FolderAction::OpenFiles {
            paths,
            missing,
            read_only,
            descriptions,
            kind,
            rel,
            rules,
            snapshot_options,
        } = open
        else {
            return FolderOpen::Failed(String::new());
        };
        // Same file from this folder compare: its tab, not another copy, or nothing while it
        // is still opening.
        if let Some(i) = folder.and_then(|id| self.find_folder_file_tab(id, &rel)) {
            return FolderOpen::Found(i);
        }
        if folder.is_some_and(|id| {
            self.opening.iter().any(|o| {
                o.from_folder
                    .as_ref()
                    .is_some_and(|f| f.origin.folder == id && f.origin.rel == rel)
            })
        }) {
            return FolderOpen::Opening;
        }
        let (origin_roots, origin_archives) = folder
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .and_then(|t| match t.content.view() {
                Content::Folder(v) => Some((
                    v.roots.clone(),
                    (0..v.n())
                        .map(|s| v.archive_source(s).map(Path::to_path_buf))
                        .collect(),
                )),
                _ => None,
            })
            .unwrap_or_default();
        let count = self.tabs.len();
        let opening = self.opening.len();
        let request = OpenRequest {
            paths,
            missing,
            read_only,
            descriptions,
            kind,
            skip_recent: true,
            rules: Some(rules),
            snapshot_options,
            ..Default::default()
        };
        if let Opened::Failed(e) = self.open_quietly(request, None) {
            return FolderOpen::Failed(e);
        }
        let Some(folder) = folder else {
            return FolderOpen::Opened;
        };
        let review = self
            .tabs
            .iter()
            .find(|t| t.id == folder)
            .and_then(|t| match &t.content {
                Content::Folder(v) => v.workspace.entries.get(&rel).cloned(),
                _ => None,
            })
            .unwrap_or_default();
        let from = FromFolder {
            origin: Origin {
                folder,
                rel,
                roots: origin_roots,
                archives: origin_archives,
            },
            temps: temps.unwrap_or_default(),
            review,
        };
        if self.tabs.len() > count || self.opening.len() > opening {
            self.attach_from_folder(from, (count, opening));
        } else if let Some(prompt) = &mut self.archive_password {
            // Waiting for the archive password: the tab is not open yet.
            prompt.from_folder = Some(from);
        }
        FolderOpen::Opened
    }

    /// Gives a tab or a background open the folder compare it came from.
    fn attach_from_folder(&mut self, from: FromFolder, before: (usize, usize)) {
        if self.tabs.len() > before.0 {
            if let Some(t) = self.tabs.last_mut() {
                if let Content::Text(view) = t.content.view_mut() {
                    let show_review = review_drawer_for(&from.review);
                    view.review_decision = Some(Box::new(from.review.clone()));
                    view.restore_review_cursor();
                    // Only open the hunk review drawer when the file already has review work.
                    if show_review {
                        view.drawer_open = true;
                        view.drawer_tab = crate::ui::text_view::TextPanel::Review;
                    }
                }
                t.origin = Some(from.origin.clone());
                t.temps = from.temps.clone();
                if matches!(t.content.view(), Content::Folder(_)) {
                    t.folder_item = Some((from.origin.folder, from.origin.rel.clone()));
                }
            }
            self.finish_folder_file_pending(from.origin.folder, &from.origin.rel);
        } else if self.opening.len() > before.1 {
            // Read or unpacked on another thread: its tab is told once it opens.
            if let Some(o) = self.opening.last_mut() {
                o.from_folder = Some(from);
            }
        }
    }

    /// If *Open all in tabs* started this file, records that its tab is open.
    fn finish_folder_file_pending(&mut self, folder: u64, rel: &str) {
        if let Some(Content::Folder(v)) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == folder)
            .map(|t| t.content.view_mut())
        {
            v.finish_diff_tabs_pending(rel);
        }
    }

    /// Marks a file *Open all in tabs* started that does not have a tab yet.
    fn note_folder_file_pending(&mut self, folder: u64, rel: String) {
        if let Some(Content::Folder(v)) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == folder)
            .map(|t| t.content.view_mut())
        {
            v.note_diff_tabs_pending(rel);
        }
    }

    /// Whether this folder file is still being read or unpacked.
    fn folder_file_opening(&self, folder: u64, rel: &str) -> bool {
        self.opening.iter().any(|o| {
            o.from_folder
                .as_ref()
                .is_some_and(|f| f.origin.folder == folder && f.origin.rel == rel)
        })
    }

    /// Opens each of `files` (all [`FolderAction::OpenFiles`] of the folder compare shown) in a
    /// tab of its own, skipping those a tab shows already, and stays on the folder compare.
    /// `more` files were left out, so as not to open too many tabs at once.
    fn open_diff_tabs(&mut self, files: Vec<FolderAction>, more: usize) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if !matches!(tab.content.view(), Content::Folder(_)) {
            return;
        }
        let folder = tab.id;
        let temps = tab.shown_temps();
        let (mut opened, mut open_already) = (0, 0);
        let mut started = 0;
        let mut skipped = Vec::new();
        let mut more = more;
        let mut hit_limit = false;
        let files_were_listed = !files.is_empty();
        let total = files.len();
        let limit = self.cfg.open_diff_tabs_limit;
        let mut seen = self
            .tabs
            .iter()
            .find(|t| t.id == folder)
            .and_then(|t| match t.content.view() {
                Content::Folder(v) => Some(v.diff_tabs_seen().clone()),
                _ => None,
            })
            .unwrap_or_default();
        // Every listed file has already been opened by this command. A later click starts over,
        // so closing those tabs and asking again opens them rather than doing nothing.
        let all_seen = {
            let listed: Vec<&str> = files
                .iter()
                .filter_map(|file| match file {
                    FolderAction::OpenFiles { rel, .. } => Some(rel.as_str()),
                    _ => None,
                })
                .collect();
            !listed.is_empty() && listed.iter().all(|rel| seen.contains(*rel))
        };
        if all_seen {
            seen.clear();
            if let Some(Content::Folder(v)) = self
                .tabs
                .iter_mut()
                .find(|t| t.id == folder)
                .map(|t| t.content.view_mut())
            {
                v.clear_diff_tabs_seen();
            }
        }
        let pending: Vec<String> = self
            .tabs
            .iter()
            .find(|t| t.id == folder)
            .and_then(|t| match t.content.view() {
                Content::Folder(v) => Some(v.diff_tabs_pending().iter().cloned().collect()),
                _ => None,
            })
            .unwrap_or_default();
        for rel in pending {
            let tab_open = self.find_folder_file_tab(folder, &rel).is_some();
            let opening_now = self.folder_file_opening(folder, &rel);
            if tab_open {
                self.finish_folder_file_pending(folder, &rel);
                seen.insert(rel);
            } else if !opening_now {
                if let Some(Content::Folder(v)) = self
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == folder)
                    .map(|t| t.content.view_mut())
                {
                    v.drop_diff_tabs_pending(&rel);
                }
            }
        }
        let mut noted = Vec::new();
        for (k, file) in files.into_iter().enumerate() {
            // An archive asking for its password asks once: the files after it wait for the
            // next click, as the others of that archive would ask again.
            if self.archive_password.is_some() {
                more += total - k;
                break;
            }
            let rel = match &file {
                FolderAction::OpenFiles { rel, .. } => rel.clone(),
                _ => continue,
            };
            let tab_open = self.find_folder_file_tab(folder, &rel).is_some();
            let opening_now = self.folder_file_opening(folder, &rel);
            // Already opened by an earlier click, and since closed: leave it, and open the rest.
            // A file still opening, or waiting for a password, is not treated as closed.
            if seen.contains(&rel) && !tab_open && !opening_now {
                continue;
            }
            let already = tab_open || opening_now;
            if limit != 0 && started >= limit && !already {
                more += 1;
                hit_limit = true;
                continue;
            }
            match self.open_folder_file(Some(folder), Some(temps.clone()), file) {
                FolderOpen::Found(_) => {
                    open_already += 1;
                    noted.push(rel);
                }
                FolderOpen::Opening => {
                    open_already += 1;
                    started += 1;
                    self.note_folder_file_pending(folder, rel);
                }
                FolderOpen::Opened => {
                    if self.find_folder_file_tab(folder, &rel).is_some() {
                        opened += 1;
                        started += 1;
                        noted.push(rel);
                    } else if self.folder_file_opening(folder, &rel) {
                        opened += 1;
                        started += 1;
                        self.note_folder_file_pending(folder, rel);
                    } else if self.archive_password.is_some() {
                        self.note_folder_file_pending(folder, rel);
                        // The password prompt is up: this file and the ones after it wait.
                        more += total - k;
                        break;
                    }
                }
                FolderOpen::Failed(e) => skipped.push(format!("{rel}: {e}")),
            }
        }
        if let Some(Content::Folder(v)) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == folder)
            .map(|t| t.content.view_mut())
        {
            v.note_diff_tabs_seen(noted);
        }
        let failed = skipped.len();
        if let Some(i) = self.tabs.iter().position(|t| t.id == folder) {
            self.activate_tab(i);
        }
        let more_msg = |n: usize| {
            if hit_limit {
                trf("folder.tabs_more_limit", &[("n", n.to_string())])
            } else {
                trf("folder.tabs_more", &[("n", n.to_string())])
            }
        };
        if opened + open_already + failed == 0 {
            if more > 0 {
                self.notify(more_msg(more));
            } else if !files_were_listed {
                self.notify(tr("folder.open_diff_tabs_none"));
            }
            return;
        }
        let mut parts = Vec::new();
        if opened > 0 {
            parts.push(trf("folder.tabs_opened", &[("n", opened.to_string())]));
        }
        if open_already > 0 {
            parts.push(trf(
                "folder.tabs_open_already",
                &[("n", open_already.to_string())],
            ));
        }
        if failed > 0 {
            parts.push(trf("folder.tabs_failed", &[("n", failed.to_string())]));
        }
        if more > 0 {
            parts.push(more_msg(more));
        }
        self.notify(parts.join(" · "));
        self.report_skipped(&skipped);
    }

    /// Tab already showing a file opened from folder compare `folder` at `rel`, if any.
    fn find_folder_file_tab(&self, folder: u64, rel: &str) -> Option<usize> {
        self.tabs.iter().position(|tab| {
            tab.origin
                .as_ref()
                .is_some_and(|origin| origin.folder == folder && origin.rel == rel)
                || tab
                    .folder_item
                    .as_ref()
                    .is_some_and(|(f, r)| *f == folder && r == rel)
        })
    }

    fn paint_active(
        &mut self,
        ui: &mut egui::Ui,
        colors: &theme::Colors,
    ) -> (
        Option<FolderAction>,
        Option<crate::ui::remote_folder::OpenFiles>,
    ) {
        if self.tabs.is_empty() || self.showing_start {
            self.start_page(ui);
            return (None, None);
        }
        let cfg = self.content_config();
        let named = self.named_filters.clone();
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut folder_action = None;
        let mut remote_files = None;
        match self.tabs.get_mut(self.active).map(|t| &mut t.content) {
            None => self.start_page(ui),
            Some(Content::RemoteFolder(view)) => remote_files = view.ui(ui, &cfg, &named),
            Some(content) => folder_action = content_ui(content, ui, &cfg, colors, &named),
        }
        (folder_action, remote_files)
    }

    fn apply_tab_outcome(&mut self, ctx: &egui::Context, outcome: TabOutcome) {
        if let Some(i) = outcome.activate {
            self.activate_tab(i);
        }
        if let Some(i) = outcome.pin_toggle {
            self.toggle_pin(i);
        }
        // A pinned tab moves among the pinned ones, any other after them; held back there,
        // it does not move at all.
        let drag_move = outcome.drag_move.and_then(|(from, to)| {
            let pins = self.tabs.iter().filter(|t| t.pinned).count();
            let to = if self.tabs.get(from).is_some_and(|t| t.pinned) {
                to.min(pins.saturating_sub(1))
            } else {
                to.max(pins)
            };
            (to != from).then_some((from, to))
        });
        if let Some((from, to)) = drag_move {
            // Keep shown_active aligned with the active tab's new index. Invalidating
            // here fights edge auto-scroll while a drag-reorder is still in progress.
            // A one-shot post-drag reveal runs once the pointer is released.
            let active_id = self.tabs.get(self.active).map(|t| t.id);
            let was_shown = self.shown_active == Some(self.active);
            let tab = self.tabs.remove(from);
            self.tabs.insert(to, tab);
            if let Some(i) = self.tabs.iter().position(|t| Some(t.id) == active_id) {
                self.active = i;
                if was_shown {
                    self.shown_active = Some(i);
                }
            }
            ctx.data_mut(|d| d.insert_temp(egui::Id::unique("tab_drag_needs_reveal"), true));
        }
        if outcome.show_home {
            self.showing_start = true;
        }
        if let Some(i) = outcome.close {
            self.close_tab(i, false);
        }
        if let Some(i) = outcome.recovery_toggle {
            self.tabs[i].no_recovery = !self.tabs[i].no_recovery;
            self.recovery_at = None;
        }
        if let Some(command) = outcome.tab_cmd {
            self.run(command, ctx);
        }
    }

    fn tab_faces(&self) -> Vec<TabFace> {
        self.build_tab_faces(false)
    }

    /// Lightweight open-tab faces. When `with_review`, include folder review progress
    /// (only for the switcher; vertical/horizontal lists skip that scan).
    fn build_tab_faces(&self, with_review: bool) -> Vec<TabFace> {
        let sources: Vec<Vec<PathBuf>> = self.tabs.iter().map(Tab::paths).collect();
        let titles: Vec<String> = self.tabs.iter().map(Tab::title).collect();
        let labels: Vec<(String, Option<String>)> = titles
            .iter()
            .zip(&sources)
            .map(|(title, source)| tab_label(title, source))
            .collect();
        let mut groups: std::collections::HashMap<(String, Option<String>), Vec<&[PathBuf]>> =
            std::collections::HashMap::new();
        for (label, source) in labels.iter().zip(&sources) {
            groups
                .entry(label.clone())
                .or_default()
                .push(source.as_slice());
        }
        self.tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let title = titles[index].clone();
                let (name, folders) = labels[index].clone();
                let peers = groups
                    .get(&(name.clone(), folders.clone()))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let context = tab_menu_context(&sources[index], peers).or(folders);
                let paths: Vec<String> = sources[index]
                    .iter()
                    .map(|path| tabs::safe_tab_path(path))
                    .collect();
                // Strip/list show `name` alone. Open-tabs / hover add a short parent path
                // when another open tab would look the same.
                let row_label = match &context {
                    Some(ctx) => format!("{name} · {ctx}"),
                    None => name.clone(),
                };
                let modified = tab.is_modified();
                let kind = tab_kind_label(&tab.content);
                let (read_only, rules, conflicts, review) =
                    self.tab_overview_meta(index, tab, with_review);
                let status = tab_overview_status(read_only, rules.as_deref(), conflicts, review);
                let mut accessible = row_label.clone();
                if tab.pinned {
                    accessible = format!("{accessible} · {}", tr("tab.pinned"));
                }
                if modified {
                    accessible = format!("{accessible} · {}", tr("dlg.unsaved"));
                }
                if !status.is_empty() {
                    accessible = format!("{accessible} · {status}");
                }
                let tooltip = {
                    let mut lines = Vec::new();
                    if row_label != name {
                        lines.push(row_label.clone());
                    } else if title != name {
                        lines.push(title.clone());
                    }
                    if !paths.is_empty() {
                        lines.extend(paths.iter().cloned());
                    }
                    if !status.is_empty() {
                        lines.push(status.clone());
                    }
                    if lines.is_empty() {
                        title.clone()
                    } else {
                        lines.join("\n")
                    }
                };
                let haystack = format!(
                    "{title}\n{row_label}\n{kind}\n{status}\n{}",
                    paths.join("\n")
                );
                TabFace {
                    index,
                    id: tab.id,
                    name,
                    modified,
                    pinned: tab.pinned,
                    icon: tab.icon(),
                    row_label,
                    kind,
                    status,
                    accessible,
                    paths,
                    tooltip,
                    haystack,
                }
            })
            .collect()
    }

    /// Cheap per-tab status for the workspace overview: no recompare, no screenshots.
    fn tab_overview_meta(&self, index: usize, tab: &Tab, with_review: bool) -> TabOverviewMeta {
        let read_only = match &tab.content {
            Content::Text(v) => v.panes.iter().any(|p| p.doc.read_only),
            Content::Binary(v) => v.read_only.iter().any(|&r| r),
            Content::Image(v) => v.read_only.iter().any(|&r| r),
            Content::Folder(v) => v.read_only.iter().any(|&r| r),
            Content::Diffs(v) => v.any_read_only(),
            Content::Web(_) | Content::RemoteFolder(_) => false,
        };
        let rules = self
            .tab_rules(index)
            .filter(|r| !r.trim().is_empty())
            .map(|r| rules::display_name(&r).to_string());
        let conflicts = match &tab.content {
            Content::Text(v) if v.panes.len() >= 3 => Some(v.conflicts_left()),
            _ => None,
        };
        let review = if with_review {
            match &tab.content {
                Content::Folder(v) => v.overview_review_progress(&self.cfg),
                _ => None,
            }
        } else {
            None
        };
        (read_only, rules, conflicts, review)
    }

    /// Tab search menu: open comparisons with a close icon, and comparisons closed
    /// this session. Sized itself so a narrow menu bar cannot squash the list.
    fn open_tabs_popup(&self, ui: &mut egui::Ui) -> OpenTabsAction {
        ui.spacing_mut().button_padding = widgets::MENU_ITEM_PADDING;
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.set_width(ui.available_width());
        // Ages freeze at the moment the menu opened, so they do not tick each second.
        let age_now = self
            .switcher_opened_at
            .unwrap_or_else(std::time::Instant::now);
        let query_id = egui::Id::unique("open_tabs_query");
        let cursor_id = egui::Id::unique("open_tabs_cursor");
        let armed_id = egui::Id::unique("open_tabs_search_armed");
        let expand_id = egui::Id::unique("closed_tabs_expanded");
        let mut query: String = ui.data(|d| d.get_temp(query_id)).unwrap_or_default();
        let shortcut = Cmd::SwitchTabs.shown_key();
        let shortcut_font = FontId::proportional(theme::size::caption());
        let shortcut_w = (tab_text_width(ui, &shortcut, &shortcut_font) + 12.0).max(26.0);
        let search = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let field_w = (ui.available_width() - shortcut_w - 6.0).max(40.0);
                let search = widgets::search_edit(ui, &mut query, tr("tab.search"), field_w);
                let (badge_rect, badge) = ui.allocate_exact_size(
                    vec2(shortcut_w, search.rect.height().max(24.0)),
                    Sense::hover(),
                );
                paint_shortcut_badge(ui, badge_rect, &shortcut);
                badge.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Label, true, shortcut.clone())
                });
                search
            })
            .inner;
        name_tab_search(ui, &search, &query);
        if !ui.data(|d| d.get_temp(armed_id)).unwrap_or(false) {
            search.request_focus();
            ui.data_mut(|d| d.insert_temp(armed_id, true));
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            ui.close();
        }
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        let faces = self.build_tab_faces(true);
        let matched: Vec<&TabFace> = faces
            .iter()
            .filter(|face| tabs::tab_matches(&query, &face.haystack))
            .collect();
        let filtering = !query.trim().is_empty();
        let closed_matched: Vec<usize> = self
            .closed_tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tabs::tab_matches(&query, &tab.haystack))
            .map(|(index, _)| index)
            .collect();
        let mut expanded: bool = ui.data(|d| d.get_temp(expand_id)).unwrap_or(false);
        let show_closed_header =
            !self.closed_tabs.is_empty() && (!filtering || !closed_matched.is_empty());
        enum Pick {
            Open(usize),
            Closed(usize),
        }
        // Closed comparisons stay in the Up/Down list even while the section is
        // collapsed, so the keyboard can reach them; moving onto one expands it.
        let mut picks = Vec::new();
        for face in &matched {
            picks.push(Pick::Open(face.index));
        }
        if show_closed_header {
            for index in &closed_matched {
                picks.push(Pick::Closed(*index));
            }
        }
        // After dismiss the cursor is cleared; open on the current tab, not the first row.
        let cursor_missing = ui.data(|d| d.get_temp::<usize>(cursor_id)).is_none();
        let mut cursor: usize = if cursor_missing {
            picks
                .iter()
                .position(|p| match p {
                    Pick::Open(i) => *i == self.active && !self.showing_start,
                    Pick::Closed(_) => false,
                })
                .unwrap_or(0)
        } else {
            ui.data(|d| d.get_temp(cursor_id)).unwrap_or(0)
        };
        if !picks.is_empty() {
            cursor = cursor.min(picks.len() - 1);
        }
        let keys = tab_search_keys(ui, &search, cursor, picks.len());
        cursor = keys.cursor;
        // Expand when the cursor is already on a closed row (including the
        // common case of no open tabs left), not only after an arrow move.
        if matches!(picks.get(cursor), Some(Pick::Closed(_))) {
            expanded = true;
            ui.data_mut(|d| d.insert_temp(expand_id, true));
        }
        let show_closed_rows = show_closed_header && (expanded || filtering);
        ui.data_mut(|d| {
            d.insert_temp(query_id, query);
            d.insert_temp(cursor_id, cursor);
        });
        let mut action = OpenTabsAction::default();
        if keys.enter {
            match picks.get(cursor) {
                Some(Pick::Open(index)) => {
                    action.activate = Some(*index);
                    ui.close();
                }
                Some(Pick::Closed(index)) => {
                    action.reopen = Some(*index);
                    ui.close();
                }
                None => {}
            }
        }
        // Enter blurs the field; keep the keyed highlight for that frame.
        let search_focused = search.has_focus() || keys.enter;
        // Scroll the keyed row into view on first open, not only after Up/Down.
        let scroll_keyed = keys.moved || cursor_missing;
        ui.label(
            egui::RichText::new(tr("tab.open_tabs"))
                .size(theme::size::caption())
                .color(pal(ui).text_dim),
        );
        ui.add_space(2.0);
        let row_h = 42.0 + theme::grow() * 0.6;
        if matched.is_empty() && (filtering || !show_closed_header) {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(tr("tab.no_match"))
                    .size(theme::size::dense())
                    .color(pal(ui).text_dim),
            );
        } else if !matched.is_empty() {
            let room = (ui.ctx().content_rect().bottom() - ui.cursor().top() - 12.0).max(140.0);
            let closed_budget = if show_closed_rows {
                (closed_matched.len() as f32 * (row_h + 2.0) + 8.0).min(200.0) + 32.0
            } else if show_closed_header {
                36.0
            } else {
                0.0
            };
            let list_h = (room - closed_budget).clamp(96.0, 380.0);
            egui::ScrollArea::vertical()
                .id_salt("open_tabs_list")
                .max_height(list_h)
                .auto_shrink([false, true])
                .animated(false)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for face in &matched {
                        let seen = self.tab_seen.get(&face.id).copied();
                        let age = seen
                            .map(|at| tab_age_label(at, age_now))
                            .unwrap_or_else(|| tr("tab.just_now").to_string());
                        let subtitle = tab_menu_subtitle(&tab_menu_place(face), &face.status, &age);
                        let keyed = search_focused
                            && matches!(picks.get(cursor), Some(Pick::Open(index)) if *index == face.index);
                        let hit = switch_menu_row(
                            ui,
                            &MenuRow {
                                salt: "open_tab_row",
                                id: face.id,
                                icon: face.icon,
                                title: &face.name,
                                subtitle: &subtitle,
                                accessible: &face.accessible,
                                tooltip: &face.tooltip,
                                pinned: face.pinned,
                                modified: face.modified,
                                selected: face.index == self.active && !self.showing_start,
                                keyed,
                                pin: true,
                                close: !face.pinned,
                                scroll: keyed && scroll_keyed,
                            },
                        );
                        if hit.pin {
                            action.pin = Some(face.index);
                        } else if hit.close {
                            action.close = Some(face.index);
                        } else if hit.activate {
                            action.activate = Some(face.index);
                            ui.close();
                        }
                    }
                });
        }
        if show_closed_header {
            ui.add_space(4.0);
            ui.separator();
            let header = closed_tabs_header(ui, show_closed_rows);
            if header.clicked() && !matched.is_empty() {
                expanded = !expanded;
                ui.data_mut(|d| d.insert_temp(expand_id, expanded));
                if !expanded {
                    // Collapse leaves the cursor on an open tab so it does not
                    // auto-expand again on the next frame.
                    cursor = cursor.min(matched.len() - 1);
                    ui.data_mut(|d| d.insert_temp(cursor_id, cursor));
                }
            }
            let show_closed_rows = show_closed_header && (expanded || filtering);
            if show_closed_rows {
                let closed_h = (closed_matched.len() as f32 * (row_h + 2.0) + 8.0).min(200.0);
                egui::ScrollArea::vertical()
                    .id_salt("closed_tabs_list")
                    .max_height(closed_h)
                    .auto_shrink([false, true])
                    .animated(false)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 1.0;
                        for index in &closed_matched {
                            let tab = &self.closed_tabs[*index];
                            let age = tab_age_label(tab.closed_at, age_now);
                            let subtitle = tab_menu_subtitle(&tab.place, "", &age);
                            let keyed = search_focused
                                && matches!(picks.get(cursor), Some(Pick::Closed(i)) if i == index);
                            let hit = switch_menu_row(
                                ui,
                                &MenuRow {
                                    salt: "closed_tab_row",
                                    id: tab.id,
                                    icon: tab.icon,
                                    title: &tab.name,
                                    subtitle: &subtitle,
                                    accessible: &tab.name,
                                    tooltip: &tab.place,
                                    pinned: false,
                                    modified: false,
                                    selected: false,
                                    keyed,
                                    pin: false,
                                    close: false,
                                    scroll: keyed && scroll_keyed,
                                },
                            );
                            if hit.activate {
                                action.reopen = Some(*index);
                                ui.close();
                            }
                        }
                    });
            }
        }
        action
    }

    fn tab_splitter(&mut self, ui: &mut egui::Ui, height: f32, preferred: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(6.0, height), Sense::hover());
        let resp = ui.interact(
            rect,
            egui::Id::unique("vertical_tab_splitter"),
            Sense::click_and_drag(),
        );
        let p = pal(ui);
        let color = if resp.has_focus() && !resp.dragged() && !resp.hovered() {
            p.focus
        } else if resp.dragged() || resp.hovered() {
            p.accent
        } else {
            p.border
        };
        ui.painter()
            .vline(rect.center().x, rect.y_range(), Stroke::new(1.0, color));
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, tr("tab.width")));
        widgets::focus_ring(ui, &resp, rect, theme::radius::SM);
        if resp.has_focus() {
            ui.memory_mut(|mem| {
                mem.set_focus_lock_filter(
                    resp.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        tab: false,
                        escape: false,
                    },
                );
            });
        }
        let mut delta = if resp.dragged() {
            resp.drag_delta().x
        } else {
            0.0
        };
        if resp.has_focus() {
            let step = if ui.input(|i| i.modifiers.shift) {
                16.0
            } else {
                8.0
            };
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowRight)) {
                delta += step;
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft)) {
                delta -= step;
            }
        }
        if delta != 0.0 {
            let next = clamp_vertical_tab_width(preferred + delta);
            self.edit_tab_presentation(|cfg| cfg.vertical_tab_width = next);
        }
    }

    fn vertical_tabs(&mut self, ui: &mut egui::Ui, rail: bool, can_expand: bool) -> TabOutcome {
        self.finish_tab_drag_reveal(ui);
        let mut outcome = TabOutcome::default();
        let p = pal(ui);
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, p.bar_background);
        if rail {
            let edge = ui.max_rect();
            ui.painter().vline(
                edge.right() - 0.5,
                edge.y_range(),
                Stroke::new(1.0, p.border),
            );
        }
        ui.set_width(ui.available_width());
        let n_tabs = self.tabs.len();
        let pins: Vec<bool> = self.tabs.iter().map(|t| t.pinned).collect();
        if rail {
            ui.vertical_centered(|ui| {
                let expand = widgets::icon_button_enabled(
                    ui,
                    can_expand,
                    Icon::ChevronRight,
                    if can_expand {
                        tr("tab.expand")
                    } else {
                        tr("tab.expand_narrow")
                    },
                );
                if expand.clicked() {
                    self.edit_tab_presentation(|cfg| cfg.vertical_tabs_collapsed = false);
                    self.invalidate_tab_reveal();
                }
                if widgets::icon_button(ui, Icon::TabsHorizontal, tr("tab.layout_horizontal"))
                    .clicked()
                {
                    self.edit_tab_presentation(|cfg| cfg.tab_layout = TabLayoutMode::Horizontal);
                }
                let search = widgets::icon_button(
                    ui,
                    Icon::ChevronDown,
                    &widgets::with_key(tr("tab.switcher"), Cmd::SwitchTabs.key()),
                )
                .on_hover_text(tr("tab.switcher_tip"));
                note_switcher_anchor(ui, search.interact_rect);
                if search.clicked() {
                    self.toggle_switcher(ui.ctx());
                }
                if !self.showing_start {
                    if let Some(tab) = self.tabs.get(self.active) {
                        let (rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                        ui.painter()
                            .rect_filled(rect, theme::radius::MD, p.item_selected);
                        crate::ui::icons::paint(
                            ui.painter(),
                            egui::Rect::from_center_size(
                                rect.center(),
                                egui::Vec2::splat(theme::icon_px(15.0)),
                            ),
                            tab.icon(),
                            p.accent,
                        );
                    }
                }
                if widgets::icon_button(ui, Icon::Plus, tr("tab.home")).clicked() {
                    outcome.show_home = true;
                }
            });
            return outcome;
        }

        // Keep the title, search field and list clear of the sidebar edges.
        let side_pad = theme::space::MD as f32;
        ui.add_space(f32::from(theme::space::XS));
        // Buttons are placed in a fixed-height row first, so a long title
        // truncates in the space that is left instead of covering them.
        let header_h = 28.0_f32.max(
            ui.fonts_mut(|fonts| fonts.row_height(&FontId::proportional(theme::size::control())))
                + 8.0,
        );
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), header_h), Sense::hover());
        let header = egui::Rect::from_min_max(
            egui::pos2(row.left() + side_pad, row.top()),
            egui::pos2(
                (row.right() - side_pad).max(row.left() + side_pad),
                row.bottom(),
            ),
        );
        // The keyboard shortcut opens the same menu when the strip button is not on screen.
        note_switcher_anchor(
            ui,
            egui::Rect::from_min_size(
                header.left_top(),
                egui::vec2(header.height(), header.height()),
            ),
        );
        let mut buttons = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(header)
                .layout(Layout::right_to_left(Align::Center)),
        );
        buttons.spacing_mut().item_spacing.x = 2.0;
        if widgets::icon_button(&mut buttons, Icon::ChevronLeft, tr("tab.collapse")).clicked() {
            self.edit_tab_presentation(|cfg| cfg.vertical_tabs_collapsed = true);
            self.invalidate_tab_reveal();
        }
        if widgets::icon_button(
            &mut buttons,
            Icon::TabsHorizontal,
            tr("tab.layout_horizontal"),
        )
        .clicked()
        {
            self.edit_tab_presentation(|cfg| cfg.tab_layout = TabLayoutMode::Horizontal);
        }
        if widgets::icon_button(&mut buttons, Icon::Plus, tr("tab.home")).clicked() {
            outcome.show_home = true;
        }
        let title = egui::Rect::from_min_max(
            header.min,
            egui::pos2(
                (buttons.min_rect().left() - 4.0).max(header.left()),
                header.bottom(),
            ),
        );
        let mut title_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(title)
                .layout(Layout::left_to_right(Align::Center)),
        );
        title_ui.add(
            egui::Label::new(
                egui::RichText::new(trf("tab.open_count", &[("n", n_tabs.to_string())]))
                    .font(FontId::proportional(theme::size::small()))
                    .color(p.text_dim),
            )
            .truncate(),
        );
        ui.add_space(f32::from(theme::space::XS));
        let query_id = egui::Id::unique("vertical_tab_query");
        let cursor_id = egui::Id::unique("vertical_tab_cursor");
        let mut query: String = ui.data(|d| d.get_temp(query_id)).unwrap_or_default();
        let previous = query.clone();
        let search = ui
            .horizontal(|ui| {
                ui.add_space(side_pad);
                let width = (ui.available_width() - side_pad).max(1.0);
                widgets::search_edit(ui, &mut query, tr("tab.search"), width)
            })
            .inner;
        name_tab_search(ui, &search, &query);
        if query != previous {
            self.invalidate_tab_reveal();
        }
        if search.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            query.clear();
            self.invalidate_tab_reveal();
        }
        let faces = self.tab_faces();
        let matched: Vec<&TabFace> = faces
            .iter()
            .filter(|face| tabs::tab_matches(&query, &face.haystack))
            .collect();
        let filtering = !query.trim().is_empty();
        let active_hidden = filtering && !matched.iter().any(|face| face.index == self.active);
        if active_hidden {
            ui.horizontal(|ui| {
                ui.add_space(side_pad);
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - side_pad).max(1.0));
                    ui.label(
                        egui::RichText::new(tr("tab.hidden_active"))
                            .size(theme::size::small())
                            .color(p.text_dim),
                    );
                    if ui
                        .add(egui::Button::new(tr("tab.clear_search")).truncate())
                        .clicked()
                    {
                        query.clear();
                        self.invalidate_tab_reveal();
                    }
                });
            });
        }
        ui.data_mut(|d| d.insert_temp(query_id, query.clone()));
        // Prefer the current tab when the list has no saved cursor yet.
        let mut cursor: usize = match ui.data(|d| d.get_temp::<usize>(cursor_id)) {
            Some(c) => c,
            None => matched
                .iter()
                .position(|face| face.index == self.active && !self.showing_start)
                .unwrap_or(0),
        };
        if !matched.is_empty() {
            cursor = cursor.min(matched.len() - 1);
        }
        let keys = tab_search_keys(ui, &search, cursor, matched.len());
        cursor = keys.cursor;
        ui.data_mut(|d| d.insert_temp(cursor_id, cursor));
        if keys.enter {
            if let Some(face) = matched.get(cursor) {
                outcome.activate = Some(face.index);
            }
        }
        if matched.is_empty() {
            ui.add_space(f32::from(theme::space::MD));
            ui.horizontal(|ui| {
                ui.add_space(side_pad);
                ui.set_max_width((ui.available_width() - side_pad).max(1.0));
                ui.label(tr("tab.no_match"));
            });
            return outcome;
        }
        let title_row =
            ui.fonts_mut(|fonts| fonts.row_height(&FontId::proportional(theme::size::dense())));
        // One brief basename line; folder / path detail is on hover and in Open tabs.
        let compact = theme::look().compact;
        let row_pad = if compact { 4.0 } else { 6.0 };
        let min_row = if compact { 26.0 } else { 32.0 };
        let row_h = (min_row + theme::grow()).max(row_pad + title_row + row_pad);
        ui.add_space(f32::from(theme::space::XS));
        ui.spacing_mut().item_spacing.y = if compact { 2.0 } else { 3.0 };
        let spacing = ui.spacing().item_spacing.y;
        let list_h = ui.available_height();
        let seen_h_id = egui::Id::unique("vertical_tab_list_seen_h");
        if tab_size_stable_debounced(ui, seen_h_id, list_h) {
            // Shrinking the window can clip the active row while shown_active
            // still claims it is in view.
            self.invalidate_tab_reveal();
        }
        let reveal = self.shown_active != Some(self.active)
            && matched.iter().any(|face| face.index == self.active);
        let offset_id = egui::Id::unique("vertical_tab_list_offset");
        let page_id = egui::Id::unique("vertical_tab_page");
        let snap_id = egui::Id::unique("vertical_tab_snap");
        let pending_page: Option<f32> = ui.data_mut(|d| d.remove_temp::<f32>(page_id));
        let pending_snap: Option<f32> = ui.data_mut(|d| d.remove_temp::<f32>(snap_id));
        let mut area = egui::ScrollArea::vertical()
            .id_salt("vertical_tab_list")
            .animated(true)
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        // Seed the offset once per reveal episode. Re-applying every frame
        // fights scroll_to_rect's centering and can pin the list at the top.
        let seed_id = egui::Id::unique("vertical_tab_list_reveal");
        let seed_key = (self.active, self.tab_reveal_nonce);
        let seeded: Option<(usize, u32)> = ui.data(|d| d.get_temp(seed_id));
        if reveal && seeded != Some(seed_key) {
            if let Some(pos) = matched.iter().position(|face| face.index == self.active) {
                // Top-align so the active row is always in the virtualized range;
                // scroll_to_rect then centers it. A center estimate from
                // available_height can undershoot and stall reveal.
                area = area.vertical_scroll_offset(pos as f32 * (row_h + spacing));
            }
            ui.data_mut(|d| d.insert_temp(seed_id, seed_key));
        } else if let Some(target) = pending_page {
            area = area.vertical_scroll_offset(target);
        } else if let Some(target) = pending_snap {
            area = area.vertical_scroll_offset(target);
        }
        let recovery_on = self.cfg.recovery;
        let active = self.active;
        let showing_start = self.showing_start;
        let search_focused = search.has_focus();
        let no_recovery: Vec<bool> = self.tabs.iter().map(|tab| tab.no_recovery).collect();
        let mut revealed = false;
        let scrolled = area.show_rows(ui, row_h, matched.len(), |ui, range| {
            let list_top = ui.max_rect().top();
            let rows_before = range.start;
            let mut dragging = None;
            for row in range {
                let face = matched[row];
                let (row_slot, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
                let rect = egui::Rect::from_min_max(
                    egui::pos2(row_slot.left() + side_pad, row_slot.top()),
                    egui::pos2(
                        (row_slot.right() - side_pad).max(row_slot.left() + side_pad),
                        row_slot.bottom(),
                    ),
                );
                let close_w = theme::icon_px(20.0);
                let close_rect = egui::Rect::from_center_size(
                    egui::pos2(rect.right() - 8.0 - close_w / 2.0, rect.center().y),
                    egui::Vec2::splat(close_w),
                );
                let body = egui::Rect::from_min_max(
                    rect.min,
                    egui::pos2(close_rect.left(), rect.bottom()),
                );
                let sense = if filtering {
                    Sense::click()
                } else {
                    Sense::click_and_drag()
                };
                let resp = ui.interact(body, egui::Id::unique(("tab", face.id)), sense);
                let close_resp = ui.interact(
                    close_rect,
                    egui::Id::unique(("tab_close", face.id)),
                    if face.pinned {
                        Sense::hover()
                    } else {
                        Sense::click()
                    },
                );
                let is_active = !showing_start && face.index == active;
                // Visible label is the filename; a11y keeps path / pin / unsaved / status.
                resp.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::Button,
                        true,
                        is_active,
                        &face.accessible,
                    )
                });
                close_resp.widget_info(|| tab_end_info(face));
                let keyed = search_focused && row == cursor;
                let hovered = resp.hovered() || close_resp.hovered();
                let pointed = hovered || resp.has_focus() || close_resp.has_focus();
                let (closable, show_dirty) = tab_end_slot(is_active, face.modified, pointed, keyed);
                // A pinned tab's pin takes the close control's place.
                let closable = closable && !face.pinned;
                let show_close = closable || face.pinned;
                let painter = ui.painter();
                let pill = rect.shrink2(vec2(0.0, 1.0));
                paint_tab_surface(
                    painter,
                    pill,
                    &p,
                    TabSurface {
                        document: false,
                        active: is_active,
                        hovered,
                        keyed,
                        dragged: resp.dragged(),
                        attached: false,
                    },
                );
                let icon_w = theme::icon_px(14.0);
                let text_left = rect.left() + 16.0 + icon_w;
                // The dot sits beside the close control, so the title clears both.
                let end_pad = if show_close && show_dirty {
                    22.0
                } else if show_close || show_dirty {
                    8.0
                } else {
                    0.0
                };
                let text_right = if show_close {
                    close_rect.left() - end_pad
                } else if show_dirty {
                    rect.right() - 16.0
                } else {
                    rect.right() - 8.0
                };
                let text_w = (text_right - text_left).max(8.0);
                let title_font = if is_active {
                    theme::semibold(theme::size::dense())
                } else {
                    FontId::proportional(theme::size::dense())
                };
                let title = fit_tab_text(ui, &face.name, &title_font, text_w);
                let title_galley =
                    egui::WidgetText::from(egui::RichText::new(title).font(title_font))
                        .into_galley(
                            ui,
                            Some(egui::TextWrapMode::Truncate),
                            text_w,
                            egui::TextStyle::Body,
                        );
                let emphasized = is_active || hovered || keyed;
                crate::ui::icons::paint(
                    painter,
                    egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 8.0 + icon_w / 2.0, rect.center().y),
                        egui::Vec2::splat(icon_w),
                    ),
                    face.icon,
                    if is_active {
                        p.accent
                    } else if emphasized {
                        p.text
                    } else {
                        p.text_dim
                    },
                );
                painter.galley(
                    egui::pos2(text_left, rect.center().y - title_galley.size().y / 2.0),
                    title_galley,
                    if emphasized { p.text } else { p.text_dim },
                );
                if show_dirty {
                    let dot_x = if show_close {
                        close_rect.left() - 8.0
                    } else {
                        rect.right() - 12.0
                    };
                    painter.circle_filled(egui::pos2(dot_x, rect.center().y), 3.5, p.accent);
                }
                if face.pinned {
                    paint_tab_pin(painter, close_rect, &p);
                } else if show_close {
                    if close_resp.hovered() || close_resp.has_focus() {
                        painter.circle_filled(
                            close_rect.center(),
                            close_w * 0.46,
                            p.control_pressed,
                        );
                    }
                    crate::ui::icons::paint(
                        painter,
                        egui::Rect::from_center_size(
                            close_rect.center(),
                            egui::Vec2::splat(theme::icon_px(11.0)),
                        ),
                        Icon::Close,
                        if close_resp.hovered() {
                            p.text
                        } else {
                            p.text_dim
                        },
                    );
                }
                widgets::focus_ring(ui, &resp, pill, theme::radius::LG);
                widgets::focus_ring(ui, &close_resp, close_rect, theme::radius::LG);
                let _ = resp.clone().on_hover_text(&face.tooltip);
                let _ = close_resp.clone().on_hover_text(if face.pinned {
                    tr("tab.pinned_tip").to_owned()
                } else {
                    Cmd::CloseTab.tip()
                });
                if (closable && close_resp.clicked()) || (resp.middle_clicked() && !face.pinned) {
                    outcome.close = Some(face.index);
                } else if resp.clicked() {
                    outcome.activate = Some(face.index);
                }
                if resp.dragged() {
                    dragging = Some(face.index);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                resp.context_menu(|ui| {
                    show_tab_menu(
                        ui,
                        face,
                        &pins,
                        recovery_on,
                        !no_recovery.get(face.index).copied().unwrap_or(false),
                        &mut outcome,
                    );
                });
                if row == cursor && keys.moved {
                    ui.scroll_to_rect(rect, Some(Align::Center));
                } else if is_active && reveal && !ui.input(|i| i.pointer.is_decidedly_dragging()) {
                    // Match the horizontal strip: only finish reveal once the
                    // row sits in the clip. Calling scroll_to_rect alone is not
                    // enough — centering can take another frame. A row taller
                    // than the viewport only needs its top edge in view.
                    // Skip while drag-reordering so edge auto-scroll can move.
                    let clip = ui.clip_rect();
                    let fits = rect.height() <= clip.height() + 0.5;
                    let in_view = if fits {
                        rect.top() >= clip.top() - 0.5 && rect.bottom() <= clip.bottom() + 0.5
                    } else {
                        rect.top() >= clip.top() - 0.5 && rect.top() <= clip.bottom() - 0.5
                    };
                    if in_view {
                        revealed = true;
                    } else {
                        ui.scroll_to_rect(
                            rect,
                            Some(if fits { Align::Center } else { Align::Min }),
                        );
                    }
                }
            }
            if let (Some(from), Some(pos)) = (dragging, ui.ctx().pointer_interact_pos()) {
                let clip = ui.clip_rect();
                // Keep drag-reorder inside the list, like the horizontal strip
                // which ignores pointers outside the tab slot.
                if clip.contains(pos) {
                    let edge = 28.0;
                    let step = 520.0 * ui.input(|i| i.stable_dt.min(0.05));
                    if pos.y < clip.top() + edge {
                        ui.scroll_with_delta(vec2(0.0, step));
                    } else if pos.y > clip.bottom() - edge {
                        ui.scroll_with_delta(vec2(0.0, -step));
                    }
                    let row_with = row_h + ui.spacing().item_spacing.y;
                    let content_y = pos.y - list_top + rows_before as f32 * row_with;
                    let to = (content_y / row_with)
                        .floor()
                        .clamp(0.0, (matched.len() - 1) as f32)
                        as usize;
                    let to = matched[to].index;
                    if to != from {
                        outcome.drag_move = Some((from, to));
                    }
                }
            }
        });
        if revealed {
            self.shown_active = Some(self.active);
        } else if reveal {
            // Not yet in view (or not virtualized). Drop the seed so the next
            // paint can re-seed; do not mark shown_active — that would pretend
            // success and leave the active row clipped until another invalidate.
            let attempts_id = egui::Id::unique(("vertical_tab_reveal_try", seed_key));
            let attempts: u8 = ui.data(|d| d.get_temp(attempts_id)).unwrap_or(0);
            if attempts < 8 {
                ui.data_mut(|d| {
                    d.remove_temp::<(usize, u32)>(seed_id);
                    d.insert_temp(attempts_id, attempts + 1);
                });
                ui.ctx().request_repaint();
            }
            // After the cap, stop requesting repaints but leave shown_active
            // unset so a later invalidate (resize, activate, …) can retry.
        }
        let viewport = scrolled.inner_rect;
        let offset_y = scrolled.state.clamped_offset().y;
        ui.data_mut(|d| d.insert_temp(offset_id, offset_y));
        let edges = tabs::overflow_edges(offset_y, viewport.height(), scrolled.content_size.y);
        let n_rows = matched.len();
        let vh = viewport.height();
        // Snap to a whole row once the wheel settles (same idea as the strip).
        let gesturing = ui.input(|i| {
            i.smooth_scroll_delta().length_sq() > 0.5 || i.pointer.is_decidedly_dragging()
        });
        let settled =
            pending_page.is_none() && !gesturing && scrolled.state.velocity().y.abs() < 8.0;
        if settled && (edges.before || edges.after) {
            let target = tabs::snap_scroll_offset_1d(n_rows, row_h, spacing, vh, offset_y);
            if (target - offset_y).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(snap_id, target));
                ui.ctx().request_repaint();
            }
        }
        let row_stride = row_h + spacing;
        let (off_above, off_below) = matched
            .iter()
            .position(|face| face.index == self.active)
            .map(|pos| {
                let top = pos as f32 * row_stride;
                let bottom = top + row_h;
                let view_bottom = offset_y + vh;
                let fits = row_h <= vh + 0.5;
                // Same bar as reveal: tall rows only need their top edge in view.
                let in_view = if fits {
                    top >= offset_y - 0.5 && bottom <= view_bottom + 0.5
                } else {
                    top >= offset_y - 0.5 && top <= view_bottom - 0.5
                };
                if in_view {
                    (false, false)
                } else if bottom < offset_y + 0.5 || top < offset_y - 0.5 {
                    (true, false)
                } else {
                    (false, true)
                }
            })
            .unwrap_or((false, false));
        let fade = TAB_EDGE_JUMP_FADE;
        let fade_rect = egui::Rect::from_min_max(
            egui::pos2(viewport.left() + side_pad, viewport.top()),
            egui::pos2(
                (viewport.right() - side_pad).max(viewport.left() + side_pad),
                viewport.bottom(),
            ),
        );
        // Overflow fades page; accent when the active tab is off that end
        // (no floating name chip — same contract as the horizontal strip).
        // Hide while the list is still gesturing or coasting so marks do not flicker.
        let edge_quiet = !gesturing && scrolled.state.velocity().y.abs() < 8.0;
        if edge_quiet && edges.before {
            let band = egui::Rect::from_min_size(fade_rect.min, vec2(fade_rect.width(), fade));
            paint_overflow_fade(ui.painter(), band, p.bar_background, false, true);
            if off_above {
                paint_list_jump_accent(ui, band, true);
            }
            if overflow_fade_hit(
                ui,
                band,
                egui::Id::unique("vertical_tab_fade_before"),
                off_above,
                tr("tab.jump_active_above"),
                tr("tab.page_above"),
            ) {
                if off_above {
                    self.invalidate_tab_reveal();
                } else {
                    let next =
                        tabs::page_scroll_offset_1d(n_rows, row_h, spacing, vh, offset_y, -1.0);
                    ui.data_mut(|d| d.insert_temp(page_id, next));
                }
                ui.ctx().request_repaint();
            }
        }
        if edge_quiet && edges.after {
            let band = egui::Rect::from_min_max(
                egui::pos2(fade_rect.left(), fade_rect.bottom() - fade),
                fade_rect.max,
            );
            paint_overflow_fade(ui.painter(), band, p.bar_background, false, false);
            if off_below {
                paint_list_jump_accent(ui, band, false);
            }
            if overflow_fade_hit(
                ui,
                band,
                egui::Id::unique("vertical_tab_fade_after"),
                off_below,
                tr("tab.jump_active_below"),
                tr("tab.page_below"),
            ) {
                if off_below {
                    self.invalidate_tab_reveal();
                } else {
                    let next =
                        tabs::page_scroll_offset_1d(n_rows, row_h, spacing, vh, offset_y, 1.0);
                    ui.data_mut(|d| d.insert_temp(page_id, next));
                }
                ui.ctx().request_repaint();
            }
        }
        outcome
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        self.finish_tab_drag_reveal(ui);
        let p = pal(ui);
        let mut close: Option<usize> = None;
        let mut activate: Option<usize> = None;
        let mut show_home = false;
        let mut tab_cmd: Option<Cmd> = None;
        let mut recovery_toggle: Option<usize> = None;
        let mut pin_toggle: Option<usize> = None;
        let recovery_on = self.cfg.recovery;
        let mut drag_move: Option<(usize, usize)> = None;
        let page_id = egui::Id::unique("tab_strip_page_dir");
        let pending_page: f32 = ui
            .data_mut(|d| d.remove_temp::<f32>(page_id))
            .unwrap_or(0.0);
        let n_tabs = self.tabs.len();
        let pins: Vec<bool> = self.tabs.iter().map(|t| t.pinned).collect();
        let faces = self.tab_faces();
        // One brief basename line; folder / path detail is on hover.
        let tab_height = theme::density::tab();
        let mut active_span: Option<egui::Rect> = None;
        // Chrome-style: pull-down on the left; tabs; + opens Home (start page); layout.
        let row = ui.allocate_ui_with_layout(
            vec2(ui.available_width(), tab_height),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let spacing_x = ui.spacing().item_spacing.x;
                let state_id = egui::Id::unique("tab_strip_scroll_metrics");
                let (offset, _width, max): (f32, f32, f32) =
                    ui.data(|d| d.get_temp(state_id)).unwrap_or_default();
                let icon_w = theme::icon_px(14.0);
                let close_w = theme::icon_px(20.0);
                let chrome = tabs::tab_chrome(icon_w, close_w);
                let measure_font = FontId::proportional(theme::size::dense());
                let active_font = theme::semibold(theme::size::dense());
                // Each tab keeps a readable floor from its own name. A single-file
                // tab must not inherit the width of a two-sided sample. The active
                // tab is measured in semibold so activating it does not truncate.
                let max_tab = tabs::TAB_MAX;
                let mut preferred = Vec::with_capacity(n_tabs);
                let mut mins = Vec::with_capacity(n_tabs);
                for (i, face) in faces.iter().enumerate() {
                    let font = if i == self.active && !self.showing_start {
                        &active_font
                    } else {
                        &measure_font
                    };
                    let title_w = tab_text_width(ui, &face.name, font);
                    let floor_w = tab_face_title_floor(ui, &face.name, font);
                    let face_min = tabs::readable_tab_width(chrome, floor_w);
                    let cap = max_tab.max(face_min);
                    mins.push(face_min);
                    preferred.push((chrome + title_w).clamp(face_min, cap));
                }
                // While the strip overflows, both arrows stay on screen so paging
                // does not shift the row or leave an empty slot that looks like a
                // blank tab. The arrow that cannot move is disabled. The button
                // matches `icon_button`: icon plus padding, at least 30.
                let scroll_btn = (theme::icon_px(16.0) + 20.0).max(30.0);
                let icon_btn = scroll_btn;
                // Last frame's hidden count: idle icon vs stable overflowing reservation.
                let hidden_id = egui::Id::unique("tab_strip_hidden_count");
                let hidden_prev: usize = ui.data(|d| d.get_temp(hidden_id)).unwrap_or(0);
                let switcher_w = switcher_trail_slot_width(ui, hidden_prev, n_tabs);
                // Chrome: [▼] [tabs…] [+] …… [layout]. + follows the tabs; layout stays right.
                // Leading includes the XS gap after the pull-down (plus item spacing on both sides).
                let leading = switcher_w + spacing_x + theme::space::XS as f32 + spacing_x;
                let trail = 2.0 * icon_btn + 2.0 * spacing_x;
                // Debounce the row's outer width, not strip avail: Open-tabs
                // collapsing must not re-reveal and yank the strip.
                let row_w = ui.available_width();
                let max_avail = (row_w - leading - trail).max(1.0);
                // Reveal again after the window width settles (not every resize frame).
                // An arrow appearing must not do it: that follows a page scroll
                // and would pull the current tab back over the page.
                let row_id = egui::Id::unique("tab_strip_row_w");
                if tab_size_stable_debounced(ui, row_id, row_w) {
                    self.invalidate_tab_reveal();
                }
                let slot_w = scroll_btn + spacing_x;
                let strip_both = (max_avail - 2.0 * slot_w).max(1.0);
                let laid_both = tabs::layout_strip(
                    &preferred,
                    strip_both,
                    tabs::TAB_GAP,
                    &mins,
                    Some(self.active),
                );
                let content_both = tabs::strip_content_width(&laid_both.widths, tabs::TAB_GAP);
                let overflows = laid_both.scrolls && content_both > strip_both + 0.5;
                // When tabs fit, shrink the strip to their width so + sits next to the last tab.
                let avail = if overflows {
                    max_avail
                } else {
                    let laid_fit = tabs::layout_strip(
                        &preferred,
                        max_avail,
                        tabs::TAB_GAP,
                        &mins,
                        Some(self.active),
                    );
                    tabs::strip_content_width(&laid_fit.widths, tabs::TAB_GAP)
                        .min(max_avail)
                        .max(1.0)
                };
                // Use the scroll area's last metrics so a guessed strip width cannot
                // leave the forward arrow enabled after the strip has hit the end.
                // A sliced left stub is the *…* mark's job, not a lit chevron — that
                // would mis-signal when more tabs still sit fully off to the left.
                let left_enabled = overflows && offset > 0.5;
                let right_enabled = overflows && max > offset + 0.5;
                let mut slot = egui::Rect::NOTHING;
                let mut assigned = Vec::new();
                let mut hidden_now = 0;
                let mut active_off = false;
                let mut stub_left = 0.0_f32;
                let mut stub_right = 0.0_f32;
                // … jumps only when that stub is the active tab.
                let mut stub_jump_left = false;
                let mut stub_jump_right = false;
                // Fully off (no visible slice) — edge fade recovers it.
                let mut active_fully_left = false;
                let mut active_fully_right = false;
                let mut dragging_tab = false;
                let mut strip_vel_x = 0.0_f32;
                // Chrome-style pull-down on the left, then a small gap before the tabs.
                let (switch_resp, switch_rect) = {
                    let (resp, rect) = switch_tabs_button(ui, switcher_w, tab_height);
                    note_switcher_anchor(ui, resp.interact_rect);
                    if resp.clicked() {
                        self.toggle_switcher(ui.ctx());
                    }
                    (resp, rect)
                };
                ui.add_space(theme::space::XS as f32);
                // Strip only as wide as the tabs (or the scroll viewport when overflowing),
                // so + sits next to the last tab like Chrome.
                let (region_rect, _) =
                    ui.allocate_exact_size(vec2(avail, tab_height), Sense::hover());
                let mut region = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("tab_strip_region")
                        .max_rect(region_rect)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                region.set_clip_rect(region.clip_rect().intersect(region_rect));
                region.spacing_mut().item_spacing.x = spacing_x;
                // Right arrow first so a click can page in the same frame.
                // Accessible name stays "Scroll tabs …"; the end tip is hover-only.
                let right = overflows.then(|| {
                    widgets::icon_button_enabled_tips(
                        &mut region,
                        right_enabled,
                        Icon::ChevronRight,
                        tr("tab.scroll_right"),
                        tr("tab.scroll_at_end"),
                    )
                });
                region.allocate_ui_with_layout(
                    vec2(region.available_width(), tab_height),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = spacing_x;
                        let left = overflows.then(|| {
                            widgets::icon_button_enabled_tips(
                                ui,
                                left_enabled,
                                Icon::ChevronLeft,
                                tr("tab.scroll_left"),
                                tr("tab.scroll_at_start"),
                            )
                        });
                        let direction = if left.as_ref().is_some_and(|r| r.clicked()) {
                            -1.0
                        } else if right.as_ref().is_some_and(|r| r.clicked()) {
                            1.0
                        } else if pending_page != 0.0 {
                            pending_page
                        } else {
                            0.0
                        };
                        let strip_width = ui.available_width().max(1.0);
                        let (strip_slot, _) =
                            ui.allocate_exact_size(vec2(strip_width, tab_height), Sense::hover());
                        slot = strip_slot;
                        let mut strip = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt("tab_strip")
                                .max_rect(strip_slot)
                                .layout(Layout::top_down(Align::Min)),
                        );
                        strip.set_clip_rect(strip.clip_rect().intersect(strip_slot));
                        let laid = tabs::layout_strip(
                            &preferred,
                            strip_width,
                            tabs::TAB_GAP,
                            &mins,
                            Some(self.active),
                        );
                        let scrolls = laid.scrolls;
                        assigned = laid.widths;
                        let content_w = tabs::strip_content_width(&assigned, tabs::TAB_GAP);
                        // Page against this frame's strip width. A stale wider
                        // `width` makes max_off collapse so "scroll left" no-ops.
                        let page = strip_width;
                        // Prefer current strip geometry. A stored egui `max` from a
                        // previous overflow stays > 0 after tabs close or the strip
                        // widens and would keep arrow paging past the real end.
                        let scroll_max = if scrolls {
                            (content_w - strip_width).max(0.0)
                        } else {
                            0.0
                        };
                        let snap_id = egui::Id::unique("tab_strip_snap");
                        let anim_id = egui::Id::unique("tab_strip_anim_target");
                        let pending_snap = ui.data_mut(|d| d.remove_temp::<f32>(snap_id));
                        let gesturing = ui.input(|i| {
                            i.smooth_scroll_delta().length_sq() > 0.5
                                || i.pointer.is_decidedly_dragging()
                        });
                        let revealing = self.shown_active != Some(self.active) && scrolls;
                        let mut force_offset: Option<f32> = None;
                        if !scrolls && offset > 0.5 {
                            // Overflow ended (tabs closed / strip widened): snap
                            // back so a stale offset cannot leave the strip shifted.
                            clear_scroll_target(ui, anim_id);
                            ui.data_mut(|d| d.remove_temp::<f32>(snap_id));
                            force_offset = Some(0.0);
                        } else if direction != 0.0 {
                            // Land on a whole tab. A fractional page leaves the current
                            // tab cut off against the arrow, so its close control vanishes.
                            // The user took the scroll position; stop reveal from
                            // pulling the active tab back over the page on the next frame.
                            self.shown_active = Some(self.active);
                            // The chevron stays dimmed at offset 0; the *…* stub is what
                            // pages left then. Seed from one tab width so that click moves.
                            let from = if direction < 0.0 && offset <= 0.5 && pending_page < 0.0 {
                                assigned
                                    .first()
                                    .copied()
                                    .unwrap_or(page * 0.5)
                                    .min(scroll_max)
                                    .max(offset)
                            } else {
                                offset
                            };
                            let target = tabs::page_scroll_offset(
                                &assigned,
                                tabs::TAB_GAP,
                                page,
                                from,
                                direction,
                            );
                            clear_scroll_target(ui, anim_id);
                            ui.data_mut(|d| {
                                d.remove_temp::<f32>(snap_id);
                                d.insert_temp(anim_id, target);
                            });
                            force_offset = Some(target);
                        } else if revealing {
                            // Switching to a tab must keep a tab flush with the left
                            // arrow — right-aligning leaves a blank stub there.
                            // Prefer the larger of layout max and last egui max so a
                            // switcher reflow / content remainder cannot leave a gap
                            // that keeps *Scroll tabs right* lit after reveal.
                            let target = if self.active + 1 == n_tabs && scroll_max > 0.5 {
                                scroll_max.max(max)
                            } else {
                                tabs::reveal_scroll_offset(
                                    &assigned,
                                    tabs::TAB_GAP,
                                    strip_width,
                                    offset,
                                    self.active,
                                )
                            };
                            if (target - offset).abs() > 0.5 {
                                ui.data_mut(|d| {
                                    d.remove_temp::<f32>(snap_id);
                                    d.insert_temp(anim_id, target);
                                });
                                force_offset = Some(target);
                                ui.ctx().request_repaint();
                            } else if self.active + 1 == n_tabs && max > offset + 0.5 {
                                // Layout target reached but egui still has room.
                                ui.data_mut(|d| {
                                    d.remove_temp::<f32>(snap_id);
                                    d.insert_temp(anim_id, max);
                                });
                                force_offset = Some(max);
                                ui.ctx().request_repaint();
                            } else {
                                clear_scroll_target(ui, anim_id);
                                self.shown_active = Some(self.active);
                            }
                        } else if !gesturing
                            && pending_snap.is_some_and(|target| (target - offset).abs() > 0.5)
                        {
                            // Settle snap from the previous frame: apply as force_offset
                            // before painting so the strip is not drawn sliced.
                            let target = pending_snap.unwrap_or(offset);
                            ui.data_mut(|d| d.insert_temp(anim_id, target));
                            force_offset = Some(target);
                        } else if scrolls && offset > scroll_max + 0.5 {
                            clear_scroll_target(ui, anim_id);
                            force_offset = Some(scroll_max);
                        }
                        // Programmatic jumps must not fight egui kinetic rubber-band:
                        // a resize can raise scroll_max above last frame's max_offset,
                        // and the spring then pulls the offset back every frame.
                        if force_offset.is_some() {
                            strip.spacing_mut().scroll.kinetic.rubber_band = false;
                            strip.spacing_mut().scroll.kinetic.decay_time = 0.0;
                        }
                        // Keep animation off so edge auto-scroll during a tab drag
                        // (`scroll_with_delta`) stays frame-accurate. Programmatic
                        // page/snap/reveal use `horizontal_scroll_offset`, which is
                        // already applied instantly by egui.
                        let mut area = egui::ScrollArea::horizontal()
                            .id_salt("tabs")
                            .max_height(tab_height)
                            .animated(false)
                            .auto_shrink([false, true])
                            .scroll_source(egui::scroll_area::ScrollSource {
                                scroll_bar: false,
                                drag: egui::scroll_area::DragScroll::Never,
                                // The wheel and trackpad follow the finger. A settled
                                // offset snaps to a tab boundary below.
                                mouse_wheel: true,
                            })
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            );
                        if let Some(target) = force_offset {
                            area = area.horizontal_scroll_offset(target);
                        }
                        let output = area.show(&mut strip, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let mut rects = Vec::with_capacity(n_tabs);
                                let mut dragging: Option<usize> = None;
                                for (i, face) in faces.iter().enumerate() {
                                    let active = i == self.active && !self.showing_start;
                                    let t = &self.tabs[i];
                                    let font = if active {
                                        theme::semibold(theme::size::dense())
                                    } else {
                                        FontId::proportional(theme::size::dense())
                                    };
                                    let w = assigned[i];
                                    let (rect, _) =
                                        ui.allocate_exact_size(vec2(w, tab_height), Sense::hover());
                                    let visible_w = rect.intersect(slot).width();
                                    // A barely-on-screen stub must not expose × to the
                                    // pointer. Keyboard focus on the tab still keeps
                                    // close in the tab order so reveal-by-focus works.
                                    let tab_id = egui::Id::unique(("tab", face.id));
                                    let close_id = egui::Id::unique(("tab_close", face.id));
                                    let tab_focused = ui
                                        .ctx()
                                        .memory(|m| m.has_focus(tab_id) || m.has_focus(close_id));
                                    let close_vis = visible_w >= TAB_CLOSE_MIN_VISIBLE
                                        && visible_w >= w * 0.6 - 0.5;
                                    let close_ok = close_vis || tab_focused;
                                    let close_rect = egui::Rect::from_center_size(
                                        egui::pos2(
                                            rect.right() - 5.0 - close_w / 2.0,
                                            rect.center().y,
                                        ),
                                        egui::Vec2::splat(close_w),
                                    );
                                    let tab_target = if close_ok {
                                        egui::Rect::from_min_max(
                                            rect.min,
                                            egui::pos2(close_rect.left(), rect.bottom()),
                                        )
                                    } else {
                                        rect
                                    };
                                    // Clickable hits stay inside the strip and clear of edge
                                    // … chrome. Off-band tabs keep their layout rect for a11y
                                    // lists only (not clickable, so they cannot cover arrows).
                                    let edge_pad = if overflows {
                                        TAB_EDGE_STUB_MAX.min(slot.width() * 0.25)
                                    } else {
                                        0.0
                                    };
                                    let hit_slot = egui::Rect::from_min_max(
                                        egui::pos2(slot.left() + edge_pad, slot.top()),
                                        egui::pos2(slot.right() - edge_pad, slot.bottom()),
                                    );
                                    let tab_hit = tab_target.intersect(hit_slot);
                                    let resp = if tab_hit.width() > 1.0 {
                                        ui.interact(tab_hit, tab_id, Sense::click_and_drag())
                                    } else {
                                        ui.interact(rect, tab_id, Sense::focusable_noninteractive())
                                    };
                                    // Visible label is the filename; a11y keeps path / pin /
                                    // unsaved / status (same as Open tabs).
                                    resp.widget_info(|| {
                                        egui::WidgetInfo::selected(
                                            egui::Role::Button,
                                            true,
                                            active,
                                            &face.accessible,
                                        )
                                    });
                                    rects.push(rect);
                                    if active {
                                        // Cue *Open tabs* when the current comparison
                                        // has left the strip entirely.
                                        if rect.right() <= slot.left() + 0.5
                                            || rect.left() >= slot.right() - 0.5
                                        {
                                            active_off = true;
                                        }
                                    }
                                    if resp.dragged() {
                                        dragging = Some(i);
                                        dragging_tab = true;
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                                    }
                                    let close_hit = close_rect.intersect(hit_slot);
                                    let close_resp =
                                        if close_ok && !face.pinned && close_hit.width() > 0.5 {
                                            ui.interact(close_hit, close_id, Sense::click())
                                        } else if close_hit.width() > 0.5 {
                                            ui.interact(
                                                close_hit,
                                                close_id,
                                                Sense::focusable_noninteractive(),
                                            )
                                        } else {
                                            ui.interact(
                                                egui::Rect::NOTHING,
                                                close_id,
                                                Sense::focusable_noninteractive(),
                                            )
                                        };
                                    close_resp.widget_info(|| tab_end_info(face));
                                    let painter = ui.painter();
                                    let hovered = resp.hovered() || close_resp.hovered();
                                    let pointed =
                                        hovered || resp.has_focus() || close_resp.has_focus();
                                    let (want_close, show_dirty) =
                                        tab_end_slot(active, face.modified, pointed, false);
                                    // A pinned tab's pin takes the close control's place.
                                    let closable = want_close && close_ok && !face.pinned;
                                    let show_close = closable || face.pinned;
                                    // Layout widths always include close chrome so slots do not
                                    // reflow. When × is hidden and there is no dirty dot, that
                                    // empty end is given back to the label (left-aligned: only
                                    // the right end gains glyphs).
                                    let text_budget = if show_close || show_dirty {
                                        (assigned[i] - chrome).max(1.0)
                                    } else {
                                        (assigned[i] - chrome + close_w).max(1.0)
                                    };
                                    let label = fit_tab_text(ui, &face.name, &font, text_budget);
                                    let galley = egui::WidgetText::from(
                                        egui::RichText::new(label).font(font.clone()),
                                    )
                                    .into_galley(
                                        ui,
                                        Some(egui::TextWrapMode::Truncate),
                                        text_budget,
                                        egui::TextStyle::Body,
                                    );
                                    let attached = active && !resp.dragged();
                                    let card = if attached {
                                        egui::Rect::from_min_max(
                                            egui::pos2(rect.left(), rect.top() + 3.0),
                                            rect.max,
                                        )
                                    } else {
                                        rect.shrink2(vec2(0.0, 3.0))
                                    };
                                    if attached {
                                        let visible = rect.intersect(slot);
                                        if visible.width() > 1.0 {
                                            active_span = Some(visible);
                                        }
                                    }
                                    paint_tab_surface(
                                        painter,
                                        card,
                                        &p,
                                        TabSurface {
                                            document: true,
                                            active,
                                            hovered,
                                            keyed: false,
                                            dragged: resp.dragged(),
                                            attached,
                                        },
                                    );
                                    let emphasized = active || hovered || close_resp.has_focus();
                                    crate::ui::icons::paint(
                                        painter,
                                        egui::Rect::from_center_size(
                                            egui::pos2(
                                                rect.left() + 6.0 + icon_w / 2.0,
                                                rect.center().y,
                                            ),
                                            egui::Vec2::splat(icon_w),
                                        ),
                                        face.icon,
                                        if active {
                                            p.accent
                                        } else if emphasized {
                                            p.text
                                        } else {
                                            p.text_dim
                                        },
                                    );
                                    let text_x = rect.left() + 14.0 + icon_w;
                                    painter.galley(
                                        egui::pos2(text_x, rect.center().y - galley.size().y / 2.0),
                                        galley,
                                        if emphasized { p.text } else { p.text_dim },
                                    );
                                    if show_dirty {
                                        let dot_x = if show_close {
                                            close_rect.left() - 8.0
                                        } else {
                                            rect.right() - 14.0
                                        };
                                        painter.circle_filled(
                                            egui::pos2(dot_x, rect.center().y),
                                            3.5,
                                            p.accent,
                                        );
                                    }
                                    if closable && (close_resp.hovered() || close_resp.has_focus())
                                    {
                                        painter.circle_filled(
                                            close_rect.center(),
                                            close_w * 0.46,
                                            p.control_pressed,
                                        );
                                    }
                                    if face.pinned {
                                        paint_tab_pin(painter, close_rect, &p);
                                    } else if show_close {
                                        crate::ui::icons::paint(
                                            painter,
                                            egui::Rect::from_center_size(
                                                close_rect.center(),
                                                egui::Vec2::splat(theme::icon_px(11.0)),
                                            ),
                                            Icon::Close,
                                            if close_resp.hovered() {
                                                p.text
                                            } else {
                                                p.text_dim
                                            },
                                        );
                                    }
                                    widgets::focus_ring(ui, &resp, card, theme::radius::LG);
                                    if closable {
                                        widgets::focus_ring(
                                            ui,
                                            &close_resp,
                                            close_rect,
                                            theme::radius::LG,
                                        );
                                    }
                                    let close_resp = close_resp.on_hover_text(if face.pinned {
                                        tr("tab.pinned_tip").to_owned()
                                    } else {
                                        Cmd::CloseTab.tip()
                                    });
                                    if (closable && close_resp.clicked())
                                        || (resp.middle_clicked() && !face.pinned)
                                    {
                                        close = Some(i);
                                    } else if resp.clicked() {
                                        // May be cleared after edge …/fade handles the click.
                                        activate = Some(i);
                                    }
                                    let focused = resp.gained_focus() || close_resp.gained_focus();
                                    // Skip auto-reveal while a tab is being dragged so
                                    // edge auto-scroll can move the strip freely.
                                    // Active-tab reveal uses `reveal_scroll_offset` above
                                    // so the left edge stays flush with a tab.
                                    let drag_scroll =
                                        ui.input(|i| i.pointer.is_decidedly_dragging()) && !focused;
                                    if !drag_scroll && focused && !active {
                                        let delta = if rect.left() < slot.left() - 0.5
                                            || rect.left() > slot.right() - 0.5
                                        {
                                            slot.left() - rect.left()
                                        } else if rect.right() > slot.right() + 0.5
                                            && rect.width() <= slot.width() + 0.5
                                        {
                                            slot.right() - rect.right()
                                        } else {
                                            0.0
                                        };
                                        if delta != 0.0 {
                                            ui.scroll_with_delta(vec2(delta, 0.0));
                                        }
                                    }
                                    // `shown_active` is set when `reveal_scroll_offset`
                                    // reports the strip is already on the right stop.
                                    let resp = resp.on_hover_text(&face.tooltip);
                                    let closes = BulkCloses::of(&pins, i);
                                    resp.context_menu(|ui| {
                                        widgets::menu_setup(ui);
                                        let mut item =
                                            |ui: &mut egui::Ui,
                                             label: &str,
                                             enabled: bool,
                                             c: Cmd| {
                                                // Closing this tab is the menu's Close (⌘W) on the tab clicked.
                                                let keys = match c {
                                                    Cmd::CloseTabAt(_) => Cmd::CloseTab.shown_key(),
                                                    c => c.shown_key(),
                                                };
                                                if widgets::menu_item(ui, enabled, label, &keys)
                                                    .clicked()
                                                {
                                                    tab_cmd = Some(c);
                                                    ui.close();
                                                }
                                            };
                                        item(ui, tr("menu.close_tab"), true, Cmd::CloseTabAt(i));
                                        item(
                                            ui,
                                            tr("tab.close_others"),
                                            closes.others,
                                            Cmd::CloseOtherTabs(i),
                                        );
                                        item(
                                            ui,
                                            tr("tab.close_right"),
                                            closes.right,
                                            Cmd::CloseTabsToRight(i),
                                        );
                                        item(
                                            ui,
                                            tr("tab.close_all"),
                                            closes.all,
                                            Cmd::CloseAllTabs,
                                        );
                                        ui.separator();
                                        let pin = if face.pinned {
                                            tr("tab.unpin")
                                        } else {
                                            tr("tab.pin")
                                        };
                                        if ui.button(pin).clicked() {
                                            pin_toggle = Some(i);
                                            ui.close();
                                        }
                                        if recovery_on {
                                            ui.separator();
                                            let mut keep = !t.no_recovery;
                                            if widgets::checkbox(
                                                ui,
                                                &mut keep,
                                                tr("tab.keep_for_recovery"),
                                            )
                                            .on_hover_text(tr("tab.keep_for_recovery_tip"))
                                            .changed()
                                            {
                                                recovery_toggle = Some(i);
                                                ui.close();
                                            }
                                        }
                                        if !face.paths.is_empty() {
                                            ui.separator();
                                            if ui.button(tr("cmd.copy_path")).clicked() {
                                                ui.ctx().copy_text(face.paths.join("\n"));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                let drag_pos = ui
                                    .ctx()
                                    .pointer_interact_pos()
                                    .filter(|pos| slot.y_range().contains(pos.y));
                                if let (Some(from), Some(pos)) = (dragging, drag_pos) {
                                    let x = pos.x.clamp(slot.left(), slot.right());
                                    let edge = 28.0;
                                    let left = (1.0 - (x - slot.left()) / edge).max(0.0);
                                    let right = (1.0 - (slot.right() - x) / edge).max(0.0);
                                    let step = 720.0 * ui.input(|i| i.stable_dt.min(0.05));
                                    let delta = ((right - left) * step)
                                        .clamp(-offset, (scroll_max - offset).max(0.0));
                                    if delta.abs() > 0.01 {
                                        ui.scroll_with_delta(vec2(-delta, 0.0));
                                    }
                                    // Move only once the pointer passes the middle of the neighbor, so tabs of
                                    // different widths don't swap back and forth.
                                    let to = (0..n_tabs).find(|&j| {
                                        let r = rects[j];
                                        (j > from && x > r.center().x && x <= r.right() + 2.0)
                                            || (j < from && x < r.center().x && x >= r.left() - 2.0)
                                    });
                                    let to = to.or_else(|| {
                                        if x > rects[n_tabs - 1].right() {
                                            Some(n_tabs - 1)
                                        } else if x < rects[0].left() {
                                            Some(0)
                                        } else {
                                            None
                                        }
                                    });
                                    if let Some(to) = to.filter(|&to| to != from) {
                                        drag_move = Some((from, to));
                                    }
                                }
                                // Count only tabs fully outside the strip — a
                                // partial slice is still on screen.
                                hidden_now = rects
                                    .iter()
                                    .filter(|rect| {
                                        rect.right() <= slot.left() + 0.5
                                            || rect.left() >= slot.right() - 0.5
                                    })
                                    .count();
                                for (i, rect) in rects.iter().enumerate() {
                                    let overlaps = rect.right() > slot.left() + 0.5
                                        && rect.left() < slot.right() - 0.5;
                                    if overlaps && rect.left() < slot.left() - 0.5 {
                                        let visible =
                                            (rect.right().min(slot.right()) - slot.left()).max(0.0);
                                        if visible > stub_left {
                                            stub_left = visible;
                                            stub_jump_left =
                                                i == self.active && !self.showing_start;
                                        }
                                    }
                                    if overlaps && rect.right() > slot.right() + 0.5 {
                                        let visible =
                                            (slot.right() - rect.left().max(slot.left())).max(0.0);
                                        if visible > stub_right {
                                            stub_right = visible;
                                            stub_jump_right =
                                                i == self.active && !self.showing_start;
                                        }
                                    }
                                    if rect.right() <= slot.left() + 0.5
                                        && i == self.active
                                        && !self.showing_start
                                    {
                                        active_fully_left = true;
                                    }
                                    if rect.left() >= slot.right() - 0.5
                                        && i == self.active
                                        && !self.showing_start
                                    {
                                        active_fully_right = true;
                                    }
                                }
                            });
                        });
                        let mut metrics = (
                            output.state.clamped_offset().x,
                            output.inner_rect.width(),
                            (output.content_size.x - output.inner_rect.width()).max(0.0),
                        );
                        // A fractional egui remainder past the last fully visible tab
                        // would keep *Scroll tabs right* lit with nowhere useful to go.
                        // Only at the true content end — not mid-page while animating.
                        if stub_right < 0.5
                            && !active_fully_right
                            && !stub_jump_right
                            && metrics.2 > metrics.0 + 0.5
                            && metrics.0 >= scroll_max - 1.0
                        {
                            metrics.2 = metrics.0;
                        }
                        // The wheel follows the finger. Snap only after several quiet
                        // frames so two-finger scrolling is not yanked to a tab edge
                        // between trackpad pulses (that fought the gesture and jittered).
                        let scroll_busy = direction != 0.0
                            || ui.input(|i| {
                                i.smooth_scroll_delta().length_sq() > 0.5
                                    || i.pointer.is_decidedly_dragging()
                            })
                            || output.state.velocity().x.abs() >= 8.0;
                        let quiet_id = egui::Id::unique("tab_strip_scroll_quiet");
                        let quiet_frames: u8 = if scroll_busy {
                            ui.data_mut(|d| d.insert_temp(quiet_id, 0_u8));
                            0
                        } else {
                            ui.data_mut(|d| {
                                let n = d.get_temp::<u8>(quiet_id).unwrap_or(0).saturating_add(1);
                                d.insert_temp(quiet_id, n);
                                n
                            })
                        };
                        let settled = quiet_frames >= 4;
                        if settled && scrolls {
                            let revealing = self.shown_active != Some(self.active);
                            let last = self.active + 1 == n_tabs;
                            let near_end = metrics.2 > 0.5 && metrics.0 >= metrics.2 - 1.0;
                            let target = if last && (revealing || near_end) {
                                // Hold the true content end. A left-flush snap here
                                // would re-open a gap and light the forward arrow.
                                metrics.2
                            } else {
                                tabs::snap_scroll_offset(&assigned, tabs::TAB_GAP, page, metrics.0)
                            };
                            if (target - metrics.0).abs() > 0.5 {
                                // Hand off to next frame's force_offset (pending_snap)
                                // so the strip paints on a boundary.
                                ui.data_mut(|d| d.insert_temp(snap_id, target));
                                ui.ctx().request_repaint();
                            } else if revealing {
                                self.shown_active = Some(self.active);
                            }
                        }
                        if (metrics.0 - offset).abs() > 0.5 || (metrics.2 - max).abs() > 0.5 {
                            ui.ctx().request_repaint();
                        }
                        strip_vel_x = output.state.velocity().x;
                        ui.data_mut(|d| d.insert_temp(state_id, metrics));
                    },
                );
                // Thin stubs get "…". Jump only when that stub is the active tab;
                // a neighbor stub pages. When the active tab is fully off, a fade
                // jump recovers it — including beside a neighbor stub (… keeps
                // paging; the fade hit skips the … chip).
                // Hide while the strip is scrolling, coasting, or a tab is dragged
                // so the marks do not flicker. A plain click must still hit them —
                // do not treat pointer-down as a gesture here.
                let edge_quiet = !dragging_tab
                    && strip_vel_x.abs() < 8.0
                    && ui.input(|i| i.smooth_scroll_delta().length_sq() <= 0.5);
                let show_left = edge_quiet && stub_left > 0.5 && stub_left < TAB_EDGE_STUB_MAX;
                let show_right = edge_quiet && stub_right > 0.5 && stub_right < TAB_EDGE_STUB_MAX;
                let left_chip = show_left
                    .then(|| tab_edge_ellipsis_chip(ui, slot, stub_left, true))
                    .flatten();
                let right_chip = show_right
                    .then(|| tab_edge_ellipsis_chip(ui, slot, stub_right, false))
                    .flatten();
                // Fade before … so the chip paints on top; fade hits exclude the chip.
                if edge_quiet
                    && active_fully_left
                    && !stub_jump_left
                    && paint_tab_active_off_fade(
                        ui,
                        slot,
                        true,
                        tr("tab.jump_active_left"),
                        left_chip,
                    )
                {
                    self.invalidate_tab_reveal();
                    ui.ctx().request_repaint();
                }
                if show_left
                    && paint_tab_edge_ellipsis(
                        ui,
                        slot,
                        stub_left,
                        true,
                        stub_jump_left,
                        tr("tab.jump_active"),
                        tr("tab.scroll_left"),
                    )
                {
                    if stub_jump_left {
                        self.invalidate_tab_reveal();
                    } else {
                        ui.data_mut(|d| d.insert_temp(page_id, -1.0_f32));
                    }
                    ui.ctx().request_repaint();
                }
                if edge_quiet
                    && active_fully_right
                    && !stub_jump_right
                    && paint_tab_active_off_fade(
                        ui,
                        slot,
                        false,
                        tr("tab.jump_active_right"),
                        right_chip,
                    )
                {
                    self.invalidate_tab_reveal();
                    ui.ctx().request_repaint();
                }
                if show_right
                    && paint_tab_edge_ellipsis(
                        ui,
                        slot,
                        stub_right,
                        false,
                        stub_jump_right,
                        tr("tab.jump_active"),
                        tr("tab.scroll_right"),
                    )
                {
                    if stub_jump_right {
                        self.invalidate_tab_reveal();
                    } else {
                        ui.data_mut(|d| d.insert_temp(page_id, 1.0_f32));
                    }
                    ui.ctx().request_repaint();
                }
                // Edge marks sit above clipped tabs; drop a same-frame activate.
                if take_tab_edge_click(ui) {
                    activate = None;
                }
                // + immediately after the last tab (Chrome new-tab).
                if widgets::icon_button(ui, Icon::Plus, tr("tab.home")).clicked() {
                    show_home = true;
                }
                // Remaining room, then vertical-layout at the far right.
                let rest = (ui.available_width() - icon_btn - spacing_x).max(0.0);
                if rest > 0.5 {
                    ui.allocate_exact_size(vec2(rest, tab_height), Sense::hover());
                }
                if widgets::icon_button(ui, Icon::TabsVertical, tr("tab.layout_vertical")).clicked()
                {
                    self.edit_tab_presentation(|cfg| cfg.tab_layout = TabLayoutMode::Vertical);
                }
                paint_switch_tabs_chip(ui, switch_rect, &switch_resp, hidden_now, active_off);
                ui.data_mut(|d| d.insert_temp(hidden_id, hidden_now));
            },
        );
        // The accent line is the current tab's bottom edge and meets the hairline
        // at the tab's sides, with no gap between them.
        let y = row.response.rect.bottom() - 0.5;
        let hair = Stroke::new(1.0, p.border);
        let painter = ui.ctx().layer_painter(ui.layer_id());
        let x0 = row.response.rect.left() - 8.0;
        let x1 = row.response.rect.right() + 8.0;
        if let Some(active) = active_span {
            if active.left() > x0 + 0.5 {
                painter.hline(x0..=active.left(), y, hair);
            }
            painter.hline(
                active.left()..=active.right(),
                y,
                Stroke::new(2.0, p.accent),
            );
            if x1 > active.right() + 0.5 {
                painter.hline(active.right()..=x1, y, hair);
            }
        } else {
            painter.hline(x0..=x1, y, hair);
        }
        let ctx = ui.ctx().clone();
        self.apply_tab_outcome(
            &ctx,
            TabOutcome {
                close,
                activate,
                show_home,
                tab_cmd,
                recovery_toggle,
                pin_toggle,
                drag_move,
            },
        );
    }

    /// "File 8 / 42 · Difference 3 / 12" for a tab opened from a folder compare.
    fn file_nav_label(&self, tab: &Tab) -> Option<String> {
        let origin = tab.origin.as_ref()?;
        let Content::Folder(f) = self
            .tabs
            .iter()
            .find(|t| t.id == origin.folder)?
            .content
            .view()
        else {
            return None;
        };
        let mut label = f.file_label(&self.cfg, &origin.rel);
        let position = match tab.content.view() {
            Content::Text(v) => Some(v.diff_position()),
            _ => None,
        };
        if let Some((pos, total)) = position {
            let n = pos.map_or("–".to_string(), |p| (p + 1).to_string());
            label.push_str(" · ");
            label.push_str(&trf(
                "nav.diff_of",
                &[("n", n), ("total", total.to_string())],
            ));
        }
        Some(label)
    }

    /// Status line. Returns whether to leave focus mode, and whether to open the tab switcher.
    fn status_bar(&self, ui: &mut egui::Ui) -> (bool, bool) {
        let p = pal(ui);
        let mut leave_focus = false;
        let mut open_switch = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let on_start = self.tabs.is_empty() || self.showing_start;
            let s = if on_start {
                tr("app.ready").to_string()
            } else {
                self.tabs
                    .get(self.active)
                    .map(|t| match self.file_nav_label(t) {
                        Some(nav) => format!("{nav}  |  {}", t.content.status_bar_line()),
                        None => t.content.status_bar_line(),
                    })
                    .unwrap_or_else(|| tr("app.ready").to_string())
            };
            let outcome = if on_start {
                None
            } else {
                self.tabs.get(self.active).and_then(|t| t.content.outcome())
            };
            let color = outcome.map_or(p.border_strong, |o| o.color(&p));
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, color);
            if outcome == Some(Outcome::Busy) && ui.style().animation_time > 0.0 {
                // Pulsing ring while a comparison or page load is running.
                let t = (ui.input(|i| i.time) % 1.2) as f32 / 1.2;
                ui.painter().circle_stroke(
                    dot.center(),
                    3.5 + 4.0 * t,
                    Stroke::new(1.5_f32, color.gamma_multiply(1.0 - t)),
                );
                ui.ctx().request_repaint();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let lang = i18n::languages()
                    .iter()
                    .find(|l| l.code == i18n::current_language())
                    .map(|l| l.name.as_str())
                    .unwrap_or_default();
                ui.label(
                    egui::RichText::new(lang)
                        .size(theme::size::small())
                        .color(p.text_dim),
                );
                let (r, _) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
                crate::ui::icons::paint(ui.painter(), r, Icon::Globe, p.text_dim);
                // Focus mode hides the tab bar, so the way out and the tab switcher live here.
                if self.focus_diff {
                    let tip = widgets::with_key(tr("tab.switcher_tip"), Cmd::SwitchTabs.key());
                    let button = widgets::icon_button(ui, Icon::ChevronDown, &tip);
                    note_switcher_anchor(ui, button.interact_rect);
                    if button.clicked() {
                        open_switch = true;
                    }
                    let tip = widgets::with_key(tr("cmd.focus_diff_tip"), Cmd::FocusDiff.key());
                    if widgets::icon_button(ui, Icon::Fold, &tip).clicked() {
                        leave_focus = true;
                    }
                }
                // The text gets the room that is left: what does not fit ends in an ellipsis,
                // with the whole of it in the tooltip, and never runs over the language.
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.shrink_clip_rect(ui.max_rect().expand2(vec2(0.0, 4.0)));
                    for (k, part) in s.split("  |  ").enumerate() {
                        if k > 0 {
                            ui.label(
                                egui::RichText::new("•")
                                    .color(p.border_strong)
                                    .size(theme::size::caption()),
                            );
                        }
                        let text = egui::RichText::new(part)
                            .size(theme::size::small())
                            .color(if k == 0 { p.text } else { p.text_dim });
                        // Read out when it changes: the difference selected, the conflicts left,
                        // a comparison's progress.
                        let shown = ui.add(egui::Label::new(text).truncate());
                        widgets::announce(ui, &shown, false);
                    }
                });
            });
        });
        (leave_focus, open_switch)
    }

    fn start_page(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        let mut open: Option<Option<String>> = None;
        let mut submit = false;
        let mut sample = false;
        let mut conflict = false;
        let mut compare: Option<Vec<String>> = None;
        let mut edit: Option<Vec<String>> = None;
        let mut remove: Option<Vec<String>> = None;
        let mut rename: Option<Vec<String>> = None;
        let mut rename_done: Option<Option<String>> = None;
        let mut pin: Option<(Vec<String>, bool)> = None;
        let mut clear_recent = false;
        // Fill the panel width so the scrollbar sits on the window edge, not beside the
        // centered column (ScrollArea would otherwise shrink to the column + side spacer).
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                // As wide as the row of tasks below the form, which a wide font such as DejaVu
                // Sans makes longer than the form in some languages.
                const TASK_GAP: f32 = 6.0;
                let tasks: f32 = [
                    "start.task_clipboard",
                    "start.task_conflict",
                    "start.task_revisions",
                    "start.task_remote",
                    "start.task_sample",
                    "start.task_baselines",
                ]
                .into_iter()
                .map(|key| widgets::ghost_icon_button_width(ui, tr(key)) + TASK_GAP)
                .sum();
                let w = tasks
                    .ceil()
                    .max(760.0)
                    .min(ui.available_width() - 48.0)
                    .max(320.0);
                ui.horizontal(|ui| {
                    ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.add_space(28.0);
                        ui.horizontal(|ui| {
                            widgets::logo(ui, 48.0);
                            ui.add_space(f32::from(theme::space::MD));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    egui::RichText::new("OxideMerge")
                                        .font(theme::semibold(theme::size::display())),
                                );
                                ui.label(
                                    egui::RichText::new(tr("about.slogan"))
                                        .size(theme::size::subtitle())
                                        .color(p.text_dim),
                                );
                            });
                        });
                        ui.add_space(f32::from(theme::space::LG));

                        // Form first; secondary actions next so a long Recent list cannot bury them.
                        let (launch, more) = self.start_launcher(ui, w);
                        if launch {
                            submit = true;
                        }
                        if more {
                            open = Some(None);
                        }

                        ui.add_space(f32::from(theme::space::CONTROL));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(TASK_GAP, TASK_GAP);
                            // Everyday local shortcuts first, then remote, sample, release tools.
                            if widgets::ghost_icon_button(
                                ui,
                                Icon::Text,
                                tr("start.task_clipboard"),
                            )
                            .on_hover_text(tr("menu.compare_clipboard"))
                            .clicked()
                            {
                                self.start_clipboard_read();
                            }
                            if widgets::ghost_icon_button(
                                ui,
                                Icon::Warning,
                                tr("start.task_conflict"),
                            )
                            .on_hover_text(tr("start.conflict_desc"))
                            .clicked()
                            {
                                conflict = true;
                            }
                            if widgets::ghost_icon_button(
                                ui,
                                Icon::Compare,
                                tr("start.task_revisions"),
                            )
                            .on_hover_text(tr("hint.compare_revisions"))
                            .clicked()
                            {
                                // The current folder when it is in a working copy; not `/`, as
                                // when started from a desktop.
                                let here = std::env::current_dir()
                                    .ok()
                                    .filter(|d| vcs::Vcs::detect(d).is_some())
                                    .map(|d| d.display().to_string())
                                    .unwrap_or_default();
                                self.revisions_dlg =
                                    Some(super::revisions_dialog::RevisionsDialog::new(here));
                            }
                            if widgets::ghost_icon_button(ui, Icon::Globe, tr("start.task_remote"))
                                .on_hover_text(tr("menu.open_remote").trim_end_matches(['.', '…']))
                                .clicked()
                            {
                                self.start_remote_connect(RemoteTarget::Open(0));
                            }
                            if widgets::ghost_icon_button(ui, Icon::Bolt, tr("start.task_sample"))
                                .on_hover_text(tr("start.task_sample_tip"))
                                .clicked()
                            {
                                sample = true;
                            }
                            let baselines_open = self.baseline_start.open;
                            if widgets::ghost_icon_button(
                                ui,
                                Icon::Clock,
                                tr("start.task_baselines"),
                            )
                            .on_hover_text(tr("start.baselines_desc"))
                            .clicked()
                            {
                                self.baseline_start.open = !baselines_open;
                            }
                        });
                        let mut captured = None;
                        if self.baseline_start.open {
                            ui.add_space(f32::from(theme::space::SM));
                            widgets::card(ui)
                                .inner_margin(Margin::symmetric(
                                    theme::space::CONTROL,
                                    theme::space::SM,
                                ))
                                .show(ui, |ui| {
                                    ui.set_width(w - 22.0);
                                    ui.label(
                                        egui::RichText::new(tr("start.baselines_desc"))
                                            .size(theme::size::small())
                                            .color(p.text_dim),
                                    );
                                    captured = self.baseline_start.ui(
                                        Some(ui),
                                        &[],
                                        &self.cfg.comparison_options(),
                                        &self.cfg.filter,
                                    );
                                });
                        } else {
                            // Keep background export/poll work when the panel is collapsed.
                            let _ = self.baseline_start.ui(
                                None,
                                &[],
                                &self.cfg.comparison_options(),
                                &self.cfg.filter,
                            );
                        }
                        if let Some(comparison) = captured {
                            self.open_captured(comparison);
                        }

                        if !self.cfg.recent_compares.is_empty() {
                            ui.add_space(f32::from(theme::space::XL));
                            let unpinned = self
                                .cfg
                                .recent_compares
                                .iter()
                                .any(|x| !self.cfg.is_pinned(x));
                            ui.horizontal(|ui| {
                                ui.set_width(w);
                                widgets::caption(ui, tr("label.recent"));
                                // Clearing keeps the pinned ones, so it shows only with others.
                                if unpinned {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let full = tr("menu.clear_recent");
                                        // As compact as the buttons of the form above.
                                        if widgets::bar_button_named(
                                            ui,
                                            tr("start.recent_clear"),
                                            full,
                                        )
                                        .on_hover_text(full)
                                        .clicked()
                                        {
                                            clear_recent = true;
                                        }
                                    });
                                }
                            });
                            let card_w = (w - 12.0) / 2.0;
                            // Every pinned one, then the newest others; keep the list short so the
                            // page stays scannable (pinned always stay visible).
                            let pins = self.cfg.pinned_compares.len();
                            let listed: Vec<Vec<String>> = self
                                .cfg
                                .recent_compares_listed()
                                .into_iter()
                                .take(pins.max(6))
                                .cloned()
                                .collect();
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
                                for paths in &listed {
                                    if let Some(r) =
                                        self.recent_rename.as_mut().filter(|r| &r.paths == paths)
                                    {
                                        if let Some(done) = rename_field(ui, card_w, r) {
                                            rename_done = Some(done);
                                        }
                                        continue;
                                    }
                                    let pinned = self.cfg.is_pinned(paths);
                                    let (resp, used) = recent_card(
                                        ui,
                                        card_w,
                                        paths,
                                        self.cfg.recent_name(paths),
                                        pinned,
                                    );
                                    if used.open {
                                        compare = Some(paths.clone());
                                    }
                                    if used.pin {
                                        pin = Some((paths.clone(), !pinned));
                                    }
                                    resp.context_menu(|ui| {
                                        widgets::menu_setup(ui);
                                        if ui.button(tr("btn.compare")).clicked() {
                                            compare = Some(paths.clone());
                                            ui.close();
                                        }
                                        if ui.button(tr("start.recent_edit")).clicked() {
                                            edit = Some(paths.clone());
                                            ui.close();
                                        }
                                        if ui.button(tr("start.recent_rename")).clicked() {
                                            rename = Some(paths.clone());
                                            ui.close();
                                        }
                                        let label = if pinned {
                                            tr("start.recent_unpin")
                                        } else {
                                            tr("start.recent_pin")
                                        };
                                        if ui.button(label).clicked() {
                                            pin = Some((paths.clone(), !pinned));
                                            ui.close();
                                        }
                                        ui.separator();
                                        if ui.button(tr("start.recent_remove")).clicked() {
                                            remove = Some(paths.clone());
                                            ui.close();
                                        }
                                    });
                                }
                            });
                        }
                        ui.add_space(24.0);
                    });
                });
            });
        if let Some(left) = open {
            let mut d = self.new_open_dialog(left);
            d.paths = self.start_paths.clone();
            d.three_way = self.start_three_way;
            self.open_dlg = Some(d);
        }
        if sample {
            self.open_sample();
        }
        if submit {
            self.submit_start();
        }
        if conflict {
            self.run(Cmd::OpenConflict, &ui.ctx().clone());
        }
        if let Some(paths) = compare {
            self.open_recent(paths);
        }
        if let Some(paths) = edit {
            match crate::core::revisions::Request::from_recent(&paths) {
                Some(req) => {
                    self.revisions_dlg =
                        Some(super::revisions_dialog::RevisionsDialog::from_request(&req));
                }
                None => self.open_dlg = Some(self.recent_open_dialog(paths)),
            }
        }
        if let Some(paths) = remove {
            self.cfg.remove_recent_compare(&paths);
        }
        if let Some((paths, on)) = pin {
            self.cfg.set_pinned(&paths, on);
        }
        // A name finished is given before another is started.
        if let Some(done) = rename_done {
            if let (Some(r), Some(name)) = (self.recent_rename.take(), done) {
                self.cfg.set_recent_name(&r.paths, &name);
            }
        }
        if let Some(paths) = rename {
            let name = self.cfg.recent_name(&paths).unwrap_or_default().to_owned();
            self.recent_rename = Some(RecentRename {
                paths,
                name,
                focused: false,
            });
        }
        // A comparison removed while being named is named no more.
        if let Some(r) = &self.recent_rename {
            if !self.cfg.recent_compares.contains(&r.paths) {
                self.recent_rename = None;
            }
        }
        if clear_recent {
            self.clear_recent();
        }
    }

    /// Hides the tab bar and location pane, or brings them back.
    fn toggle_focus_diff(&mut self) {
        if self.focus_diff {
            self.focus_diff = false;
            if let Some(on) = self.focus_diff_restore_location.take() {
                self.cfg.show_location_pane = on;
            }
        } else {
            self.focus_diff = true;
            self.focus_diff_restore_location = Some(self.cfg.show_location_pane);
            self.cfg.show_location_pane = false;
        }
    }

    /// The tab search menu is always available (uniform pull-down).
    fn switcher_available(&self) -> bool {
        true
    }

    /// Opens the tab search menu. A second call while it is open leaves it open;
    /// the button uses [`Self::toggle_switcher`].
    fn open_switch_tabs(&mut self, ctx: &egui::Context) {
        if !self.switch_tabs {
            self.switcher_prior_focus = ctx.memory(|m| m.focused());
            // Freeze relative times for the life of this open.
            self.switcher_opened_at = Some(std::time::Instant::now());
        }
        self.switch_tabs = true;
    }

    fn toggle_switcher(&mut self, ctx: &egui::Context) {
        if self.switch_tabs {
            self.dismiss_switcher(ctx, true);
        } else {
            self.open_switch_tabs(ctx);
        }
    }

    fn dismiss_switcher(&mut self, ctx: &egui::Context, restore_focus: bool) {
        self.switch_tabs = false;
        self.switcher_opened_at = None;
        clear_open_tabs_search(ctx);
        if restore_focus {
            if let Some(id) = self.switcher_prior_focus.take() {
                ctx.memory_mut(|m| m.request_focus(id));
            }
        } else {
            self.switcher_prior_focus = None;
        }
    }

    /// Remembers `tab` so the search menu can open it again, when its files
    /// (or its revision identity) will still be there after it is dropped.
    fn remember_closed_tab(&mut self, tab: &Tab) {
        let id = tab.id;
        let Some(recent) = reopen_key(tab, |path| self.is_staged(path)) else {
            self.tab_seen.remove(&id);
            return;
        };
        let title = tab.title();
        let paths = tab.paths();
        let (name, _) = tab_label(&title, &paths);
        let kind = tab_kind_label(&tab.content);
        let place = if paths.is_empty() {
            kind.clone()
        } else {
            let parents: Vec<String> = paths
                .iter()
                .map(|path| menu_parent(&path.display().to_string()))
                .collect();
            if parents.iter().all(|parent| parent == &parents[0]) {
                parents.into_iter().next().unwrap_or(kind)
            } else {
                parents.join(" ↔ ")
            }
        };
        let haystack = format!("{title}\n{name}\n{place}\n{}", recent.join("\n"));
        self.closed_tabs.retain(|closed| closed.recent != recent);
        self.next_closed_id = self.next_closed_id.wrapping_add(1);
        self.closed_tabs.insert(
            0,
            ClosedTab {
                id: self.next_closed_id,
                name,
                place,
                icon: tab.icon(),
                haystack,
                closed_at: std::time::Instant::now(),
                recent,
                read_only: tab_read_only_flags(tab),
                output: merge_output_path(tab).map(|p| p.display().to_string()),
            },
        );
        self.closed_tabs.truncate(12);
        self.tab_seen.remove(&id);
    }

    /// Opens `entry` again. Returns whether it left the closed list (opened,
    /// activated, or a revision/remote flow started). A failed path open leaves
    /// the entry so the user can try again from Recently closed.
    fn reopen_closed(&mut self, entry: &ClosedTab) -> bool {
        if let Some(i) = self.tab_for_recent(&entry.recent) {
            self.activate_tab(i);
            return true;
        }
        if crate::core::revisions::Request::from_recent(&entry.recent).is_some()
            || entry
                .recent
                .iter()
                .any(|path| remote_scheme(path).is_some())
        {
            self.open_recent(entry.recent.clone());
            return true;
        }
        match self.open_quietly(
            OpenRequest {
                paths: entry.recent.iter().map(PathBuf::from).collect(),
                read_only: entry.read_only.clone(),
                output: entry.output.as_ref().map(PathBuf::from),
                ..Default::default()
            },
            Some(entry.recent.clone()),
        ) {
            Opened::Failed(e) => {
                self.error(e);
                false
            }
            // Background open or archive password: keep the entry until the
            // comparison actually opens (`forget_closed_matching`) or fails.
            Opened::Pending => false,
            Opened::Done => true,
        }
    }

    /// Pull-down tab search, under the Switch tab button.
    fn switch_tabs_ui(&mut self, ctx: &egui::Context) {
        if !self.switcher_available() {
            if self.switch_tabs {
                self.dismiss_switcher(ctx, true);
            }
            return;
        }
        if !self.switch_tabs {
            return;
        }
        let anchor = switcher_anchor_rect(ctx).unwrap_or_else(|| {
            let bounds = ctx.content_rect();
            egui::Rect::from_min_size(
                egui::pos2(
                    (bounds.right() - 40.0).max(bounds.left()),
                    bounds.top() + 28.0,
                ),
                egui::vec2(32.0, 28.0),
            )
        });
        let width = (ctx.content_rect().width() - 24.0).clamp(320.0, 420.0);
        let colors = theme::palette(self.cfg.dark_mode);
        let style = ctx.global_style();
        let frame = egui::Frame::popup(&style)
            .fill(colors.menu_background)
            .stroke(Stroke::new(1.0, colors.border))
            .corner_radius(theme::radius::LG)
            .inner_margin(Margin::symmetric(8, 6));
        let mut action = OpenTabsAction::default();
        let id = egui::Id::unique("switch_tabs_popup");
        // A local flag: `open_bool` borrows for the whole popup, and the menu
        // reads the open tabs while it is shown.
        let mut open = true;
        egui::Popup::new(
            id,
            ctx.clone(),
            anchor,
            egui::LayerId::new(egui::Order::Foreground, id),
        )
        .open_bool(&mut open)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(4.0)
        .width(width)
        .frame(frame)
        .layout(Layout::top_down(Align::Min))
        .show(|ui| {
            ui.set_min_width((width - 16.0).max(280.0));
            action = self.open_tabs_popup(ui);
        });
        self.switch_tabs = open;
        let reopen = action.reopen;
        let restore = action.activate.is_none() && reopen.is_none();
        if !self.switch_tabs {
            self.dismiss_switcher(ctx, restore);
        }
        if let Some(i) = action.pin {
            self.toggle_pin(i);
        }
        if let Some(i) = action.close {
            self.close_tab(i, false);
        }
        if let Some(i) = action.activate {
            self.activate_tab(i);
        }
        if let Some(i) = reopen {
            if i < self.closed_tabs.len() {
                let entry = self.closed_tabs[i].clone();
                if self.reopen_closed(&entry) {
                    // Done may already have dropped it via forget_closed_matching.
                    if let Some(at) = self.closed_tabs.iter().position(|c| c.id == entry.id) {
                        self.closed_tabs.remove(at);
                    }
                }
            }
        }
    }

    /// Empties the recent comparisons, with a toast that can put them back, together with any
    /// cleared just before whose toast this one replaces.
    fn clear_recent(&mut self) {
        // Pinned ones stay.
        let mut cleared = self.cfg.take_unpinned_compares();
        let earlier = self.toasts.iter().find_map(|t| match &t.undo {
            Some(ToastUndo::Recent(earlier)) => Some(earlier.clone()),
            _ => None,
        });
        if let Some(earlier) = earlier {
            cleared.merge(earlier);
        }
        if !cleared.compares.is_empty() {
            self.push_toast(
                tr("msg.recent_cleared").to_owned(),
                false,
                Some(ToastUndo::Recent(cleared)),
            );
        }
    }

    /// Writes two small folders to a temporary place and compares them, for trying the app
    /// out. The copy lives as long as the tabs showing it.
    fn open_sample(&mut self) {
        let made = (|| -> std::io::Result<tempfile::TempDir> {
            let dir = tempfile::Builder::new()
                .prefix("oxidemerge-sample")
                .tempdir()?;
            let files: &[(&str, &str)] = &[
                ("left/README.md", "# Sample\n\nTwo folders to compare.\n"),
                (
                    "right/README.md",
                    "# Sample\n\nTwo folders to compare and merge.\n",
                ),
                (
                    "left/src/main.rs",
                    "fn main() {\n    let name = \"world\";\n    println!(\"Hello, {}!\", name);\n}\n",
                ),
                (
                    "right/src/main.rs",
                    "fn main() {\n    let name = \"OxideMerge\";\n    println!(\"Hello, {name}!\");\n    println!(\"done\");\n}\n",
                ),
                ("left/same.txt", "Identical on both sides.\n"),
                ("right/same.txt", "Identical on both sides.\n"),
                ("left/notes/old.txt", "Only on the left.\n"),
                ("right/notes/new.txt", "Only on the right.\n"),
            ];
            for (name, text) in files {
                let path = dir.path().join(name);
                std::fs::create_dir_all(path.parent().unwrap())?;
                std::fs::write(path, text)?;
            }
            Ok(dir)
        })();
        let dir = match made {
            Ok(dir) => std::sync::Arc::new(dir),
            Err(e) => return self.error(e.to_string()),
        };
        let tabs = self.tabs.len();
        self.open(OpenRequest {
            paths: vec![dir.path().join("left"), dir.path().join("right")],
            skip_recent: true,
            ..Default::default()
        });
        if self.tabs.len() > tabs {
            if let Some(tab) = self.tabs.last_mut() {
                tab.temps.push(dir);
            }
        }
    }

    /// The start page's compare form: two-way / three-way toggle, a path field per side, then
    /// Compare, or More options for the Open dialog. Returns whether either button was used.
    fn start_launcher(&mut self, ui: &mut egui::Ui, w: f32) -> (bool, bool) {
        let p = pal(ui);
        let mut go = false;
        let mut more = false;
        let mut swap = false;
        widgets::card(ui)
            .inner_margin(Margin::same(theme::space::XL))
            .show(ui, |ui| {
                ui.set_width(w - 34.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                // Mode lives on the form so paths and Compare stay on the first screen.
                ui.horizontal(|ui| {
                    widgets::inline_icon(ui, Icon::Compare, p.accent);
                    widgets::segmented_tips(
                        ui,
                        &mut self.start_three_way,
                        &[
                            (false, tr("start.task_two_way"), Some(tr("start.compare"))),
                            (
                                true,
                                tr("start.task_three_way"),
                                Some(tr("start.three_way_tip")),
                            ),
                        ],
                    );
                });
                let three = self.start_three_way;
                ui.label(
                    egui::RichText::new(if three {
                        tr("start.three_way_desc")
                    } else {
                        tr("start.two_way_desc")
                    })
                    .size(theme::size::small())
                    .color(p.text_dim),
                );
                let slots = self.start_slots();
                let sides = slots.len();
                // The widest side name sets the column, so the fields start at one edge.
                let chip_w = (0..sides)
                    .map(|k| {
                        let name = crate::core::report::side_name(k, sides);
                        widgets::chip_size(&widgets::chip_galley(ui, name, p.text)).x
                    })
                    .fold(60.0, f32::max);
                // Side chip, gaps, and the browse and swap buttons around the path field.
                let field_w = ui.available_width() - chip_w - 4.0 - 8.0 - 4.0 * 30.0 - 20.0 - 40.0;
                let hovered_files = ui.input(|i| i.raw.hovered_files.len());
                let target = (hovered_files == 1)
                    .then(|| self.start_drop_slot(self.start_drop_pointer))
                    .flatten();
                let mut rows = Vec::new();
                let mut swap_w = None;
                for (k, &s) in slots.iter().enumerate() {
                    // Centered on the browse buttons, which are taller than the field.
                    let row = widgets::button_row(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let chip = ui.allocate_ui_with_layout(
                            vec2(chip_w, 28.0),
                            Layout::left_to_right(Align::Center),
                            |ui| widgets::side_chip(ui, k, sides),
                        );
                        ui.add_space((chip_w - chip.response.rect.width()).max(0.0));
                        let field = comparison_path_field(
                            ui,
                            chip.inner.id,
                            &mut self.start_paths[s],
                            &self.pending_remote,
                            field_w,
                        );
                        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            go = true;
                        }
                        ui.add_space(f32::from(theme::space::XS));
                        if widgets::icon_button(ui, Icon::File, tr("btn.browse_file")).clicked() {
                            if let Some(f) = rfd::FileDialog::new().ask_file() {
                                self.start_paths[s] = f.display().to_string();
                            }
                        }
                        if widgets::icon_button(ui, Icon::Folder, tr("btn.browse_folder")).clicked()
                        {
                            if let Some(f) = rfd::FileDialog::new().ask_folder() {
                                self.start_paths[s] = f.display().to_string();
                            }
                        }
                        if widgets::icon_button(ui, Icon::Globe, tr("btn.browse_remote")).clicked()
                        {
                            self.start_remote_connect(RemoteTarget::Start(s));
                        }
                        // Swapping Left and Right sits on the first row, a gap of its width
                        // on the others, so the fields line up.
                        if k == 0 {
                            let filled = !self.start_paths[0].trim().is_empty()
                                || !self.start_paths[2].trim().is_empty();
                            let b = widgets::icon_button_enabled(
                                ui,
                                filled,
                                Icon::Swap,
                                tr("btn.swap"),
                            );
                            swap |= b.clicked();
                            swap_w = Some(b.rect.width());
                        } else {
                            ui.add_space(swap_w.unwrap_or(26.0) + 4.0);
                        }
                    });
                    let hit = row.response.rect.intersect(ui.clip_rect());
                    if hit.is_positive() {
                        rows.push((s, hit));
                    }
                    // While one file is dragged over the window, the field it would go in.
                    if target == Some(s) {
                        let r = row.response.rect.expand(4.0);
                        ui.painter().rect_filled(
                            r,
                            theme::radius::MD,
                            p.accent.gamma_multiply(0.08),
                        );
                        ui.painter().extend(egui::Shape::dashed_line(
                            &[
                                r.left_top(),
                                r.right_top(),
                                r.right_bottom(),
                                r.left_bottom(),
                                r.left_top(),
                            ],
                            Stroke::new(1.5_f32, p.accent),
                            6.0,
                            4.0,
                        ));
                    }
                }
                self.start_drop_rows = rows;
                let filled = slots
                    .iter()
                    .all(|&s| !self.start_paths[s].trim().is_empty());
                go &= filled;
                // What the fields still need, or what comparing them opens.
                let check = start_check(&self.start_paths, slots);
                ui.horizontal(|ui| {
                    ui.add_space(64.0);
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (icon, color, text) = match check {
                        StartCheck::Need(k) => (
                            None,
                            p.text_dim,
                            trf(
                                "start.need_path",
                                &[("side", crate::core::report::side_name(k, sides).into())],
                            ),
                        ),
                        StartCheck::Missing(k) => (
                            Some(Icon::Warning),
                            p.warning,
                            trf(
                                "start.not_found",
                                &[("side", crate::core::report::side_name(k, sides).into())],
                            ),
                        ),
                        StartCheck::Ready(kind) => (
                            Some(Icon::Check),
                            p.success,
                            trf("start.ready", &[("kind", kind.into())]),
                        ),
                    };
                    if let Some(icon) = icon {
                        widgets::inline_icon(ui, icon, color);
                    }
                    ui.label(
                        egui::RichText::new(text)
                            .size(theme::size::small())
                            .color(color),
                    );
                });
                ui.horizontal(|ui| {
                    ui.add_space(64.0);
                    // Stressed only once every side names something there.
                    let ready = matches!(check, StartCheck::Ready(_));
                    go |= widgets::bar_button(
                        ui,
                        filled,
                        Some(Icon::Compare),
                        tr("btn.compare"),
                        ready,
                    )
                    .clicked();
                    // The size of Compare beside it, so the two sit on one line.
                    more = widgets::bar_button(ui, true, None, tr("start.more_options"), false)
                        .clicked();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(tr("start.drop_hint"))
                                .size(theme::size::small())
                                .color(p.text_dim),
                        );
                        widgets::inline_icon(ui, Icon::Drop, p.text_dim);
                    });
                });
            });
        if swap {
            self.start_paths.swap(0, 2);
            self.start_fetched.swap(0, 2);
        }
        (go, more)
    }

    /// The start page's path fields shown: Left and Right, and the base between them.
    fn start_slots(&self) -> &'static [usize] {
        if self.start_three_way {
            &[0, 1, 2]
        } else {
            &[0, 2]
        }
    }

    /// The start page field one file dropped with the pointer at `pos` goes in: the one under
    /// it, or else the first empty one. `None` when every field is filled and the pointer is
    /// over none of them.
    fn start_drop_slot(&self, pos: Option<egui::Pos2>) -> Option<usize> {
        let slots = self.start_slots();
        let under = pos.and_then(|pos| {
            self.start_drop_rows
                .iter()
                .find(|(s, r)| slots.contains(s) && r.contains(pos))
                .map(|&(s, _)| s)
        });
        under.or_else(|| {
            slots
                .iter()
                .copied()
                .find(|&s| self.start_paths[s].trim().is_empty())
        })
    }

    /// Puts `path` in a start page field. Filling the last empty one leaves nothing to do but
    /// compare, so it does; a field that held a path already is only replaced.
    fn start_fill(&mut self, s: usize, path: String) {
        let compare = self.start_paths[s].trim().is_empty()
            && self
                .start_slots()
                .iter()
                .all(|&o| o == s || !self.start_paths[o].trim().is_empty());
        self.start_paths[s] = path;
        if compare {
            self.submit_start();
        }
    }

    // ---------- dialogs ----------

    fn open_dialog(&mut self, ctx: &egui::Context) {
        // Paused (not drawn) while its own remote connection dialog is in front of it, rather
        // than showing two modals at once: `self.open_dlg` stays as it was meanwhile, and
        // `use_remote_fetch` fills in its path field directly once the fetch is done.
        if self.remote_dlg.is_some() || self.remote_load.is_some() {
            return;
        }
        let Some(mut d) = self.open_dlg.take() else {
            return;
        };
        let mut keep = true;
        let mut go = false;
        let mut remote_for: Option<usize> = None;
        let recent = self.cfg.recent_paths.clone();
        let mut filters: Vec<String> = self.cfg.recent_filters.clone();
        for f in &self.named_filters {
            filters.push(format!("{FLT_PREFIX}{}", f.name));
        }
        let modal = widgets::modal(ctx, egui::Id::unique("open_dialog")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::WIDE);
            let covered = egui::Popup::is_any_open(ui.ctx());
            let keys = (!covered).then(|| widgets::DialogKeys::begin(ui));
            let moved = keys.as_ref().is_some_and(widgets::DialogKeys::moved);
            let p = pal(ui);
            if widgets::dialog_title(ui, tr("dlg.open")) {
                keep = false;
            }
            let sides = if d.three_way { 3 } else { 2 };
            let mut first_path = None;
            egui::Grid::new("open_grid")
                .num_columns(2)
                .spacing(widgets::FORM_SPACING)
                .show(ui, |ui| {
                    // Overflowing rows widen the grid for later rows, so every row shares the first row's width.
                    let mut field_w: Option<f32> = None;
                    // Width of the buttons after the path field, measured on the previous frame.
                    let trailing_id = egui::Id::unique("open_dlg_trailing_w");
                    for s in 0..3 {
                        if !d.three_way && s == 1 {
                            continue;
                        }
                        let side_idx = if !d.three_way && s == 2 { 1 } else { s };
                        let chip = widgets::side_chip(ui, side_idx, sides).id;
                        // Centered on the buttons after the field, which are taller than it.
                        widgets::button_row(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = f32::from(theme::space::XXS);
                            let trailing =
                                ui.data(|m| m.get_temp::<f32>(trailing_id)).unwrap_or(150.0);
                            let w = *field_w.get_or_insert(ui.available_width() - trailing - 16.0);
                            let field = comparison_path_field(
                                ui,
                                chip,
                                &mut d.paths[s],
                                &self.pending_remote,
                                w,
                            );
                            if first_path.is_none() {
                                first_path = Some(field.clone());
                            }
                            ui.add_space(f32::from(theme::space::XS));
                            let recent_id = egui::Id::unique(("open_recent", s));
                            let r = widgets::icon_button_enabled(
                                ui,
                                !recent.is_empty(),
                                Icon::Clock,
                                tr("label.recent"),
                            );
                            egui::Popup::from_toggle_button_response(&r)
                                .id(recent_id)
                                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                                .frame(widgets::pick_frame(ui))
                                .show(|ui| {
                                    let width = widgets::pick_width(
                                        ui,
                                        recent.iter().map(String::as_str),
                                        320.0,
                                        520.0,
                                    );
                                    widgets::pick_list(ui, width, |ui| {
                                        widgets::pick_caption(ui, tr("label.recent"));
                                        for r in &recent {
                                            // A long path is cut short in its row: in
                                            // full when pointed at.
                                            let row = widgets::pick_row(
                                                ui,
                                                false,
                                                Some(Icon::Clock),
                                                r,
                                                false,
                                            )
                                            .on_hover_text(r.as_str());
                                            if row.clicked() {
                                                d.paths[s] = r.clone();
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                            if widgets::icon_button(ui, Icon::File, tr("btn.browse_file")).clicked()
                            {
                                if let Some(p) = rfd::FileDialog::new().ask_file() {
                                    d.paths[s] = p.display().to_string();
                                }
                            }
                            if widgets::icon_button(ui, Icon::Folder, tr("btn.browse_folder"))
                                .clicked()
                            {
                                if let Some(p) = rfd::FileDialog::new().ask_folder() {
                                    d.paths[s] = p.display().to_string();
                                }
                            }
                            if widgets::icon_button(ui, Icon::Globe, tr("btn.browse_remote"))
                                .clicked()
                            {
                                remote_for = Some(s);
                            }
                            let lock = if d.read_only[s] {
                                Icon::Lock
                            } else {
                                Icon::Unlock
                            };
                            widgets::toggle_icon_button(
                                ui,
                                &mut d.read_only[s],
                                Some(lock),
                                "",
                                tr("label.read_only"),
                            );
                            let trailing = ui.min_rect().right() - field.rect.right();
                            ui.data_mut(|m| m.insert_temp(trailing_id, trailing));
                        });
                        ui.end_row();
                    }
                });
            ui.add_space(widgets::SECTION_GAP);
            widgets::dialog_card(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::Grid::new("open_opts")
                    .num_columns(2)
                    .spacing(widgets::FORM_SPACING)
                    .show(ui, |ui| {
                        let caption = |ui: &mut egui::Ui, text: &str| {
                            ui.label(egui::RichText::new(text).color(p.text_dim)).id
                        };
                        let filter = caption(ui, tr("label.filter"));
                        // The filter's field and list button set the width of the lists
                        // below, for their right edges to line up.
                        let row_width = ui
                            .horizontal(|ui| {
                                // The list button is square, as tall as a control.
                                let list_w = widgets::icon_button_size(ui).y;
                                let trailing = list_w + ui.spacing().item_spacing.x;
                                let width = widgets::field_width(ui, f32::INFINITY, trailing);
                                ui.add(
                                    egui::TextEdit::singleline(&mut d.filter).desired_width(width),
                                )
                                .labelled_by(filter);
                                egui::ComboBox::from_id_salt("open_filters")
                                    .icon(widgets::combo_chevron)
                                    .selected_text("")
                                    .width(list_w)
                                    .show_ui(ui, |ui| {
                                        for f in &filters {
                                            if widgets::combo_row(ui, d.filter == *f, f).clicked() {
                                                d.filter = f.clone();
                                            }
                                        }
                                    })
                                    .response
                                    .labelled_by(filter);
                            })
                            .response
                            .rect
                            .width();
                        ui.end_row();
                        let method = caption(ui, tr("label.method"));
                        egui::ComboBox::from_id_salt("open_method")
                            .icon(widgets::combo_chevron)
                            .width(row_width)
                            .selected_text(tr(d.method.key()))
                            .show_ui(ui, |ui| {
                                for m in CompareMethod::ALL {
                                    widgets::combo_value(ui, &mut d.method, m, tr(m.key()));
                                }
                            })
                            .response
                            .labelled_by(method);
                        ui.end_row();
                        let rules = caption(ui, tr("label.rules"));
                        let names: Vec<&str> = d.rule_names.iter().map(String::as_str).collect();
                        let picked = rules::chosen(&d.rules, &names).map(str::to_string);
                        let shown = match &picked {
                            Some(name) => name.as_str(),
                            None if d.rules.is_empty() => tr("rules.none"),
                            None => rules::display_name(&d.rules),
                        };
                        egui::ComboBox::from_id_salt("open_rules")
                            .icon(widgets::combo_chevron)
                            .width(row_width)
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                if widgets::combo_row(ui, d.rules.is_empty(), tr("rules.none"))
                                    .clicked()
                                {
                                    d.rules.clear();
                                }
                                for name in &d.rule_names {
                                    let on = picked.as_ref() == Some(name);
                                    if widgets::combo_row(ui, on, name).clicked() {
                                        d.rules = name.clone();
                                    }
                                }
                            })
                            .response
                            .labelled_by(rules)
                            .on_hover_text(tr("tip.rules"));
                        ui.end_row();
                        ui.label(egui::RichText::new(tr("label.compare_as")).color(p.text_dim));
                        let mut kind = d.kind;
                        widgets::segmented(
                            ui,
                            &mut kind,
                            &[
                                (None, kind_label(None)),
                                (Some(FileKind::Text), kind_label(Some(FileKind::Text))),
                                (Some(FileKind::Binary), kind_label(Some(FileKind::Binary))),
                                (Some(FileKind::Image), kind_label(Some(FileKind::Image))),
                                (Some(FileKind::Web), kind_label(Some(FileKind::Web))),
                            ],
                        );
                        d.kind = kind;
                        ui.end_row();
                        ui.label("");
                        ui.horizontal(|ui| {
                            widgets::checkbox(ui, &mut d.recursive, tr("label.recursive"));
                            ui.add_space(f32::from(theme::space::LG));
                            widgets::checkbox(ui, &mut d.three_way, tr("label.three_way"));
                        });
                        ui.end_row();
                    });
            });
            let mut ok_r = None;
            let mut cancel_r = None;
            widgets::dialog_footer(ui, |ui| {
                let ok = widgets::primary_button(ui, tr("btn.compare"));
                if ok.clicked()
                    || (!moved && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.any()))
                {
                    go = true;
                }
                let cancel = widgets::secondary_button(ui, tr("btn.cancel"));
                if cancel.clicked() || (!covered && ui.input(|i| i.key_pressed(Key::Escape))) {
                    keep = false;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if widgets::ghost_icon_button(ui, Icon::Swap, tr("btn.swap")).clicked() {
                        d.paths.swap(0, 2);
                        d.read_only.swap(0, 2);
                    }
                });
                ok_r = Some(ok);
                cancel_r = Some(cancel);
            });
            if let (Some(keys), Some(path), Some(ok), Some(cancel)) =
                (keys, first_path.as_ref(), ok_r.as_ref(), cancel_r.as_ref())
            {
                keys.end(ui.ctx(), &[path, ok, cancel]);
            }
        });
        if modal.should_close() {
            keep = false;
        }
        if let Some(s) = remote_for {
            self.open_dlg = Some(d);
            self.start_remote_connect(RemoteTarget::Open(s));
        } else if go {
            self.submit_open(d);
        } else if keep {
            self.open_dlg = Some(d);
        }
    }

    /// Compares what the start page's path fields hold, as its *Compare* button does.
    fn submit_start(&mut self) {
        let mut d = self.new_open_dialog(None);
        d.paths = self.start_paths.clone();
        d.three_way = self.start_three_way;
        d.from_start = true;
        self.submit_open(d);
    }

    /// Opens what the Open dialog (or the start page) holds; reopens the dialog when a path
    /// is missing.
    fn submit_open(&mut self, mut d: OpenDialog) {
        let idx: Vec<usize> = if d.three_way {
            vec![0, 1, 2]
        } else {
            vec![0, 2]
        };
        fn path_text(s: &str) -> &str {
            s.trim().trim_matches('"')
        }
        if idx.iter().any(|&i| path_text(&d.paths[i]).is_empty()) {
            self.open_dlg = Some(d);
            self.error(tr("msg.need_paths"));
            return;
        }
        if let Some(&side) = idx
            .iter()
            .find(|&&i| remote_scheme(path_text(&d.paths[i])).is_some())
        {
            use crate::core::remote_url;
            let mut address = path_text(&d.paths[side]).to_owned();
            let parsed = remote_url::parse_input(&address);
            let clean = if parsed.is_ok() {
                remote_url::without_password(&address)
            } else {
                remote_url::shown(&address)
            };
            if clean != address {
                remote::wipe(&mut d.paths[side]);
                d.paths[side] = clean.clone();
                for path in &mut self.start_paths {
                    if path.trim().trim_matches('"') == address {
                        remote::wipe(path);
                        *path = clean.clone();
                    }
                }
            }
            remote::wipe(&mut address);
            self.open_dlg = Some(d);
            match parsed {
                Ok((url, password)) => {
                    let target = RemoteTarget::Compare(side);
                    let mut dialog = RemoteDialog::new(target);
                    dialog.set_protocol(url.protocol);
                    // A server connected to before is signed in to as it was then, with its
                    // key file and proxy, should the dialog be needed.
                    let port = url.port.to_string();
                    let known = self.cfg.recent_remotes.iter().find(|r| {
                        r.protocol == url.protocol.scheme()
                            && r.host.eq_ignore_ascii_case(&url.host)
                            && r.port == port
                            && url.user.as_ref().is_none_or(|u| *u == r.user)
                    });
                    if let Some(known) = known {
                        dialog.fill(known);
                    }
                    dialog.host = url.host;
                    dialog.port = port;
                    dialog.port_given = url.port_given;
                    if let Some(user) = url.user {
                        dialog.user = user;
                    }
                    dialog.remote_path = url.path;
                    // FTP with no user named, or as `anonymous`, signs in anonymously, as on
                    // the command line.
                    let ftp = url.protocol.is_ftp();
                    let mut password = password.filter(|p| !p.is_empty());
                    if ftp && password.is_none() {
                        if dialog.user.trim().is_empty() {
                            dialog.user = "anonymous".to_string();
                        }
                        if dialog.user == "anonymous" {
                            password = Some("anonymous@".to_string());
                        }
                    }
                    let Some(mut conn) = dialog.conn() else {
                        // Something the dialog remembers is not usable as it is, a proxy
                        // say: it is shown to be put right.
                        self.remote_dlg = Some(dialog);
                        return;
                    };
                    if let Some(password) = password {
                        conn.auth = remote::Auth::Password(password.clone());
                        dialog.sign_in = SignIn::Password;
                        dialog.password = password;
                    } else if ftp {
                        // FTP signs in with a password only, which the dialog asks for.
                        self.remote_dlg = Some(dialog);
                        return;
                    } else {
                        conn.auth = remote::Auth::AgentKeysOnly;
                    }
                    self.open_remote(
                        target,
                        conn,
                        dialog.remote_path.clone(),
                        Vec::new(),
                        Some(dialog),
                    );
                }
                Err(error) => self.error(format!("{error:#}")),
            }
            return;
        }
        self.cfg.filter = d.filter.clone();
        self.cfg.folder.method = d.method;
        self.cfg.folder.recursive = d.recursive;
        self.cfg.add_recent_filter(&d.filter);
        let req = OpenRequest {
            paths: idx
                .iter()
                .map(|&i| PathBuf::from(path_text(&d.paths[i])))
                .collect(),
            read_only: idx.iter().map(|&i| d.read_only[i]).collect(),
            kind: d.kind,
            recursive: Some(d.recursive),
            filter: Some(d.filter.clone()),
            method: Some(d.method),
            // Rules of its own only when they are not the ones of the options.
            rules: (d.rules != self.cfg.rules).then(|| d.rules.clone()),
            ..Default::default()
        };
        // A side fetched from a server is remembered by its address there, not by its
        // temporary copy, among the recent comparisons and the recent paths alike.
        let addresses: Vec<Option<String>> = req
            .paths
            .iter()
            .map(|path| {
                self.pending_remote
                    .iter()
                    .rev()
                    .find(|p| p.local == *path)
                    .map(|p| crate::core::remote_url::address(&p.file.conn, &p.file.remote_path))
            })
            .collect();
        for address in addresses.iter().flatten() {
            self.cfg.add_recent_path(address);
        }
        let recent = addresses
            .iter()
            .zip(&req.paths)
            .map(|(address, path)| {
                address
                    .clone()
                    .or_else(|| (!self.is_staged(path)).then(|| path.display().to_string()))
            })
            .collect::<Option<Vec<_>>>();
        self.open_with_recent(req, recent);
    }

    /// Asks where to save, then exports `cfg` with the custom files it uses.
    fn export_settings(&mut self, cfg: Config) {
        let Some(mut path) = rfd::FileDialog::new()
            .add_filter("OxideMerge", &["oxsettings"])
            .set_file_name("OxideMerge.oxsettings")
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("oxsettings");
        }
        match crate::settings_transfer::export(&path, cfg, self.settings_history) {
            Ok(()) => self.notify(trf("msg.saved", &[("file", path.display().to_string())])),
            Err(err) => self.error(format!("{err:#}")),
        }
    }

    fn settings_imported(&mut self, backup: &Path) {
        self.notify(trf(
            "opt.settings_imported",
            &[("backup", backup.display().to_string())],
        ));
    }

    /// Makes `cfg` the settings in use, as OK in Options does: the selected compare rules, the
    /// folder compares and the image compares follow it. `rules_touched` says the rules files
    /// may have changed.
    fn apply_options(&mut self, mut cfg: Config, rules_touched: bool) {
        rules::apply_selected(&mut cfg);
        let folder_changed = rules_touched
            || cfg.folder != self.cfg.folder
            || cfg.diff != self.cfg.diff
            || cfg.unpackers != self.cfg.unpackers;
        let image_changed = (cfg.image_threshold, cfg.image_block, cfg.image_align_rows)
            != (
                self.cfg.image_threshold,
                self.cfg.image_block,
                self.cfg.image_align_rows,
            );
        self.cfg = cfg;
        // Open image compares compare again with the image settings.
        if image_changed {
            for t in &mut self.tabs {
                if let Content::Image(v) = &mut t.content {
                    v.apply_settings(&self.cfg);
                }
            }
        }
        if rules_touched {
            self.rules_changed();
        }
        if folder_changed {
            let named = self.named_filters.clone();
            for t in &mut self.tabs {
                if let Content::Folder(v) = &mut t.content {
                    v.refresh(&self.cfg, &named);
                }
            }
        }
    }

    fn import_settings(&self) -> anyhow::Result<Option<crate::settings_transfer::Installed>> {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("OxideMerge", &["oxsettings"])
            .pick_file()
        else {
            return Ok(None);
        };
        let bundle = crate::settings_transfer::Bundle::open(&path)?;
        let description = trf(
            "opt.settings_confirm",
            &[
                ("file", path.display().to_string()),
                ("count", bundle.file_count().to_string()),
            ],
        );
        let answer = rfd::MessageDialog::new()
            .set_title(tr("opt.settings_import"))
            .set_description(description)
            .set_buttons(rfd::MessageButtons::OkCancel)
            .show();
        if answer != rfd::MessageDialogResult::Ok {
            return Ok(None);
        }
        bundle.install(&self.stored_cfg()).map(Some)
    }

    fn options_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.options_dlg.take() else {
            return;
        };
        let mut keep = true;
        let mut apply = false;
        let mut leave = false;
        let mut edit_theme = false;
        let mut export_settings = false;
        let mut import_settings = false;
        let results = search_options(&d.search);
        let editing_theme = d.tab == OptTab::Theme;
        let id = if editing_theme {
            "theme_editor"
        } else {
            "options_dialog"
        };
        let modal = widgets::modal(ctx, egui::Id::unique(id)).show(ctx, |ui| {
            let viewport = ctx.content_rect();
            let frame = widgets::dialog_chrome(ctx);
            let width = widgets::dialog_fit_width(ctx, widgets::dialog_size::PANEL);
            // Room for the title and the buttons, which grow with the interface font.
            let chrome = OPTIONS_CHROME + frame.y + 2.5 * theme::grow();
            widgets::fixed_dialog(ui, widgets::dialog_size::PANEL);
            if editing_theme {
                leave = widgets::dialog_title(ui, tr("theme.editor"));
                if d.theme_return.is_some()
                    && widgets::ghost_button_named(
                        ui,
                        tr("theme.back_options"),
                        tr("theme.back_options"),
                    )
                    .clicked()
                {
                    // Same as Keep edits: return to Options with the draft colors.
                    apply = true;
                }
                let scroll_salt = "theme_editor_body";
                if d.theme.is_none() {
                    let id = ui.make_persistent_id(egui::IdSalt::new(scroll_salt));
                    egui::scroll_area::State::default().store(ctx, id);
                }
                egui::ScrollArea::vertical()
                    .id_salt(scroll_salt)
                    .max_height((viewport.height() - chrome).clamp(1.0, 660.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let editor = d.theme.get_or_insert_with(|| ThemeEditor::new(&d.cfg));
                        editor.ui(ui, &mut d.cfg);
                    });
                widgets::dialog_footer(ui, |ui| {
                    let label = if d.theme_return.is_some() {
                        tr("theme.keep_edits")
                    } else {
                        tr("btn.ok")
                    };
                    apply |= widgets::primary_button(ui, label).clicked();
                    leave |= widgets::secondary_button(ui, tr("btn.cancel")).clicked();
                });
                if apply && d.theme.as_mut().is_some_and(ThemeEditor::holds_unread_code) {
                    apply = false;
                }
                return;
            }
            let title = tr("menu.options").trim_end_matches(['.', '…']);
            let history = &mut self.settings_history;
            if widgets::dialog_title_with(ui, title, |ui| {
                // In the title row: the footer has no room left for it in a narrow window.
                let transfer = widgets::icon_button(ui, Icon::Export, tr("opt.settings_transfer"));
                egui::Popup::menu(&transfer)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        widgets::menu_setup(ui);
                        if ui.button(tr("opt.settings_import")).clicked() {
                            import_settings = true;
                            ui.close();
                        }
                        if ui.button(tr("opt.settings_export")).clicked() {
                            export_settings = true;
                            ui.close();
                        }
                        ui.separator();
                        check(ui, history, tr("opt.settings_history"), "");
                    });
            }) {
                leave = true;
            }
            ui.horizontal_top(|ui| {
                let nav_width = (width * 0.245).min(190.0).round();
                ui.vertical(|ui| {
                    ui.set_width(nav_width);
                    widgets::search_edit(ui, &mut d.search, tr("opt.search_tip"), nav_width);
                    ui.add_space(f32::from(theme::space::SM));
                    // The pages scroll too where a big interface font makes them taller than
                    // the window.
                    let search_height = ui.min_rect().height();
                    egui::ScrollArea::vertical()
                        .id_salt("options_nav")
                        .max_height((viewport.height() - chrome - search_height).clamp(1.0, 420.0))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = f32::from(theme::space::XXS);
                            let searching = !d.search.trim().is_empty();
                            for (t, icon, key) in OptTab::ALL {
                                if searching && !results.iter().any(|(rt, _)| *rt == t) {
                                    continue;
                                }
                                let sel = !searching && d.tab == t;
                                if widgets::nav_item(ui, sel, icon, tr(key)).clicked() {
                                    d.tab = t;
                                    d.search.clear();
                                }
                            }
                        });
                });
                ui.add_space(f32::from(theme::space::MD));
                ui.vertical(|ui| {
                    let page = d.search.trim().is_empty().then_some(d.tab);
                    egui::ScrollArea::vertical()
                        .id_salt(("options_content", page))
                        .max_height((viewport.height() - chrome).clamp(1.0, 420.0))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = f32::from(theme::space::MD);
                            if !d.search.trim().is_empty() {
                                if results.is_empty() {
                                    ui.add_space(2.0 * f32::from(theme::space::LG));
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            egui::RichText::new(tr("opt.no_results"))
                                                .color(pal(ui).text_dim),
                                        );
                                    });
                                }
                                ui.spacing_mut().item_spacing.y = f32::from(theme::space::XXS);
                                for (t, label) in &results {
                                    let (_, icon, key) =
                                        OptTab::ALL.into_iter().find(|x| x.0 == *t).unwrap();
                                    if option_result_row(ui, icon, label, tr(key)).clicked() {
                                        d.tab = *t;
                                        d.search.clear();
                                    }
                                }
                                return;
                            }
                            match d.tab {
                                OptTab::General => {
                                    let c = &mut d.cfg;
                                    egui::CollapsingHeader::new(tr("opt.section_appearance"))
                                        .default_open(true)
                                        .icon(widgets::collapse_chevron)
                                        .show(ui, |ui| {
                                            let language = i18n::languages()
                                                .iter()
                                                .find(|l| l.code == c.language)
                                                .map(|l| l.name.clone())
                                                .unwrap_or_else(|| tr("lang.system").into());
                                            // The two lists are stacked with their names at
                                            // their right: one width, so the names line up
                                            // when a language's name is long.
                                            let combo_w = widgets::combo_width_for(
                                                ui,
                                                &[&language, tr(c.theme.key())],
                                            );
                                            egui::ComboBox::from_label(tr("menu.language"))
                                                .icon(widgets::combo_chevron)
                                                .width(combo_w)
                                                .selected_text(language)
                                                .show_ui(ui, |ui| {
                                                    widgets::combo_value(
                                                        ui,
                                                        &mut c.language,
                                                        String::new(),
                                                        tr("lang.system"),
                                                    );
                                                    for l in i18n::languages() {
                                                        widgets::combo_value(
                                                            ui,
                                                            &mut c.language,
                                                            l.code.clone(),
                                                            &l.name,
                                                        );
                                                    }
                                                });
                                            ui.horizontal_wrapped(|ui| {
                                                // The editor button is taller than the theme
                                                // chooser. A wrapping row centers each control
                                                // in the height reached so far and lets a taller
                                                // one grow only downward, which left the button
                                                // below the selection. Both are centered in a
                                                // row as tall as the taller of the two.
                                                let text_h = ui.fonts_mut(|f| {
                                                    f.row_height(&egui::FontId::proportional(
                                                        theme::size::body(),
                                                    ))
                                                });
                                                let combo_h = ui.spacing().interact_size.y.max(
                                                    text_h + 2.0 * ui.spacing().button_padding.y,
                                                );
                                                let row =
                                                    widgets::icon_button_size(ui).y.max(combo_h);
                                                ui.set_min_height(row);
                                                ui.set_row_height(row);
                                                egui::ComboBox::from_label(tr("view.theme"))
                                                    .icon(widgets::combo_chevron)
                                                    .width(combo_w)
                                                    .selected_text(tr(c.theme.key()))
                                                    .show_ui(ui, |ui| {
                                                        for m in ThemeMode::ALL {
                                                            widgets::combo_value(
                                                                ui,
                                                                &mut c.theme,
                                                                m,
                                                                tr(m.key()),
                                                            );
                                                        }
                                                    });
                                                if widgets::ghost_icon_button(
                                                    ui,
                                                    Icon::Colors,
                                                    tr("theme.edit"),
                                                )
                                                .on_hover_text(tr("theme.edit_tip"))
                                                .clicked()
                                                {
                                                    edit_theme = true;
                                                }
                                            });
                                            if cfg!(target_os = "linux")
                                                || theme_import::kde_available()
                                            {
                                                widgets::checkbox(
                                                    ui,
                                                    &mut c.kde_colors,
                                                    tr("theme.kde"),
                                                )
                                                .on_hover_text(tr("theme.kde_tip"));
                                            }
                                            font_settings(ui, c);
                                            widgets::dialog_subheading(ui, tr("opt.accessibility"));
                                            widgets::checkbox(
                                                ui,
                                                &mut c.high_contrast,
                                                tr("opt.high_contrast"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.reduce_motion,
                                                tr("opt.reduce_motion"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.compact_density,
                                                tr("opt.compact"),
                                            );
                                        });
                                    egui::CollapsingHeader::new(tr("opt.section_tabs"))
                                        .default_open(true)
                                        .icon(widgets::collapse_chevron)
                                        .show(ui, |ui| {
                                            // Label on its own row so long translations do not
                                            // push the dialog past the minimum window.
                                            widgets::dialog_subheading(ui, tr("tab.layout"));
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing.x =
                                                    theme::space::LG as f32;
                                                for mode in TabLayoutMode::ALL {
                                                    tab_layout_choice(ui, &mut c.tab_layout, mode);
                                                }
                                            });
                                            widgets::dialog_hint(
                                                ui,
                                                tr(c.tab_layout.description_key()),
                                            );
                                            if c.tab_layout == TabLayoutMode::Vertical {
                                                let mut width = c.vertical_tab_width.round() as i32;
                                                let range = VERTICAL_TAB_MIN as i32
                                                    ..=VERTICAL_TAB_MAX as i32;
                                                if widgets::slider(
                                                    ui,
                                                    &mut width,
                                                    range,
                                                    tr("tab.width"),
                                                )
                                                .changed()
                                                {
                                                    c.vertical_tab_width =
                                                        clamp_vertical_tab_width(width as f32);
                                                }
                                            }
                                        });
                                    egui::CollapsingHeader::new(tr("opt.section_editor"))
                                        .default_open(true)
                                        .icon(widgets::collapse_chevron)
                                        .show(ui, |ui| {
                                            widgets::slider(
                                                ui,
                                                &mut c.tab_size,
                                                1..=16,
                                                tr("opt.tab_size"),
                                            );
                                            widgets::dialog_subheading(ui, tr("view.layout"));
                                            for layout in TextLayout::ALL {
                                                widgets::radio_value(
                                                    ui,
                                                    &mut c.text_layout,
                                                    layout,
                                                    tr(layout.key()),
                                                );
                                            }
                                            widgets::dialog_hint(ui, tr("view.layout_help"));
                                            widgets::checkbox(
                                                ui,
                                                &mut c.show_line_numbers,
                                                tr("view.line_numbers"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.show_location_pane,
                                                tr("view.location_pane"),
                                            );
                                            // Sizes of the text compare, in whole pixels.
                                            let size = |ui: &mut egui::Ui,
                                                            value: &mut f32,
                                                            range: (f32, f32),
                                                            label: &str| {
                                                let mut px = value.round() as i32;
                                                if widgets::slider(
                                                    ui,
                                                    &mut px,
                                                    range.0 as i32..=range.1 as i32,
                                                    label,
                                                )
                                                .changed()
                                                {
                                                    *value = px as f32;
                                                }
                                            };
                                            use crate::config::{
                                                CONNECTOR_MAX, CONNECTOR_MIN, LINE_SPACING_MAX,
                                                MAP_LANE_MAX, MAP_LANE_MIN,
                                            };
                                            ui.add_enabled_ui(c.show_location_pane, |ui| {
                                                size(
                                                    ui,
                                                    &mut c.map_lane_width,
                                                    (MAP_LANE_MIN, MAP_LANE_MAX),
                                                    tr("opt.map_width"),
                                                );
                                            });
                                            size(
                                                ui,
                                                &mut c.connector_width,
                                                (CONNECTOR_MIN, CONNECTOR_MAX),
                                                tr("opt.connector_width"),
                                            );
                                            size(
                                                ui,
                                                &mut c.line_spacing,
                                                (0.0, LINE_SPACING_MAX),
                                                tr("opt.line_spacing"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.show_whitespace,
                                                tr("view.whitespace"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.syntax_highlight,
                                                tr("view.syntax"),
                                            );
                                            ui.add_enabled_ui(c.syntax_highlight, |ui| {
                                                ui.horizontal(|ui| {
                                                    let caption =
                                                        ui.label(tr("opt.highlight_limit")).id;
                                                    ui.add(
                                                        egui::DragValue::new(
                                                            &mut c.highlight_limit_mb,
                                                        )
                                                        .range(1..=1024)
                                                        .suffix(" MB"),
                                                    )
                                                    .labelled_by(caption)
                                                    .on_hover_text(tr("opt.highlight_limit_tip"));
                                                });
                                            });
                                            widgets::checkbox(
                                                ui,
                                                &mut c.collapse_unchanged,
                                                tr("cmd.collapse_unchanged"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.word_wrap,
                                                tr("cmd.word_wrap"),
                                            );
                                        });
                                    egui::CollapsingHeader::new(tr("opt.section_session"))
                                        .default_open(true)
                                        .icon(widgets::collapse_chevron)
                                        .show(ui, |ui| {
                                            widgets::checkbox(
                                                ui,
                                                &mut c.backup_on_save,
                                                tr("opt.backup_on_save"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.use_recycle_bin,
                                                tr("opt.recycle_bin"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.confirm_operations,
                                                tr("opt.confirm_ops"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.restore_session,
                                                tr("opt.restore_session"),
                                            );
                                            widgets::checkbox(
                                                ui,
                                                &mut c.recovery,
                                                tr("opt.recovery"),
                                            )
                                            .on_hover_text(tr("opt.recovery_tip"));
                                            if c.recovery {
                                                ui.horizontal(|ui| {
                                                    let caption =
                                                        ui.label(tr("opt.recovery_keep")).id;
                                                    let mut keep =
                                                        c.recovery_keep.clamp(1, 50) as i32;
                                                    if ui
                                                        .add(
                                                            egui::DragValue::new(&mut keep)
                                                                .range(1..=50)
                                                                .speed(0.2),
                                                        )
                                                        .labelled_by(caption)
                                                        .changed()
                                                    {
                                                        c.recovery_keep = keep as usize;
                                                    }
                                                })
                                                .response
                                                .on_hover_text(tr("opt.recovery_keep_tip"));
                                            }
                                        });
                                }
                                OptTab::Compare => {
                                    let o = &mut d.cfg.diff;
                                    widgets::dialog_subheading(ui, tr("opt.whitespace"));
                                    widgets::radio_value(
                                        ui,
                                        &mut o.whitespace,
                                        WhitespaceMode::Compare,
                                        tr("opt.ws_compare"),
                                    );
                                    widgets::radio_value(
                                        ui,
                                        &mut o.whitespace,
                                        WhitespaceMode::IgnoreChange,
                                        tr("opt.ws_change"),
                                    );
                                    widgets::radio_value(
                                        ui,
                                        &mut o.whitespace,
                                        WhitespaceMode::IgnoreAll,
                                        tr("opt.ws_all"),
                                    );
                                    ui.separator();
                                    widgets::checkbox(
                                        ui,
                                        &mut o.ignore_blank_lines,
                                        tr("opt.ignore_blank"),
                                    );
                                    widgets::checkbox(
                                        ui,
                                        &mut o.ignore_case,
                                        tr("opt.ignore_case"),
                                    );
                                    widgets::checkbox(ui, &mut o.ignore_eol, tr("opt.ignore_eol"));
                                    widgets::checkbox(
                                        ui,
                                        &mut o.ignore_numbers,
                                        tr("opt.ignore_numbers"),
                                    );
                                    widgets::checkbox(
                                        ui,
                                        &mut o.ignore_comments,
                                        tr("opt.ignore_comments"),
                                    )
                                    .on_hover_text(tr("opt.ignore_comments_hint"));
                                    widgets::checkbox(ui, &mut o.prettify, tr("opt.prettify"))
                                        .on_hover_text(tr("opt.prettify_hint"));
                                    widgets::checkbox(
                                        ui,
                                        &mut o.ignore_codepage,
                                        tr("opt.ignore_codepage"),
                                    );
                                    widgets::checkbox(
                                        ui,
                                        &mut o.detect_moved,
                                        tr("opt.detect_moved"),
                                    );
                                    let algorithm_name = |a: DiffAlgorithm| match a {
                                        DiffAlgorithm::Myers => "Myers",
                                        DiffAlgorithm::Patience => "Patience",
                                        DiffAlgorithm::Lcs => "LCS",
                                    };
                                    egui::ComboBox::from_label(tr("opt.algorithm"))
                                        .icon(widgets::combo_chevron)
                                        .selected_text(algorithm_name(o.algorithm))
                                        .show_ui(ui, |ui| {
                                            for a in [
                                                DiffAlgorithm::Myers,
                                                DiffAlgorithm::Patience,
                                                DiffAlgorithm::Lcs,
                                            ] {
                                                widgets::combo_value(
                                                    ui,
                                                    &mut o.algorithm,
                                                    a,
                                                    algorithm_name(a),
                                                );
                                            }
                                        });
                                    egui::ComboBox::from_label(tr("opt.inline"))
                                        .icon(widgets::combo_chevron)
                                        .selected_text(match o.inline {
                                            InlineMode::Off => tr("opt.inline_off"),
                                            InlineMode::Word => tr("opt.inline_word"),
                                            InlineMode::Char => tr("opt.inline_char"),
                                        })
                                        .show_ui(ui, |ui| {
                                            widgets::combo_value(
                                                ui,
                                                &mut o.inline,
                                                InlineMode::Off,
                                                tr("opt.inline_off"),
                                            );
                                            widgets::combo_value(
                                                ui,
                                                &mut o.inline,
                                                InlineMode::Word,
                                                tr("opt.inline_word"),
                                            );
                                            widgets::combo_value(
                                                ui,
                                                &mut o.inline,
                                                InlineMode::Char,
                                                tr("opt.inline_char"),
                                            );
                                        });
                                    ui.horizontal(|ui| {
                                        let caption = widgets::checkbox(
                                            ui,
                                            &mut o.numeric_tolerance_enabled,
                                            tr("opt.numeric_tolerance"),
                                        )
                                        .on_hover_text(tr("opt.numeric_tolerance_hint"))
                                        .id;
                                        ui.add_enabled(
                                            o.numeric_tolerance_enabled,
                                            egui::DragValue::new(&mut o.numeric_tolerance)
                                                .range(0.0..=f64::MAX)
                                                .speed(0.0001)
                                                .max_decimals(9),
                                        )
                                        .labelled_by(caption);
                                    });
                                }
                                OptTab::Theme => unreachable!("theme editor has its own dialog"),
                                OptTab::Rules => rules_options(ui, &mut d),
                                OptTab::Folder => {
                                    {
                                        let f = &mut d.cfg.folder;
                                        egui::ComboBox::from_label(tr("label.method"))
                                            .icon(widgets::combo_chevron)
                                            .selected_text(tr(f.method.key()))
                                            .show_ui(ui, |ui| {
                                                for m in CompareMethod::ALL {
                                                    widgets::combo_value(
                                                        ui,
                                                        &mut f.method,
                                                        m,
                                                        tr(m.key()),
                                                    );
                                                }
                                            });
                                        widgets::checkbox(
                                            ui,
                                            &mut f.recursive,
                                            tr("label.recursive"),
                                        );
                                        widgets::checkbox(
                                            ui,
                                            &mut f.include_unique_subfolders,
                                            tr("opt.unique_subfolders"),
                                        );
                                        widgets::checkbox(
                                            ui,
                                            &mut f.skip_hidden,
                                            tr("opt.skip_hidden"),
                                        );
                                        widgets::with_marks(ui, |ui| {
                                            ui.add_enabled(
                                                f.method == CompareMethod::FullContents,
                                                egui::Checkbox::new(
                                                    &mut f.structured,
                                                    tr("opt.structured_equal"),
                                                ),
                                            )
                                        })
                                        .on_hover_text(tr("opt.structured_equal_hint"))
                                        .on_disabled_hover_text(tr("opt.structured_equal_hint"));
                                        widgets::slider(
                                            ui,
                                            &mut f.time_tolerance_secs,
                                            0..=10,
                                            tr("opt.time_tolerance"),
                                        );
                                        widgets::slider(
                                            ui,
                                            &mut f.threads,
                                            0..=32,
                                            tr("opt.threads"),
                                        );
                                    }
                                    // Its name takes a second line where the page is too
                                    // narrow, rather than widen the dialog past the window.
                                    ui.horizontal_wrapped(|ui| {
                                        let caption = ui.label(tr("opt.open_diff_tabs_limit")).id;
                                        ui.add(
                                            egui::DragValue::new(&mut d.cfg.open_diff_tabs_limit)
                                                .range(0..=usize::MAX)
                                                .speed(0.2),
                                        )
                                        .labelled_by(caption)
                                        .on_hover_text(tr("opt.open_diff_tabs_limit_tip"));
                                    })
                                    .response
                                    .on_hover_text(tr("opt.open_diff_tabs_limit_tip"));
                                    ui.weak(tr("opt.open_diff_tabs_limit_tip"));
                                }
                                OptTab::Media => {
                                    let c = &mut d.cfg;
                                    widgets::slider(
                                        ui,
                                        &mut c.image_threshold,
                                        0..=255,
                                        tr("img.threshold"),
                                    );
                                    let mut auto =
                                        c.image_block == crate::core::image_cmp::AUTO_BLOCK;
                                    if widgets::checkbox(ui, &mut auto, tr("img.block_size_auto"))
                                        .on_hover_text(tr("img.block_auto_hint"))
                                        .changed()
                                    {
                                        c.image_block = if auto {
                                            crate::core::image_cmp::AUTO_BLOCK
                                        } else {
                                            8
                                        };
                                    }
                                    if !auto {
                                        widgets::slider(
                                            ui,
                                            &mut c.image_block,
                                            1..=128,
                                            tr("img.block_size"),
                                        );
                                    }
                                    widgets::checkbox(
                                        ui,
                                        &mut c.image_align_rows,
                                        tr("img.align_rows"),
                                    )
                                    .on_hover_text(tr("img.align_rows_hint"));
                                    widgets::slider(
                                        ui,
                                        &mut c.binary_bytes_per_line,
                                        4..=64,
                                        tr("opt.bytes_per_line"),
                                    );
                                }
                                OptTab::Plugins => {
                                    widgets::checkbox(
                                        ui,
                                        &mut d.cfg.diff.extract_documents,
                                        tr("opt.extract_documents"),
                                    )
                                    .on_hover_text(tr("opt.extract_documents_hint"));
                                    ui.separator();
                                    widgets::dialog_hint(ui, tr("opt.unpackers_hint"));
                                    ui.horizontal_wrapped(|ui| {
                                        for (name, preset) in Unpacker::presets() {
                                            if widgets::bar_secondary_button(ui, name).clicked() {
                                                d.cfg.unpackers.push(preset);
                                            }
                                        }
                                    });
                                    let mut remove = None;
                                    let pattern_w = (ui.available_width() * 0.30).min(180.0);
                                    let command_w = (ui.available_width()
                                        - pattern_w
                                        - 24.0
                                        - 30.0
                                        - 3.0 * ui.spacing().item_spacing.x
                                        - 16.0)
                                        .max(80.0);
                                    egui::Grid::new("unpackers")
                                        .num_columns(4)
                                        .striped(true)
                                        .show(ui, |ui| {
                                            ui.label("");
                                            let pattern = ui.label(tr("opt.pattern")).id;
                                            let command = ui.label(tr("opt.command")).id;
                                            ui.label("");
                                            ui.end_row();
                                            for (i, u) in d.cfg.unpackers.iter_mut().enumerate() {
                                                let name = trf(
                                                    "plugins.convert",
                                                    &[("pattern", u.pattern.trim().to_string())],
                                                );
                                                widgets::bare_checkbox(ui, &mut u.enabled, name)
                                                    .on_hover_text(
                                                        u.check_dependency()
                                                            .map(|_| {
                                                                tr("plugins.available").to_string()
                                                            })
                                                            .unwrap_or_else(|e| e.to_string()),
                                                    );
                                                let h = ui.spacing().interact_size.y;
                                                ui.add_sized(
                                                    [pattern_w, h],
                                                    egui::TextEdit::singleline(&mut u.pattern),
                                                )
                                                .labelled_by(pattern);
                                                ui.add_sized(
                                                    [command_w, h],
                                                    egui::TextEdit::singleline(&mut u.command),
                                                )
                                                .labelled_by(command)
                                                .on_hover_text(u.command.as_str());
                                                if widgets::icon_button(
                                                    ui,
                                                    Icon::Close,
                                                    tr("cmd.delete"),
                                                )
                                                .clicked()
                                                {
                                                    remove = Some(i);
                                                }
                                                ui.end_row();
                                            }
                                        });
                                    if let Some(i) = remove {
                                        d.cfg.unpackers.remove(i);
                                    }
                                    if widgets::ghost_icon_button(ui, Icon::Plus, tr("btn.add"))
                                        .clicked()
                                    {
                                        d.cfg.unpackers.push(Unpacker {
                                            enabled: true,
                                            pattern: "*.ext".into(),
                                            command: "tool ${file}".into(),
                                        });
                                    }
                                }
                            }
                        });
                });
            });
            widgets::dialog_footer(ui, |ui| {
                if widgets::primary_button(ui, tr("btn.ok")).clicked() {
                    apply = true;
                    keep = false;
                }
                if widgets::secondary_button(ui, tr("btn.cancel")).clicked() {
                    leave = true;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if widgets::ghost_icon_button(ui, Icon::Undo, tr("btn.defaults")).clicked() {
                        let defaults = Config {
                            light_colors: std::mem::take(&mut d.cfg.light_colors),
                            dark_colors: std::mem::take(&mut d.cfg.dark_colors),
                            previous_theme: d.cfg.previous_theme.take(),
                            // KDE colors go off with the defaults: turned on again, they are
                            // the scheme's own, without the migrated diff colors over them.
                            migrated_accessible_kde: false,
                            recent_paths: std::mem::take(&mut d.cfg.recent_paths),
                            recent_compares: std::mem::take(&mut d.cfg.recent_compares),
                            recent_remotes: std::mem::take(&mut d.cfg.recent_remotes),
                            recent_filters: std::mem::take(&mut d.cfg.recent_filters),
                            session: std::mem::take(&mut d.cfg.session),
                            session_active: d.cfg.session_active,
                            workspaces: std::mem::take(&mut d.cfg.workspaces),
                            rules_migrated: d.cfg.rules_migrated,
                            ..Config::default()
                        };
                        d.cfg = defaults;
                    }
                });
            });
        });
        // Escape closes like Cancel. A click beside a color picker lands on the backdrop and must
        // not drop every edit, so the theme editor ignores that. Escape while a field is focused
        // leaves it first (egui already clears focus; an unread hex code is said rather than the
        // whole edit dropped); a second Escape then closes. Typing is remembered from last
        // frame, because Escape has already cleared focus by the time this runs. The options
        // close with Escape, but not with a click beside them, which would drop their draft,
        // theme edits kept in it included.
        let typing_key = egui::Id::unique("theme_editor_was_typing");
        let was_typing = editing_theme
            && ctx
                .data(|d| d.get_temp::<bool>(typing_key))
                .unwrap_or(false);
        let escape = modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let close =
            leave || (escape && !was_typing) || (!editing_theme && modal.response.should_close());
        if editing_theme {
            let typing = widgets::typing(ctx);
            ctx.data_mut(|d| d.insert_temp(typing_key, typing));
        } else {
            ctx.data_mut(|d| d.remove_temp::<bool>(typing_key));
        }
        if editing_theme && (apply || close) {
            if let Some((tab, original)) = d.theme_return.take() {
                d.tab = tab;
                d.theme = None;
                if !apply {
                    self.cfg.dark_mode = original.dark_mode;
                    d.cfg = original;
                }
                self.options_dlg = Some(d);
                return;
            }
        }
        if close && may_leave_rule_edit(&mut d) {
            keep = false;
        }
        if edit_theme {
            d.theme_return = Some((d.tab, d.cfg.clone()));
            d.tab = OptTab::Theme;
        }
        if export_settings {
            // The Options draft, not only what was last applied.
            let mut cfg = d.cfg.clone();
            cfg.dark_mode = d.original_dark_mode;
            let cfg = self.without_cli_overrides(cfg);
            self.export_settings(cfg);
        }
        if import_settings {
            match self.import_settings() {
                Ok(Some(installed)) => {
                    d.cfg = installed.cfg;
                    d.rule_edit = None;
                    d.rules_renamed.clear();
                    d.rules_touched = true;
                    self.named_filters = filter::load_all_filters();
                    self.cli_options = None;
                    keep = false;
                    apply = true;
                    self.settings_imported(&installed.backup);
                }
                Ok(None) => {}
                Err(err) => self.error(format!("{err:#}")),
            }
        }
        if apply && d.rule_edit.as_ref().is_some_and(RuleEdit::changed) && !save_rule_edit(&mut d) {
            apply = false;
            keep = true;
            d.tab = OptTab::Rules;
        }
        if apply || !keep {
            for (old, new) in std::mem::take(&mut d.rules_renamed) {
                self.rules_renamed(&old, &new);
            }
        }
        if !apply && d.rules_touched && !keep {
            self.rules_changed();
        }
        if apply {
            self.apply_options(d.cfg, d.rules_touched);
        } else if keep {
            self.options_dlg = Some(d);
        } else {
            self.cfg.dark_mode = d.original_dark_mode;
        }
    }

    fn filters_dialog(&mut self, ctx: &egui::Context) {
        if !self.filters_dlg {
            return;
        }
        // Escape closes the dialog before the shortcuts are handled (see `update`).
        let mut open = true;
        let mut reload = false;
        let mut failed = None;
        let mut apply: Option<String> = None;
        let default_filter = Config::default().filter;
        let can_clear = self.cfg.filter != default_filter
            || matches!(self.tabs.get(self.active).map(|t| t.content.view()), Some(Content::Folder(v)) if v.filter_spec != default_filter);
        let title = tr("menu.filters").trim_end_matches(['.', '…']);
        let shown =
            widgets::fixed_dialog_window(ctx, title, widgets::dialog_size::LARGE).show(ctx, |ui| {
                if widgets::dialog_title_info(ui, title) {
                    open = false;
                }
                widgets::dialog_hint(ui, tr("filters.hint"));
                ui.add_space(widgets::SECTION_GAP);
                // Current filter stays visible above the library list.
                let p = pal(ui);
                widgets::dialog_card(ui).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(tr("filters.current"))
                                .size(theme::size::small())
                                .color(p.text_dim),
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&self.cfg.filter)
                                    .font(theme::semibold(theme::size::control())),
                            )
                            .truncate(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::bar_secondary_button_enabled(
                                ui,
                                can_clear,
                                tr("filters.clear"),
                            )
                            .clicked()
                            {
                                apply = Some(default_filter.clone());
                            }
                        });
                    });
                });
                ui.add_space(widgets::SECTION_GAP);
                // Columns sized to what they hold, the description taking the rest, so the
                // striped rows run the width of the dialog.
                let gap = f32::from(theme::space::LG);
                let width_of = |ui: &egui::Ui, text: &str, font: egui::FontId| {
                    ui.fonts_mut(|f| {
                        f.layout_no_wrap(text.to_string(), font, egui::Color32::WHITE)
                            .size()
                            .x
                    })
                };
                let body = egui::FontId::proportional(theme::size::body());
                let sources: Vec<String> = self
                    .named_filters
                    .iter()
                    .map(|f| {
                        f.source
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| tr("filters.builtin").into())
                    })
                    .collect();
                let avail = ui.available_width();
                let name_w = self
                    .named_filters
                    .iter()
                    .map(|f| f.name.as_str())
                    .chain([tr("col.name")])
                    .map(|t| width_of(ui, t, body.clone()))
                    .fold(0.0, f32::max)
                    .min(avail * 0.3);
                let source_w = sources
                    .iter()
                    .map(String::as_str)
                    .chain([tr("filters.source")])
                    .map(|t| width_of(ui, t, body.clone()))
                    .fold(0.0, f32::max)
                    .min(avail * 0.25);
                let use_w = width_of(
                    ui,
                    tr("filters.use"),
                    egui::FontId::proportional(theme::size::small()),
                ) + 2.0 * f32::from(theme::space::CONTROL);
                let desc_w = (avail - name_w - source_w - use_w - 3.0 * gap).max(80.0);
                let cell = |ui: &mut egui::Ui, width: f32, text: egui::RichText| {
                    ui.allocate_ui_with_layout(
                        vec2(width, ui.spacing().interact_size.y),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(width);
                            ui.set_max_width(width);
                            ui.add(egui::Label::new(text).truncate());
                        },
                    );
                };
                egui::Grid::new("filters_grid")
                    .num_columns(4)
                    .striped(true)
                    .spacing([gap, f32::from(theme::space::SM)])
                    .show(ui, |ui| {
                        let head = |t: &str| {
                            egui::RichText::new(t).font(theme::semibold(theme::size::body()))
                        };
                        cell(ui, name_w, head(tr("col.name")));
                        cell(ui, desc_w, head(tr("filters.desc")));
                        cell(ui, source_w, head(tr("filters.source")));
                        cell(ui, use_w, egui::RichText::new(""));
                        ui.end_row();
                        for (f, source) in self.named_filters.iter().zip(&sources) {
                            cell(ui, name_w, egui::RichText::new(&f.name));
                            cell(ui, desc_w, egui::RichText::new(&f.desc));
                            cell(ui, source_w, egui::RichText::new(source));
                            ui.allocate_ui_with_layout(
                                vec2(use_w, ui.spacing().interact_size.y),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    if widgets::compact_button(ui, tr("filters.use")).clicked() {
                                        apply = Some(format!("{FLT_PREFIX}{}", f.name));
                                    }
                                },
                            );
                            ui.end_row();
                        }
                    });
                ui.add_space(widgets::SECTION_GAP);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = theme::space::MD as f32;
                    if widgets::bar_secondary_button(ui, tr("filters.new")).clicked() {
                        if let Some(dir) = crate::config::config_dir().map(|d| d.join("Filters")) {
                            let mut k = 1;
                            let mut path = dir.join("MyFilter.flt");
                            while path.exists() {
                                k += 1;
                                path = dir.join(format!("MyFilter{k}.flt"));
                            }
                            let text = filter::FLT_TEMPLATE
                                .replace("My Filter", &format!("My Filter {k}"));
                            let written = std::fs::create_dir_all(&dir)
                                .and_then(|()| std::fs::write(&path, text));
                            match written {
                                Ok(()) => {
                                    #[cfg(windows)]
                                    let _ =
                                        std::process::Command::new("notepad").arg(&path).spawn();
                                    reload = true;
                                }
                                Err(e) => failed = Some(format!("{}: {e}", path.display())),
                            }
                        }
                    }
                    if widgets::bar_secondary_button(ui, tr("filters.open_folder")).clicked() {
                        if let Some(dir) = crate::config::config_dir().map(|d| d.join("Filters")) {
                            failed = open_folder(&dir).err();
                        }
                    }
                    if widgets::bar_secondary_button(ui, tr("filters.reload")).clicked() {
                        reload = true;
                    }
                });
                widgets::dialog_footer(ui, |ui| {
                    if widgets::secondary_button(ui, tr("btn.close")).clicked() {
                        open = false;
                    }
                });
            });
        // A press in the dialog makes Escape its own again; one anywhere else gives the key to
        // what was pressed (see `filters_active`).
        if let (Some(shown), Some(at)) = (
            shown,
            ctx.input(|i| i.pointer.press_origin().filter(|_| i.pointer.any_pressed())),
        ) {
            self.filters_active = shown.response.rect.contains(at);
        }
        if reload {
            self.named_filters = filter::load_all_filters();
        }
        if let Some(e) = failed {
            self.error(e);
        }
        if let Some(spec) = apply {
            self.cfg.filter = spec;
            if let Some(d) = &mut self.open_dlg {
                d.filter = self.cfg.filter.clone();
            }
            if let Some(Content::Folder(v)) =
                self.tabs.get_mut(self.active).map(|t| t.content.view_mut())
            {
                v.filter_spec = self.cfg.filter.clone();
                v.refresh(&self.cfg, &self.named_filters);
            }
        }
        self.filters_dlg = open;
    }

    fn patch_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.patch_dlg.take() else {
            return;
        };
        let mut keep = true;
        let mut go = false;
        let modal = widgets::modal(ctx, egui::Id::unique("patch_dialog")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
            let keys = widgets::DialogKeys::begin(ui);
            let moved = keys.moved();
            if widgets::dialog_title(ui, tr("menu.patch").trim_end_matches(['.', '…'])) {
                keep = false;
            }
            let mut path_r = None;
            egui::Grid::new("patch_grid")
                .num_columns(2)
                .spacing(widgets::FORM_SPACING)
                .show(ui, |ui| {
                    let caption = ui.label(tr("patch.output")).id;
                    widgets::button_row(ui, |ui| {
                        path_r = Some(
                            ui.add(
                                egui::TextEdit::singleline(&mut d.path)
                                    .desired_width(ui.available_width() - 40.0),
                            )
                            .labelled_by(caption),
                        );
                        if widgets::icon_button(ui, Icon::Folder, tr("dlg.save_as")).clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .add_filter("Patch", &["patch", "diff"])
                                .set_file_name("changes.patch")
                                .ask_save()
                            {
                                d.path = p.display().to_string();
                            }
                        }
                    });
                    ui.end_row();
                    ui.label(tr("patch.format"));
                    widgets::segmented(
                        ui,
                        &mut d.style,
                        &[
                            (PatchStyle::Normal, tr("patch.normal")),
                            (PatchStyle::Context, tr("patch.context")),
                            (PatchStyle::Unified, tr("patch.unified")),
                        ],
                    );
                    ui.end_row();
                    ui.label(tr("patch.context_lines"));
                    widgets::unlabeled_slider(
                        ui,
                        tr("patch.context_lines"),
                        &mut d.context,
                        0..=20,
                    );
                    ui.end_row();
                });
            let mut ok_r = None;
            let mut cancel_r = None;
            widgets::dialog_footer(ui, |ui| {
                let ok = widgets::primary_button(ui, tr("btn.ok"));
                if ok.clicked()
                    || (!moved
                        && path_r.as_ref().is_some_and(|r| r.lost_focus())
                        && ui.input(|i| i.key_pressed(Key::Enter)))
                {
                    go = true;
                }
                let cancel = widgets::secondary_button(ui, tr("btn.cancel"));
                if cancel.clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    keep = false;
                }
                ok_r = Some(ok);
                cancel_r = Some(cancel);
            });
            if let (Some(path), Some(ok), Some(cancel)) =
                (path_r.as_ref(), ok_r.as_ref(), cancel_r.as_ref())
            {
                keys.end(ui.ctx(), &[path, ok, cancel]);
            }
        });
        if modal.should_close() {
            keep = false;
        }
        if go {
            self.cfg.patch_style = d.style;
            self.cfg.patch_context = d.context;
            // A folder's patch leaves out the files that cannot be written as text, and names
            // them, rather than saving nothing.
            let mut left_out = Vec::new();
            let text = match self.tabs.get(self.active).map(|t| t.content.view()) {
                Some(Content::Text(v)) => v.make_patch(d.style, d.context),
                Some(Content::Folder(v)) if v.n() == 2 => {
                    let patch = v.make_patch(d.style, d.context);
                    left_out = patch.left_out;
                    Ok(Some(patch.text))
                }
                _ => Ok(None),
            };
            let files = left_out
                .iter()
                .map(|l| format!("• {}: {}", l.file, l.why))
                .collect::<Vec<_>>()
                .join("\n");
            match text {
                Err(e) => self.error(e),
                Ok(None) => self.error(tr("msg.patch_two_way")),
                Ok(Some(_)) if d.path.trim().is_empty() => self.patch_dlg = Some(d),
                // Nothing to write but what was left out: no empty file is saved.
                Ok(Some(t)) if t.is_empty() && !left_out.is_empty() => {
                    self.error(trf("msg.patch_nothing_written", &[("files", files)]))
                }
                Ok(Some(t)) => {
                    let path = Path::new(d.path.trim());
                    match crate::core::fsutil::write_atomic_with(path, t.as_bytes(), false) {
                        Ok(()) if left_out.is_empty() => {
                            self.notify(trf("msg.saved", &[("file", d.path.clone())]));
                        }
                        Ok(()) => {
                            let said = trf(
                                "msg.patch_left_out",
                                &[
                                    ("file", d.path.clone()),
                                    ("n", left_out.len().to_string()),
                                    ("files", files),
                                ],
                            );
                            // Pictures and documents are in no text patch, as on the command
                            // line, where they are a note: a warning only when the changes of
                            // a text file are missing.
                            if left_out.iter().any(|l| !l.binary) {
                                self.warn(said);
                            } else {
                                self.notify(said);
                            }
                        }
                        Err(e) => self.error(format!("{e:#}")),
                    }
                }
            }
        } else if keep {
            self.patch_dlg = Some(d);
        }
    }

    fn prompts(&mut self, ctx: &egui::Context) {
        let Some(p) = self.prompt.take() else { return };
        let mut keep = true;
        match &p {
            Prompt::CloseTab(id) | Prompt::SwitchFile(id, ..) => {
                let Some(i) = self.tabs.iter().position(|t| t.id == *id) else {
                    if matches!(p, Prompt::CloseTab(_)) {
                        self.ask_next_close();
                    }
                    return;
                };
                let finish = |app: &mut Self| match p {
                    Prompt::SwitchFile(_, forward, conflicts) => {
                        app.switch_file(i, forward, conflicts)
                    }
                    _ => app.close_tab(i, true),
                };
                let title = self.tabs.get(i).map(|t| t.title()).unwrap_or_default();
                let mut action = 0;
                let modal = widgets::modal(ctx, egui::Id::unique("close_tab")).show(ctx, |ui| {
                    widgets::fixed_dialog(ui, widgets::dialog_size::SMALL);
                    widgets::dialog_heading(ui, tr("dlg.unsaved"));
                    ui.label(trf("msg.save_changes", &[("name", title)]));
                    widgets::dialog_footer(ui, |ui| {
                        if widgets::primary_button(ui, tr("btn.save")).clicked() {
                            action = 1;
                        }
                        if widgets::danger_button(ui, tr("btn.discard")).clicked() {
                            action = 2;
                        }
                        if widgets::secondary_button(ui, tr("btn.cancel")).clicked() {
                            action = 3;
                        }
                    });
                });
                if action == 0 && modal.should_close() {
                    action = 3;
                }
                let queued = matches!(p, Prompt::CloseTab(_));
                match action {
                    1 => {
                        keep = false;
                        let id = self.tabs[i].id;
                        match self.tabs[i].save() {
                            Ok(()) => {
                                let errors = self.after_save(&[id]);
                                if !errors.is_empty() {
                                    self.close_queue.clear();
                                    self.error(errors.join("\n"));
                                } else if self.after_uploads(p, queued) {
                                    // Closed once its uploads succeed; see `upload_dialog`.
                                } else if !self.tabs[i].is_modified() {
                                    finish(self);
                                    if queued {
                                        self.ask_next_close();
                                    }
                                } else {
                                    self.close_queue.clear();
                                }
                            }
                            Err(e) => {
                                self.close_queue.clear();
                                // What was written is uploaded even so.
                                let mut errors = vec![e.to_string()];
                                errors.extend(self.after_save(&[id]));
                                self.error(errors.join("\n"));
                            }
                        }
                    }
                    2 => {
                        keep = false;
                        finish(self);
                        if queued {
                            self.ask_next_close();
                        }
                    }
                    3 => {
                        keep = false;
                        self.close_queue.clear();
                    }
                    _ => {}
                }
            }
            Prompt::Exit => {
                let mut action = 0;
                let modal = widgets::modal(ctx, egui::Id::unique("exit")).show(ctx, |ui| {
                    widgets::fixed_dialog(ui, widgets::dialog_size::SMALL);
                    widgets::dialog_heading(ui, tr("dlg.unsaved"));
                    ui.label(tr("msg.exit_unsaved"));
                    widgets::dialog_footer(ui, |ui| {
                        if widgets::primary_button(ui, tr("btn.save_all")).clicked() {
                            action = 1;
                        }
                        if widgets::danger_button(ui, tr("btn.discard")).clicked() {
                            action = 2;
                        }
                        if widgets::secondary_button(ui, tr("btn.cancel")).clicked() {
                            action = 3;
                        }
                    });
                });
                if action == 0 && modal.should_close() {
                    action = 3;
                }
                match action {
                    1 => {
                        keep = false;
                        let mut err = None;
                        let mut saved = Vec::new();
                        for i in 0..self.tabs.len() {
                            // An unmodified tab has nothing to save. A 3-way result that was
                            // never edited can still be finalized, and that save asks before
                            // it replaces an input: quitting must not start that question.
                            if !self.tabs[i].is_modified() {
                                continue;
                            }
                            if let Err(e) = self.tabs[i].save() {
                                err = Some(e.to_string());
                                self.active = i;
                            }
                            // What was written is uploaded even when another side failed.
                            saved.push(self.tabs[i].id);
                        }
                        if let Some(e) = self.after_save(&saved).into_iter().next() {
                            err = Some(e);
                        }
                        match err {
                            Some(e) => self.error(e),
                            None if self.after_uploads(Prompt::Exit, false) => {}
                            None => {
                                if !self.tabs.iter().any(|t| t.is_modified()) {
                                    self.allow_close = true;
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                            }
                        }
                    }
                    2 => {
                        keep = false;
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    3 => keep = false,
                    _ => {}
                }
            }
        }
        if keep && self.prompt.is_none() {
            self.prompt = Some(p);
        }
    }

    /// Non-blocking notifications stacked above the status bar, newest at the bottom.
    fn toasts_ui(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let p = theme::palette(self.cfg.dark_mode);
        let now = ctx.input(|i| i.time);
        let mut close: Option<usize> = None;
        let mut undo: Option<ToastUndo> = None;
        let mut go_tab: Option<u64> = None;
        let screen = ctx.content_rect();
        let mut bottom = screen.bottom() - 40.0;
        for i in (0..self.toasts.len()).rev() {
            let t = &mut self.toasts[i];
            let shown = *t.shown.get_or_insert(now);
            let age = now - shown;
            let life = if t.undo.is_some() || t.action.is_some() {
                UNDO_TOAST_SECS
            } else {
                TOAST_SECS
            };
            // Errors and warnings stay until they are closed.
            let stays = t.error || t.warning;
            let alpha = if stays {
                1.0
            } else {
                ((life - age) / 0.3).clamp(0.0, 1.0) as f32
            };
            let accent = if t.error {
                p.danger
            } else if t.warning {
                p.warning
            } else {
                p.success
            };
            let area = egui::Area::new(egui::Id::unique(("toast", i)))
                .order(egui::Order::Tooltip)
                .pivot(Align2::RIGHT_BOTTOM)
                .fixed_pos(egui::pos2(screen.right() - 16.0, bottom))
                .show(ctx, |ui| {
                    ui.set_opacity(alpha);
                    egui::Frame::new()
                        .fill(p.menu_background)
                        .stroke(Stroke::new(1.0_f32, p.border_strong))
                        .corner_radius(theme::radius::LG)
                        .shadow(ctx.global_style().visuals.popup_shadow)
                        .inner_margin(Margin {
                            left: 12,
                            right: 6,
                            top: 8,
                            bottom: 8,
                        })
                        .show(ui, |ui| {
                            ui.set_max_width(420.0);
                            // Centered on its buttons, which are taller than its text.
                            widgets::button_row(ui, |ui| {
                                if stays {
                                    widgets::inline_icon(ui, Icon::Warning, accent);
                                } else {
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                                    ui.painter().circle_filled(r.center(), 4.0, accent);
                                }
                                let said = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&t.text).size(theme::size::control()),
                                    )
                                    .wrap(),
                                );
                                // Errors and warnings are read out at once, others in turn.
                                widgets::announce(ui, &said, stays);
                                if let Some(ToastAction::GoToTab { id, label }) = &t.action {
                                    if widgets::ghost_button_named(ui, label, label).clicked() {
                                        go_tab = Some(*id);
                                        close = Some(i);
                                    }
                                }
                                if t.undo.is_some()
                                    && widgets::ghost_icon_button(ui, Icon::Undo, tr("cmd.undo"))
                                        .clicked()
                                {
                                    undo = t.undo.clone();
                                    close = Some(i);
                                }
                                if widgets::icon_button(ui, Icon::Close, tr("btn.close")).clicked()
                                {
                                    close = Some(i);
                                }
                            });
                        });
                });
            let hovered = area.response.contains_pointer();
            if hovered {
                t.shown = Some(now);
            } else if !stays && age >= life {
                close = close.or(Some(i));
            }
            bottom = area.response.rect.top() - 8.0;
        }
        if let Some(i) = close {
            self.toasts.remove(i);
        }
        match undo {
            Some(ToastUndo::Tab(id)) => {
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                    match t.content.view_mut() {
                        Content::Text(v) => v.undo(),
                        Content::Binary(v) => v.undo_bulk_edit(),
                        _ => {}
                    }
                }
            }
            Some(ToastUndo::Recent(cleared)) => self.cfg.restore_recent_compares(cleared),
            Some(ToastUndo::Workspace(at, w))
                if !self.cfg.workspaces.iter().any(|o| o.is_named(&w.name)) =>
            {
                let at = at.min(self.cfg.workspaces.len());
                self.cfg.workspaces.insert(at, w);
            }
            Some(ToastUndo::Workspace(..)) | None => {}
        }
        if let Some(id) = go_tab {
            if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                self.activate_tab(i);
            }
        }
        if self.toasts.iter().any(|t| !t.error && !t.warning) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        if self.about && about::show(ctx) {
            self.about = false;
        }
        if self.help {
            let focus = self.tabs.get(self.active).map(|t| match t.content.view() {
                Content::Text(_) => help::HelpFocus::Text,
                Content::Diffs(_) => help::HelpFocus::Diffs,
                Content::Folder(_) | Content::RemoteFolder(_) => help::HelpFocus::Folder,
                Content::Binary(_) => help::HelpFocus::Binary,
                Content::Image(_) => help::HelpFocus::Image,
                Content::Web(_) => help::HelpFocus::Web,
            });
            if help::show(ctx, crate::config::config_path().as_deref(), focus) {
                self.help = false;
            }
        }
    }

    /// Whether something in front takes no dropped files: they are then ignored.
    fn drops_busy(&self) -> bool {
        self.prompt.is_some()
            || self.sync_recovery.is_some()
            || self.operation_history.is_some()
            || self.patch_dlg.is_some()
            || self.stats_dlg.is_some()
            || self.diagnostics_dlg.is_some()
            || self.git_dlg.is_some()
            || self.revisions_dlg.is_some()
            || self.revisions_load.is_some()
            || self.rule_dlg.is_some()
            || self.palette.is_some()
            || self.help
            || self.about
            || matches!(
                self.tabs.get(self.active).map(|t| t.content.view()),
                Some(Content::Folder(v)) if v.has_dialog()
            )
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if dropped.is_empty() || self.drops_busy() {
            return;
        }
        // One rules file is imported, as are any dropped on the options; more are compared.
        let import = self.options_dlg.is_some() || dropped.len() == 1;
        let (rule_files, dropped): (Vec<PathBuf>, Vec<PathBuf>) = dropped
            .into_iter()
            .partition(|p| import && rules::is_rules_file(p));
        if !rule_files.is_empty() {
            let (msg, failed) = import_rules(&rule_files);
            if failed {
                self.error(msg);
            } else {
                self.notify(msg);
            }
            if let Some(d) = &mut self.options_dlg {
                d.rule_sets = rules::list();
                d.rules_touched = true;
            } else {
                self.rules_changed();
            }
        }
        if dropped.is_empty() || self.options_dlg.is_some() {
            return;
        }
        if let Some(d) = &mut self.open_dlg {
            let slots: Vec<usize> = if d.three_way {
                vec![0, 1, 2]
            } else {
                vec![0, 2]
            };
            let mut it = dropped.iter();
            for s in slots.iter() {
                if d.paths[*s].trim().is_empty() {
                    if let Some(p) = it.next() {
                        d.paths[*s] = p.display().to_string();
                    }
                }
            }
            return;
        }
        // One file dropped on the start page goes in the field it was dropped on, or the
        // first empty one.
        if self.tabs.is_empty() && dropped.len() == 1 && !opens_alone(&dropped[0]) {
            if let Some(s) = self.start_drop_slot(self.start_drop_pointer) {
                let path = dropped[0].display().to_string();
                self.start_fill(s, path);
                return;
            }
        }
        if dropped.len() >= 2 {
            // More than three are refused with a message rather than some silently left out.
            self.open(OpenRequest {
                paths: dropped,
                ..Default::default()
            });
        } else {
            self.open(OpenRequest {
                paths: dropped,
                ..Default::default()
            });
        }
    }
}

/// The shortest time between two frames: `input` for a frame that answers a key, the mouse or
/// the one after it, `idle` for the others, such as a spinner turning or a check on work done
/// on another thread.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameFloor {
    input: std::time::Duration,
    idle: std::time::Duration,
}

impl FrameFloor {
    /// The floor for a frame that answers input (`input`) or not.
    fn of(self, input: bool) -> std::time::Duration {
        if input {
            self.input
        } else {
            self.idle
        }
    }
}

/// The shortest time between two frames with OpenGL named `renderer`, on a display sent across
/// the network (`remote`, see [`remote_x11`]) or not: [`REMOTE_FRAME_FLOOR`] on a remote
/// display, [`SOFTWARE_FRAME_FLOOR`] when OpenGL draws in software (see [`software_renderer`]),
/// none otherwise.
fn frame_floor(renderer: &str, remote: bool) -> Option<FrameFloor> {
    if remote {
        Some(REMOTE_FRAME_FLOOR)
    } else {
        software_renderer(renderer).then_some(SOFTWARE_FRAME_FLOOR)
    }
}

/// The shortest time between two frames on an X11 display sent across the network. Each frame
/// is the whole window, megabytes of pixels when OpenGL draws in software, so a key's press,
/// its release and the change of the modifiers held share a frame rather than each sending one:
/// a tenth of a second, and a quarter of one for frames no input asked for, four turns of a
/// spinner a second rather than ten.
const REMOTE_FRAME_FLOOR: FrameFloor = FrameFloor {
    input: std::time::Duration::from_millis(100),
    idle: std::time::Duration::from_millis(250),
};

/// The shortest time between two frames drawn in software on this computer, where there may
/// be no vsync to wait for: one frame at 60 Hz, and one at 30 Hz for frames no input asked for.
const SOFTWARE_FRAME_FLOOR: FrameFloor = FrameFloor {
    input: std::time::Duration::from_micros(16_667),
    idle: std::time::Duration::from_micros(33_333),
};

/// Whether the window goes to an X server across the network: `display` (`DISPLAY`) names a
/// host, such as `localhost:10.0` where `ssh -X` and `ssh -Y` forward it, or another computer's
/// address, rather than `:0`, a local server's socket. That holds outside the SSH session too,
/// as under `sudo`, which keeps `DISPLAY` but not `SSH_CONNECTION`. Not with `wayland`
/// (`WAYLAND_DISPLAY`) set, where the window is a Wayland one, nor in WSL (`wsl`) outside an
/// SSH session (`ssh`), where an X server on Windows, such as VcXsrv, is named by its address.
fn remote_x11(display: Option<&str>, wayland: Option<&str>, wsl: bool, ssh: bool) -> bool {
    if (wsl && !ssh) || wayland.is_some_and(|w| !w.is_empty()) {
        return false;
    }
    display
        .and_then(|d| d.rsplit_once(':'))
        .is_some_and(|(host, _)| !host.is_empty() && host != "unix")
}

/// Whether this Linux runs in WSL, told by its kernel's release (`5.15.167.4-microsoft-standard-WSL2`,
/// say): `sudo` drops `WSL_DISTRO_NAME` and `WSL_INTEROP` but keeps `DISPLAY`.
fn wsl_kernel() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|release| wsl_release(&release))
}

/// Whether the kernel release `release` is WSL's.
fn wsl_release(release: &str) -> bool {
    release.to_ascii_lowercase().contains("microsoft")
}

/// [`remote_x11`] for this process's environment; never on Windows or macOS.
fn remote_x11_here() -> bool {
    if !cfg!(all(unix, not(target_os = "macos"))) {
        return false;
    }
    let var = |name| std::env::var(name).ok();
    remote_x11(
        var("DISPLAY").as_deref(),
        var("WAYLAND_DISPLAY").as_deref(),
        var("WSL_DISTRO_NAME").is_some() || var("WSL_INTEROP").is_some() || wsl_kernel(),
        var("SSH_CONNECTION").is_some() || var("SSH_CLIENT").is_some(),
    )
}

/// How long to wait before a frame `since_last` after the one before and `since_last_input`
/// after the last one that answered input, to keep frames `floor` apart. A frame that answers
/// input (`input`) is kept [`FrameFloor::input`] from the last such frame only, not from a
/// spinner's frame in between: a key pressed while that frame waited is then drawn as soon as
/// that frame is, rather than after a second wait. Other frames are kept [`FrameFloor::idle`]
/// from any frame.
fn frame_wait(
    floor: FrameFloor,
    input: bool,
    since_last: Option<std::time::Duration>,
    since_last_input: Option<std::time::Duration>,
) -> Option<std::time::Duration> {
    let since = if input { since_last_input } else { since_last };
    frame_pause(Some(floor.of(input)), since)
}

/// How long to wait before a frame `since_last` after the one before, to keep them `floor`
/// apart; nothing without a floor, for the first frame, or once that long has passed.
fn frame_pause(
    floor: Option<std::time::Duration>,
    since_last: Option<std::time::Duration>,
) -> Option<std::time::Duration> {
    let (floor, since_last) = (floor?, since_last?);
    (since_last < floor).then(|| floor - since_last)
}

/// Whether OpenGL named `renderer` (its `GL_RENDERER`) draws in software: Mesa's llvmpipe,
/// softpipe or swrast, as in a virtual machine, over a remote desktop or with
/// `LIBGL_ALWAYS_SOFTWARE`.
fn software_renderer(renderer: &str) -> bool {
    let renderer = renderer.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swrast"]
        .iter()
        .any(|name| renderer.contains(name))
}

impl eframe::App for OxideMergeApp {
    /// A report still being written is finished before the program ends, which would cut it.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some((_, rx)) = self.report_job.take() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(30));
        }
        self.take_theme_edits();
        if self.cfg != self.saved_cfg {
            self.merge_saved_workspaces();
            let _ = self.stored_cfg().save();
        }
        // A normal exit leaves nothing to recover. The lock goes first: a file held open
        // cannot be deleted on Windows.
        if let Some(dir) = self.recovery_dir.clone() {
            self.recovery_lock = None;
            self.recovery_writer
                .remove_now(dir.join(&self.recovery_name), true);
        }
        crate::perf_monitor::flush_on_exit();
    }

    /// Takes Ctrl+Tab before egui sees it: egui moves the keyboard focus on Tab whatever the
    /// modifiers, which would leave a button focused and the view's keys off.
    ///
    /// Also notes whether the frame answers input, which [`FrameFloor`] paces apart from others.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.screenshot.is_some() || self.smoke.is_some() {
            // Ignore the desktop pointer so it cannot leave hover highlights in a capture.
            // The screenshot plugin adds scripted clicks later, inside egui's input hook.
            raw.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::PointerMoved(_)
                        | egui::Event::MouseMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::PointerGone
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::Touch { .. }
                )
            });
            // Clear any prior hover every frame unless a scripted click is in flight
            // (PointerGone before that click would drop its position) or a `hover:` step
            // holds the pointer for a tooltip. Filtering moves alone leaves the last position
            // in egui, so a real cursor would tint rows/buttons.
            let scripting = ctx
                .with_plugin(|p: &mut super::screenshot_steps::StepPlugin| {
                    p.clicking() || p.hovering()
                })
                .unwrap_or(false);
            if !scripting {
                raw.events.push(egui::Event::PointerGone);
            }
        }
        if self.screenshot.is_some() {
            // A picture is of the window in use, whichever window has the keyboard, and what is
            // typed meanwhile is not for it: the steps' own keys come later too.
            raw.focused = true;
            raw.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::WindowFocused(false)
                        | egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Ime(_)
                )
            });
        }
        self.input_frame = !raw.events.is_empty()
            || !raw.dropped_files.is_empty()
            || !raw.hovered_files.is_empty();
        raw.events.retain(|e| match e {
            egui::Event::Key {
                key: egui::Key::Tab,
                pressed,
                modifiers,
                ..
            } if modifiers.ctrl => {
                if *pressed {
                    self.tab_keys.push(if modifiers.shift {
                        Cmd::PrevTab
                    } else {
                        Cmd::NextTab
                    });
                }
                false
            }
            _ => true,
        });
    }

    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        push_window_pin(root.ctx());
        self.scale_watch.follow(root.ctx(), frame);
        // Drawn in software, a window may have no vsync (Mesa before 21 cannot set it), and an
        // animation such as a spinner, which asks for the next frame at once, would then draw
        // as fast as the processor allows. Frames are kept apart there, and further apart on a
        // display sent across the network (`ssh -X`); see [`FrameFloor`] and [`frame_wait`]. The
        // frame after one that answers input is paced as that one, as work a key starts may take
        // two frames.
        let floor = *self.frame_floor.get_or_insert_with(|| {
            use eframe::glow::HasContext;
            let renderer = frame
                .gl()
                // SAFETY: eframe's GL context is current while `ui` runs, and RENDERER is a
                // string parameter every context has.
                .map(|gl| unsafe { gl.get_parameter_string(eframe::glow::RENDERER) });
            frame_floor(renderer.as_deref().unwrap_or(""), remote_x11_here())
        });
        // egui runs `ui` again within the same frame when a layout asks for another pass (a grid
        // shown for the first time, say); that pass is no new frame, so it does not wait again.
        let pass0 = root.ctx().current_pass_index() == 0;
        if let (Some(floor), true) = (floor, pass0) {
            let input =
                std::mem::replace(&mut self.after_input, self.input_frame) || self.input_frame;
            let since = |t: Option<std::time::Instant>| t.map(|t| t.elapsed());
            let wait = frame_wait(
                floor,
                input,
                since(self.last_frame),
                since(self.last_input_frame),
            );
            if let Some(pause) = wait {
                std::thread::sleep(pause);
            }
            let started = std::time::Instant::now();
            self.last_frame = Some(started);
            if input {
                self.last_input_frame = Some(started);
            }
        }
        // After pacing so sleep is not counted as UI work.
        if pass0 {
            crate::perf_monitor::frame_begin();
        }
        let ctx = &root.ctx().clone();
        if pass0 {
            widgets::note_start_focus(ctx);
        }
        // While the Options dialog is open, its theme mode, KDE setting, colors and language are
        // shown, so theme editor changes and a language pick are seen at once, and Cancel restores
        // the previous appearance and language.
        let (mode, kde_on) = match &self.options_dlg {
            Some(d) => (d.cfg.theme, d.cfg.kde_colors),
            None => (self.cfg.theme, self.cfg.kde_colors),
        };
        self.cfg.dark_mode = match mode {
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
            ThemeMode::System => ctx.system_theme().map_or_else(
                || {
                    self.options_dlg
                        .as_ref()
                        .map_or(self.cfg.dark_mode, |d| d.original_dark_mode)
                },
                |t| t == egui::Theme::Dark,
            ),
        };
        self.follow_kde(ctx, kde_on);
        // The KDE Plasma color scheme says whether it is light or dark.
        if let Some((_, Some(kde))) = &self.kde {
            self.cfg.dark_mode = kde.dark.is_some();
        }
        if let Some(d) = &mut self.options_dlg {
            d.cfg.dark_mode = self.cfg.dark_mode;
        }
        let shown = self.options_dlg.as_ref().map_or(&self.cfg, |d| &d.cfg);
        let mut look = (shown.dark_mode, theme::Look::of(shown));
        let (ui_px, families) = (shown.ui_px(), shown.font_families());
        // Drawn in software or sent across the network, every frame of an animation costs a
        // full window drawn by the processor or sent as pixels: a jump to a difference far away
        // scrolls there over a dozen frames and can take seconds. Motion is reduced there, so
        // the jump takes one frame.
        look.1.reduce_motion |= floor.is_some();
        // The KDE scheme's colors stand in for those of its appearance; the colors of the
        // settings stay as set, used when it is not.
        let kde = match &self.kde {
            Some((_, Some(kde))) => Some(kde),
            _ => None,
        };
        let overlaid = shown.kde_colors && shown.migrated_accessible_kde && kde.is_some();
        let stamp = self.kde.as_ref().map(|(when, _)| *when);
        if overlaid
            && !self.kde_overlay.as_ref().is_some_and(|o| {
                o.stamp == stamp && o.own.0 == shown.light_colors && o.own.1 == shown.dark_colors
            })
        {
            let (light, dark) = theme_import::shown_themes(shown, kde);
            self.kde_overlay = Some(KdeOverlay {
                stamp,
                own: (shown.light_colors.clone(), shown.dark_colors.clone()),
                shown: (light.into_owned(), dark.into_owned()),
            });
        }
        let (light, dark) = match self.kde_overlay.as_ref().filter(|_| overlaid) {
            Some(o) => (
                std::borrow::Cow::Borrowed(&o.shown.0),
                std::borrow::Cow::Borrowed(&o.shown.1),
            ),
            None => theme_import::shown_themes(shown, kde),
        };
        let (light, dark) = (light.as_ref(), dark.as_ref());
        let colors_changed = self
            .applied_colors
            .as_ref()
            .is_none_or(|(l, d)| l != light || d != dark);
        if colors_changed {
            theme::set_custom(light, dark);
            self.applied_colors = Some((light.clone(), dark.clone()));
        }
        let size_changed = self.applied_ui_px != Some(ui_px);
        if size_changed {
            theme::set_ui_px(ui_px);
            self.applied_ui_px = Some(ui_px);
        }
        // The smallest window grows with the interface font, but not past the screen.
        let min_window = theme::min_window_on(ctx.input(|i| i.viewport().monitor_size));
        if self.applied_min_window != Some(min_window) {
            self.applied_min_window = Some(min_window);
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min_window));
        }
        if self.visuals_dark != Some(look) || colors_changed || size_changed {
            self.visuals_dark = Some(look);
            theme::apply(ctx, look.0, look.1);
        }
        // While Options is open, its language is shown at once; Cancel leaves the saved one.
        let language = self
            .options_dlg
            .as_ref()
            .map_or(&self.cfg.language, |d| &d.cfg.language);
        if &self.applied_lang != language {
            i18n::set_language(language);
            self.applied_lang = language.clone();
        }
        // Fonts installed or removed while running may be the ones chosen.
        let generation = crate::ui::system_fonts::generation();
        if self.font_lang != i18n::current_language()
            || self.applied_families != families
            || self.font_generation != generation
        {
            self.font_lang = i18n::current_language().to_string();
            self.font_generation = generation;
            fonts::setup_with(ctx, &self.font_lang, &families);
            self.applied_families = families;
        }
        // Reports take the fonts of the settings, not those of an Options draft.
        let saved_families = self.cfg.chosen_families();
        if self.document_families != saved_families {
            fonts::set_document_families(&saved_families);
            self.document_families = saved_families;
        }

        self.pass_on();
        let unsaved = self.tabs.iter().any(|t| t.is_modified());
        // Ending the program part way would leave a synchronization to recover next time.
        let syncing = self.sync_recovery.as_ref().is_some_and(|r| r.busy())
            || self.operation_history.as_ref().is_some_and(|h| h.busy())
            || self
                .run_job
                .as_ref()
                .is_some_and(|r| r.is_running() && r.changes_folders())
            || self
                .tabs
                .iter()
                .any(|t| matches!(t.content.view(), Content::Folder(f) if f.syncing()));
        // Quitting (⌘Q, the Dock, logging out) turns into a close request, which a sync
        // refuses below and unsaved changes ask about. Automated screenshot/smoke closes set
        // `allow_close` and must not be cancelled, or the process can sit open forever.
        #[cfg(target_os = "macos")]
        crate::ui::macos::set_guarded(
            (unsaved && !self.allow_close) || (syncing && !self.allow_close),
        );
        if ctx.input(|i| i.viewport().close_requested()) && syncing && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_queue.clear();
            self.notify(tr("folder_sync.wait_to_close"));
        } else if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && unsaved {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_queue.clear();
            self.prompt = Some(Prompt::Exit);
        }
        if let Some(at) = self.screenshot_closing {
            if at.elapsed() >= SCREENSHOT_CLOSE_GRACE {
                // Close was ignored or cancelled; documentation captures must still end.
                // Tests drive the window without a real OS close, so they must not exit the process.
                if cfg!(test) {
                    self.screenshot_closing = None;
                } else {
                    std::process::exit(if screenshot_failed() { 2 } else { 0 });
                }
            }
            ctx.request_repaint();
        }

        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused {
            // Toasts that appeared while away start their time when the user is back.
            for t in &mut self.toasts {
                t.shown = None;
            }
            for t in &mut self.tabs {
                if let Content::Text(v) = &mut t.content {
                    v.check_disk();
                }
            }
        }
        self.was_focused = focused;

        let start_file_drag = self.tabs.is_empty()
            && self.open_dlg.is_none()
            && self.options_dlg.is_none()
            && !self.drops_busy()
            && ctx.input(|i| i.raw.hovered_files.len() == 1 || i.raw.dropped_files.len() == 1);
        self.start_drop_pointer = start_file_drag.then(|| drop_pointer(ctx, frame)).flatten();
        self.handle_drops(ctx);
        let modal = self.prompt.is_some()
            || self.sync_recovery.is_some()
            || self.operation_history.is_some()
            || self.open_dlg.is_some()
            || self.options_dlg.is_some()
            || self.patch_dlg.is_some()
            || self.stats_dlg.is_some()
            || self.diagnostics_dlg.is_some()
            || self.git_dlg.is_some()
            || self.revisions_dlg.is_some()
            || self.revisions_load.is_some()
            || self.rule_dlg.is_some()
            || self.save_job.is_some()
            || self.run_job.is_some()
            || self.rev_load.is_some()
            || self.remote_dlg.is_some()
            || self.remote_load.is_some()
            || self.host_prompt.is_some()
            || self.ask.is_some()
            || self.archive_password.is_some()
            || self.repack.is_some()
            || self.upload.is_some()
            || self.reload_prompt.is_some()
            || self.reload.is_some()
            || self.workspace_save_dlg.is_some()
            || self.manage_workspaces
            || self.help
            || self.about
            || self.switch_tabs
            || self.palette.is_some()
            || self.recovery_offer.is_some()
            || matches!(
                self.tabs.get(self.active).map(|t| t.content.view()),
                Some(Content::Folder(v)) if v.has_dialog()
            );
        widgets::set_modal_open(ctx, modal);
        // A menu or other popup gives the focus back as a dialog does.
        let popup = egui::Popup::is_any_open(ctx);
        // Filters floats beside the views, which keep their keys while it is open; Escape is
        // its own, before the shortcuts would close the tab behind it, while it was last
        // clicked in, unless a menu, a dialog above it or a field being typed in is the one
        // Escape is for.
        if self.filters_dlg
            && self.filters_active
            && !modal
            && !popup
            && !ctx.egui_wants_keyboard_input()
            && ctx.memory(|m| m.top_modal_layer()).is_none()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            self.filters_dlg = false;
        }
        self.keep_focus_across_dialogs(ctx, modal || popup);
        if modal {
            self.tab_keys.clear();
        } else {
            self.handle_shortcuts(ctx);
        }

        let p = theme::palette(self.cfg.dark_mode);
        let chrome = egui::Frame::new().fill(p.bar_background);
        egui::Panel::top("menu")
            .frame(chrome.inner_margin(Margin {
                // With no logo before it, File lines up with the first tab below it.
                left: if cfg!(target_os = "macos") { 10 } else { 8 },
                right: 8,
                top: 5,
                bottom: 3,
            }))
            .show_separator_line(false)
            .show(root, |ui| self.menu_bar(ui, ctx));
        let tabs_at = self.tab_presentation();
        let vertical_tabs =
            tabs_at.layout == TabLayoutMode::Vertical && !self.tabs.is_empty() && !self.focus_diff;
        let seen_layout = root
            .ctx()
            .data(|d| d.get_temp::<TabLayoutMode>(egui::Id::unique("tab_layout_drawn")));
        if seen_layout != Some(tabs_at.layout) {
            self.invalidate_tab_reveal();
            root.ctx().data_mut(|d| {
                d.insert_temp(egui::Id::unique("tab_layout_drawn"), tabs_at.layout);
            });
        }
        if !self.tabs.is_empty() && !vertical_tabs && !self.focus_diff {
            egui::Panel::top("tabs")
                .frame(chrome.inner_margin(Margin {
                    left: 8,
                    right: 8,
                    top: 2,
                    bottom: 0,
                }))
                // A line in the border color parts the bars from the page, as in Plasma.
                .show_separator_line(true)
                .show(root, |ui| self.tab_bar(ui));
        }
        let mut leave_focus = false;
        let mut open_switch = false;
        // The status bar belongs to the window, as in Plasma, not to the bars above.
        let status = egui::Frame::new().fill(p.background);
        let status_h = theme::density::status_bar();
        let panel = egui::Panel::bottom("status")
            .frame(status.inner_margin(Margin::symmetric(theme::space::LG, theme::space::XXS)));
        // As high as the density says; in focus mode it holds toolbar buttons, and grows to them.
        let panel = if self.focus_diff {
            panel.min_size(status_h)
        } else {
            panel.exact_size(status_h)
        };
        panel.show(root, |ui| {
            let row = vec2(ui.available_width(), ui.available_height());
            // Its line is as high as the bar's inside, not the height of a control, so the text
            // sits in the middle of it.
            ui.spacing_mut().interact_size.y = row.y;
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                (leave_focus, open_switch) = self.status_bar(ui);
            });
        });
        if leave_focus {
            self.toggle_focus_diff();
        }
        if open_switch {
            self.toggle_switcher(ctx);
        }

        let colors = theme::colors(self.cfg.dark_mode);
        let mut folder_action: Option<FolderAction> = None;
        let mut remote_files = None;
        let content_fill = if self.tabs.is_empty() || self.showing_start {
            p.bar_background
        } else {
            p.background
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(content_fill))
            .show(root, |ui| {
                if vertical_tabs {
                    let window_w = ui.available_width();
                    let frame = tabs::sidebar_frame(tabs_at.width, tabs_at.collapsed, window_w);
                    let h = ui.available_height();
                    let rail_id = egui::Id::unique("vertical_tabs_show_rail");
                    let seen_rail = ui.data(|d| d.get_temp::<bool>(rail_id));
                    if seen_rail != Some(frame.show_rail) {
                        // Auto rail↔list from window width must re-reveal like
                        // an explicit collapse/expand.
                        self.invalidate_tab_reveal();
                        ui.data_mut(|d| d.insert_temp(rail_id, frame.show_rail));
                    }
                    ui.horizontal_top(|ui| {
                        let (side_rect, _) =
                            ui.allocate_exact_size(vec2(frame.width, h), Sense::hover());
                        let mut side = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt("vertical_tabs")
                                .max_rect(side_rect)
                                .layout(Layout::top_down(Align::Min)),
                        );
                        side.set_clip_rect(side.clip_rect().intersect(side_rect));
                        let outcome =
                            self.vertical_tabs(&mut side, frame.show_rail, frame.can_expand);
                        let ctx = ui.ctx().clone();
                        self.apply_tab_outcome(&ctx, outcome);
                        if !frame.show_rail {
                            self.tab_splitter(ui, h, tabs_at.width);
                        }
                        // What the list, its splitter and the gaps between them leave.
                        let content_w = ui.available_width().max(0.0);
                        let (content_rect, _) =
                            ui.allocate_exact_size(vec2(content_w, h), Sense::hover());
                        let mut content = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(content_rect)
                                .layout(Layout::top_down(Align::Min)),
                        );
                        (folder_action, remote_files) = self.paint_active(&mut content, &colors);
                    });
                } else {
                    (folder_action, remote_files) = self.paint_active(ui, &colors);
                }
            });
        if let Some(files) = remote_files {
            self.open_live_remote_files(files);
        }
        if let Some(Content::Web(w)) = self.tabs.get(self.active).map(|t| &t.content) {
            if !w.is_local() {
                self.cfg.web_mode = w.mode;
            }
        }
        self.sync_text_layout();
        crate::core::fsutil::set_backup(self.cfg.backup_on_save);
        self.announce_finished(ctx);
        self.take_step_file();
        self.sync_diffs_selection();
        self.refresh_saved_folders();
        if let Some(a) = folder_action {
            match a {
                FolderAction::OpenCaptured { comparison } => self.open_captured(comparison),
                FolderAction::OpenPair { paths, rules } => self.open(OpenRequest {
                    paths: paths.into(),
                    read_only: vec![true; 2],
                    rules: Some(rules),
                    skip_recent: true,
                    ..Default::default()
                }),
                open @ FolderAction::OpenFiles { .. } => {
                    let folder = self.tabs.get(self.active).map(|t| match &t.content {
                        Content::Diffs(v) => v.folder,
                        _ => t.id,
                    });
                    let temps = self.tabs.get(self.active).map(Tab::shown_temps);
                    match self.open_folder_file(folder, temps, open) {
                        FolderOpen::Found(i) => self.activate_tab(i),
                        FolderOpen::Failed(e) => self.error(e),
                        FolderOpen::Opened | FolderOpen::Opening => {}
                    }
                }
                FolderAction::OpenDiffTabs { files, more } => {
                    self.open_diff_tabs(files, more);
                }
                FolderAction::OpenFolders { paths } => {
                    self.open(OpenRequest {
                        paths,
                        skip_recent: true,
                        ..Default::default()
                    });
                }
                FolderAction::FilterChanged(spec) => {
                    self.cfg.add_recent_filter(&spec);
                    self.cfg.filter = spec;
                }
                FolderAction::OptionsChanged { method, recursive } => {
                    self.cfg.folder.method = method;
                    self.cfg.folder.recursive = recursive;
                }
                FolderAction::FilePane(on) => self.cfg.folder_file_pane = on,
                FolderAction::Layout(layout) => self.cfg.text_layout = layout,
                FolderAction::BinaryMoved(on) => self.cfg.binary_moved_blocks = on,
                FolderAction::ImagePrefs(prefs) => self.cfg.image_view = prefs,
                FolderAction::ShowAll => {
                    self.cfg.show_identical = true;
                    self.cfg.show_different = true;
                    self.cfg.show_unique = [true; 3];
                }
                FolderAction::Show {
                    identical,
                    different,
                    unique,
                } => {
                    self.cfg.show_identical = identical;
                    self.cfg.show_different = different;
                    self.cfg.show_unique = unique;
                }
                FolderAction::Columns(c) => self.cfg.folder_columns = c,
                FolderAction::AddRule(draft) => self.open_rule_dialog(self.active, draft),
                FolderAction::EditRules => self.open_options(OptTab::Rules),
                FolderAction::CompareOptions => {
                    // Chip toggles in the same pulldown as More… leave pending_diff on the
                    // folder; apply them before cloning cfg into the Options dialog.
                    self.drain_folder_pending_diff();
                    self.open_options(OptTab::Compare);
                }
                FolderAction::DiffOptions(opts) => {
                    self.apply_chip_diff_options(&opts);
                }
                FolderAction::FolderOptions => self.open_options(OptTab::Folder),
                FolderAction::HtmlReport => self.save_html_report(),
                FolderAction::AllDiffs => self.show_all_diffs(),
                FolderAction::SaveReview(selected_only) => self.save_folder_review(selected_only),
                FolderAction::ExportFileReport { name, job } => {
                    self.write_html_report(tr("menu.export_html"), &name, job);
                }
            }
        }
        let (request, export, sheet, want_diagnostics) =
            match self.tabs.get_mut(self.active).map(|t| t.content.view_mut()) {
                Some(Content::Text(v)) => (
                    v.rule_request.take(),
                    std::mem::take(&mut v.export_request),
                    v.take_sheet_request(&self.cfg),
                    std::mem::take(&mut v.diagnostics_request),
                ),
                _ => (None, false, None, false),
            };
        if let Some(draft) = request {
            self.open_rule_dialog(self.active, draft);
        }
        if want_diagnostics {
            self.show_comparison_diagnostics();
        }
        let (text_pending, text_open) =
            match self.tabs.get_mut(self.active).map(|t| t.content.view_mut()) {
                Some(Content::Text(v)) => (
                    v.pending_diff.take(),
                    std::mem::take(&mut v.open_compare_options),
                ),
                _ => (None, false),
            };
        if let Some(opts) = text_pending {
            // Before open_options so the dialog sees the chip edits.
            self.apply_chip_diff_options(&opts);
        }
        if text_open {
            self.open_options(OptTab::Compare);
        }
        if let Some(sheet) = sheet {
            self.push_tab(Content::Text(sheet), Vec::new());
        }
        if export {
            self.save_html_report();
        }

        self.palette_ui(ctx);
        self.switch_tabs_ui(ctx);
        self.open_dialog(ctx);
        self.options_dialog(ctx);
        self.filters_dialog(ctx);
        self.patch_dialog(ctx);
        self.rule_dialog(ctx);
        self.stats_dialog(ctx);
        self.diagnostics_dialog(ctx);
        self.save_job_dialog(ctx);
        self.run_job_dialog(ctx);
        self.rev_load_dialog(ctx);
        self.opening_progress(ctx);
        self.remote_connect_dialog(ctx);
        self.ask_dialog(ctx);
        self.archive_password_dialog(ctx);
        self.remote_load_dialog(ctx);
        self.host_prompt_dialog(ctx);
        self.repack_dialog(ctx);
        self.upload_dialog(ctx);
        self.reload_prompt_dialog(ctx);
        self.recovery_dialog(ctx);
        self.keep_recovery(ctx);
        self.reload_dialog(ctx);
        self.gc_pending_remote();
        self.workspace_save_dialog(ctx);
        self.manage_workspaces_dialog(ctx);
        self.poll_clipboard(ctx);
        self.git_dialog(ctx);
        self.revisions_dialog(ctx);
        self.revisions_load_dialog(ctx);
        if let Some(r) = &mut self.sync_recovery {
            if !r.show(ctx) {
                let changed = r.changed;
                self.sync_recovery = None;
                if changed {
                    let (cfg, named) = (self.cfg.clone(), self.named_filters.clone());
                    for t in &mut self.tabs {
                        if let Content::Folder(f) = t.content.view_mut() {
                            f.refresh(&cfg, &named);
                        }
                    }
                }
            }
        }
        if let Some(h) = &mut self.operation_history {
            let open = h.ui(ctx);
            let restore = h.restore_session.take();
            if std::mem::take(&mut h.sync_changed) {
                let (cfg, named) = (self.cfg.clone(), self.named_filters.clone());
                for t in &mut self.tabs {
                    if let Content::Folder(f) = t.content.view_mut() {
                        f.refresh(&cfg, &named);
                    }
                }
            }
            if let Some(found) = restore {
                self.operation_history = None;
                self.recovery_offer = Some(RecoveryOffer::new(vec![found]));
            } else if !open {
                self.operation_history = None;
            }
        }
        self.poll_report(ctx);
        self.about_window(ctx);
        self.prompts(ctx);
        let mut bulk = Vec::new();
        for t in &mut self.tabs {
            let msg = match t.content.view_mut() {
                Content::Text(v) => {
                    if let Some(layout) = v.layout_choice.take() {
                        self.cfg.text_layout = layout;
                    }
                    v.bulk_edit.take()
                }
                Content::Image(v) => {
                    if let Some(prefs) = v.prefs_choice.take() {
                        self.cfg.image_view = prefs;
                    }
                    None
                }
                Content::Binary(v) => {
                    if let Some(on) = v.moved_choice.take() {
                        self.cfg.binary_moved_blocks = on;
                    }
                    if let Some(layout) = v.layout_choice.take() {
                        self.cfg.text_layout = layout;
                    }
                    v.bulk_edit.take()
                }
                _ => None,
            };
            if let Some(m) = msg {
                bulk.push((m, t.id));
            }
        }
        for (m, id) in bulk {
            self.push_toast(m, false, Some(ToastUndo::Tab(id)));
        }
        self.toasts_ui(ctx);
        // One file dragged over the start page is shown going in a field, not over all of it.
        let into_field = self.tabs.is_empty()
            && self.open_dlg.is_none()
            && self.options_dlg.is_none()
            && !self.drops_busy()
            && ctx.input(|i| i.raw.hovered_files.len()) == 1
            && self.start_drop_slot(self.start_drop_pointer).is_some();
        if into_field {
            // The window hears nothing of a drag from another program, so it is drawn again
            // for the outline to follow the field under the pointer.
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        } else {
            drop_overlay(ctx, self.open_dlg.is_some());
        }
        theme::recolor_tooltips(ctx);
        self.save_session();
        if self.pass_on.is_some() {
            ctx.request_repaint();
        }

        // Settings that could not be read are left alone, as the message at startup said.
        let refused = matches!(crate::config::unreadable(), Some(Err(_)));
        let now = ctx.input(|i| i.time);
        // While the Options dialog is open the appearance shown is that of its settings, not yet
        // taken: the settings are saved once it closes.
        let previewing = self.options_dlg.is_some();
        if self.cfg != self.saved_cfg
            && !refused
            && !previewing
            && self.settings_retry.is_none_or(|t| now >= t)
        {
            self.merge_saved_workspaces();
            match self.stored_cfg().save() {
                Ok(()) => {
                    self.saved_cfg = self.cfg.clone();
                    self.settings_retry = None;
                }
                Err(e) => {
                    // Said once, then tried again now and then until it works.
                    if self.settings_retry.is_none() {
                        let msg = trf("msg.settings_not_saved", &[("err", format!("{e:#}"))]);
                        self.push_toast(msg, true, None);
                    }
                    self.settings_retry = Some(now + 5.0);
                    ctx.request_repaint_after(std::time::Duration::from_secs(5));
                }
            }
        }
        self.update_window_title(ctx);
        // Whatever has the keyboard is outlined, whatever drew it.
        widgets::paint_focus(ctx);
        if self.screenshot.is_some() || self.smoke.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
        self.smoke_report(ctx);
        self.take_screenshot(ctx);
        // Every pass: multi-pass layout keeps the pass-0 start and finalizes on
        // the next frame_begin (or exit flush). Defer the 1s summary while egui
        // will discard this pass so section stats stay in one window.
        crate::perf_monitor::frame_end(!ctx.will_discard());
        note_window_pin_frame(ctx);
    }
}

impl OxideMergeApp {
    /// What the window's title is made from: the active tab, unless the start page is shown,
    /// and the workspace last opened or saved.
    fn title_state(&self) -> super::window_title::TitleState {
        use super::window_title::{Comparison, Side, TitleState};
        let comparison = self
            .tabs
            .get(self.active)
            .filter(|_| !self.showing_start)
            .map(|t| {
                let temporary = |p: &Path| t.temps.iter().any(|d| p.starts_with(d.path()));
                // A side fetched from a server is named by where it is there, not by its
                // staged copy.
                let remote = |i: usize| {
                    t.remote.get(i).and_then(Option::as_ref).map(|r| {
                        let sep = if r.remote_path.starts_with('/') {
                            ""
                        } else {
                            "/"
                        };
                        format!("remote://{}{sep}{}", r.conn.host, r.remote_path)
                    })
                };
                let local = |i: usize, p: Option<&PathBuf>, label: Option<String>| {
                    let p = p.or(t.source.get(i));
                    match remote(i) {
                        Some(r) => Side {
                            path: Some(r),
                            label,
                            temporary: false,
                        },
                        None => Side {
                            path: p.map(|p| p.display().to_string()),
                            label,
                            temporary: p.is_some_and(|p| temporary(p)),
                        },
                    }
                };
                let label = |i: usize| t.descriptions.get(i).cloned().flatten();
                let mut merge_output = None;
                let sides = match t.content.view() {
                    Content::Text(v) => {
                        let n = v.panes.len();
                        // The middle of three is the merge result; written somewhere other
                        // than the base it began as, it names the merge.
                        if n == 3 {
                            let out = v.panes[1].doc.path.as_ref();
                            if out.is_some() && out != t.source.get(1) {
                                merge_output = out.map(|p| p.display().to_string());
                            }
                        }
                        v.panes
                            .iter()
                            .enumerate()
                            .map(|(i, p)| {
                                local(
                                    i,
                                    p.doc.path.as_ref(),
                                    p.doc.description.clone().or_else(|| label(i)),
                                )
                            })
                            .collect()
                    }
                    Content::Folder(v) => v
                        .display_roots
                        .iter()
                        .enumerate()
                        .map(|(i, r)| match remote(i) {
                            Some(r) => Side::path(r),
                            None => Side {
                                path: Some(r.clone()),
                                label: label(i),
                                temporary: false,
                            },
                        })
                        .collect(),
                    Content::Web(v) => v.urls.iter().map(|u| Side::path(u.as_str())).collect(),
                    _ => {
                        let paths = t.paths();
                        if paths.is_empty() {
                            vec![Side {
                                label: Some(t.title()),
                                ..Default::default()
                            }]
                        } else {
                            (0..paths.len())
                                .map(|i| local(i, paths.get(i), label(i)))
                                .collect()
                        }
                    }
                };
                Comparison {
                    sides,
                    merge_output,
                    unsaved: t.is_modified(),
                }
            });
        TitleState {
            comparison,
            workspace: self.workspace_name.clone(),
        }
    }

    /// Sends the window its title when the title changes: on opening, switching or closing a
    /// tab, an edit, undo or save, a workspace, or a change of language. On macOS, where the
    /// title bar is hidden, the title still names the window in Mission Control and the
    /// Dock's list of windows.
    fn update_window_title(&mut self, ctx: &egui::Context) {
        if self.tabs.is_empty() {
            self.workspace_name = None;
        }
        let title = super::window_title::format(
            &self.title_state(),
            &super::window_title::Strings::current(),
        );
        if let Some(title) = self.window_title.update(title) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    /// The title last sent to the window.
    #[cfg(test)]
    pub fn window_title(&self) -> Option<&str> {
        self.window_title.last()
    }

    /// For automated checks of a real window: after a few frames, and once compares are done
    /// (or after about a minute), writes what the window shows and closes it.
    fn smoke_report(&mut self, ctx: &egui::Context) {
        let busy = self.busy();
        let Some((path, frames)) = &mut self.smoke else {
            return;
        };
        *frames += 1;
        ctx.request_repaint();
        let frames = *frames;
        if frames < 10 || (busy && frames < 3600) {
            return;
        }
        let path = path.clone();
        self.smoke = None;
        let mut out = format!("frames {frames}\nbusy {busy}\n");
        let view = match self.tabs.get(self.active).map(|tab| tab.content.view()) {
            None => "start",
            Some(Content::Text(v)) if v.table_mode => "table",
            Some(Content::Text(_)) => "text",
            Some(Content::Folder(_)) => "folder",
            Some(Content::Binary(_)) => "binary",
            Some(Content::Image(_)) => "image",
            Some(Content::RemoteFolder(_) | Content::Web(_) | Content::Diffs(_)) => "other",
        };
        out.push_str(&format!("view {view}\n"));
        out.push_str(&format!(
            "window_title {}\n",
            self.window_title.last().unwrap_or_default()
        ));
        for (i, t) in self.tabs.iter().enumerate() {
            let outcome = t.content.outcome();
            let mark = if i == self.active { "*" } else { "" };
            out.push_str(&format!(
                "tab{mark} {} | {outcome:?} | {}\n",
                t.title(),
                t.status_line()
            ));
        }
        if let Some(o) = &self.recovery_offer {
            let tabs: Vec<String> = o
                .found
                .iter()
                .filter_map(|f| f.snapshot.as_ref().ok())
                .flat_map(|s| &s.tabs)
                .map(|t| t.tab.paths.join(" ↔ "))
                .collect();
            out.push_str(&format!("recovery offered | {}\n", tabs.join(" | ")));
        }
        for t in &self.toasts {
            let kind = if t.error {
                "error"
            } else if t.warning {
                "warning"
            } else {
                "note"
            };
            out.push_str(&format!("{kind} {}\n", t.text.replace('\n', " / ")));
        }
        if let Err(e) = std::fs::write(&path, out) {
            eprintln!("{}: {e}", path.display());
        }
        // An automated check never waits for an answer about unsaved files.
        self.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn busy(&self) -> bool {
        !self.opening.is_empty()
            || self
                .tabs
                .iter()
                .any(|t| matches!(t.content.outcome(), Some(Outcome::Busy)))
    }

    /// Runs one step of `OXIDEMERGE_SCREENSHOT_COMMAND`; false while it cannot be run yet, as
    /// when the widget to click is not drawn yet. A step that never can be ends the program
    /// without a picture.
    fn screenshot_step(
        &mut self,
        step: &super::screenshot_steps::Step,
        ctx: &egui::Context,
    ) -> bool {
        use super::screenshot_steps::{Hovering, Step, StepPlugin};
        let tried = self.screenshot.as_ref().map_or(0, |s| s.tried);
        // A hover waiting for its tooltip is not stuck, however fast frames come.
        let mut resting = false;
        let done = match step {
            Step::Run(cmd) => {
                self.run(*cmd, ctx);
                true
            }
            Step::Click(name) => ctx
                .with_plugin(|p: &mut StepPlugin| p.click_named(name, egui::PointerButton::Primary))
                .unwrap_or(false),
            Step::RightClick(name) => ctx
                .with_plugin(|p: &mut StepPlugin| {
                    p.click_named(name, egui::PointerButton::Secondary)
                })
                .unwrap_or(false),
            Step::Hover(name) => {
                // Resting a little past the tooltip's delay, so that it is drawn.
                let now = ctx.input(|i| i.time);
                let rest = f64::from(ctx.global_style().interaction.tooltip_delay) + 0.25;
                let state = ctx
                    .with_plugin(|p: &mut StepPlugin| p.hover_named(name, now, rest))
                    .unwrap_or(Hovering::Waiting);
                resting = state == Hovering::Resting;
                state == Hovering::Done
            }
            Step::Type(text) => ctx
                .with_plugin(|p: &mut StepPlugin| {
                    let ready = !p.clicking();
                    if ready {
                        p.type_text(text);
                    }
                    ready
                })
                .unwrap_or(false),
            Step::Key(key) => ctx
                .with_plugin(|p: &mut StepPlugin| {
                    let ready = !p.clicking();
                    if ready {
                        p.press(*key);
                    }
                    ready
                })
                .unwrap_or(false),
            Step::Select(path) => {
                let cfg = &self.cfg;
                match self.tabs.get_mut(self.active).map(|t| t.content.view_mut()) {
                    Some(Content::Folder(f)) => f.select_rel(path, cfg),
                    _ => false,
                }
            }
        };
        // Two seconds or so at 60 frames a second of trying this step, not of earlier waits.
        if !done && !resting && tried > 120 {
            eprintln!("OXIDEMERGE_SCREENSHOT_COMMAND: {step:?} could not be done");
            if matches!(step, Step::Click(_) | Step::RightClick(_) | Step::Hover(_)) {
                let names = ctx
                    .with_plugin(|p: &mut StepPlugin| p.names().join("\n  "))
                    .unwrap_or_default();
                eprintln!("names shown:\n  {names}");
            }
            SCREENSHOT_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
            self.finish_screenshot(ctx);
        }
        done
    }

    /// Ends a documentation screenshot: ask the window to close, and remember when, so a
    /// cancelled or ignored close still ends the process.
    fn finish_screenshot(&mut self, ctx: &egui::Context) {
        self.screenshot = None;
        self.allow_close = true;
        self.screenshot_closing = Some(std::time::Instant::now());
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint();
    }

    /// Runs the documentation screenshot steps, waits for the window to settle and saves it.
    fn take_screenshot(&mut self, ctx: &egui::Context) {
        // A command such as synchronizing opens a dialog that works out what it shows in the
        // background; the picture is of what it shows once it has.
        let busy = self.busy()
            || self
                .tabs
                .iter()
                .any(|t| matches!(t.content.view(), Content::Folder(f) if f.sync_settling() || f.dock_loading()));
        let Some(shot) = &mut self.screenshot else {
            return;
        };
        if shot.started.elapsed() >= SCREENSHOT_DEADLINE {
            eprintln!(
                "{}: timed out after {}s",
                shot.path.display(),
                shot.started.elapsed().as_secs()
            );
            SCREENSHOT_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
            self.finish_screenshot(ctx);
            return;
        }
        if SCREENSHOT_FAILED.load(std::sync::atomic::Ordering::Relaxed) && shot.taken.is_none() {
            self.finish_screenshot(ctx);
            return;
        }
        shot.frames += 1;
        ctx.request_repaint();
        if shot.steps.iter().any(|s| {
            use super::screenshot_steps::Step;
            matches!(
                s,
                Step::Click(_)
                    | Step::RightClick(_)
                    | Step::Type(_)
                    | Step::Key(_)
                    | Step::Hover(_)
            )
        }) {
            // Clicks and hovers find their widgets by name, in the accessibility tree.
            ctx.enable_accesskit();
            ctx.plugin_or_default::<super::screenshot_steps::StepPlugin>();
        }
        if let Some(saved) = &shot.taken {
            let saved = saved.load(std::sync::atomic::Ordering::Acquire);
            if saved || shot.frames > 600 {
                if !saved {
                    eprintln!("{}: the window gave no picture", shot.path.display());
                    SCREENSHOT_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                self.finish_screenshot(ctx);
            }
            return;
        }
        if shot.frames < 10 || (busy && shot.frames < 3600) {
            return;
        }
        // Scrolling and opening animate for a few tenths of a second.
        if shot.steps.is_empty() && ctx.input(|i| i.time) - shot.stepped_at < 0.6 {
            return;
        }
        if let Some(step) = shot.steps.front().cloned() {
            shot.tried = shot.tried.saturating_add(1);
            if self.screenshot_step(&step, ctx) {
                if let Some(shot) = &mut self.screenshot {
                    shot.steps.pop_front();
                    shot.stepped_at = ctx.input(|i| i.time);
                    // Counted again from here, so what the step opens is drawn and done first.
                    shot.frames = 0;
                    shot.tried = 0;
                }
            }
            return;
        }
        // A picture of an error is not the one that was asked for: say so rather than save it.
        if let Some(error) = self.toasts.iter().find(|t| t.error) {
            eprintln!(
                "{}: the window shows an error: {}",
                shot.path.display(),
                error.text
            );
            SCREENSHOT_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
            self.finish_screenshot(ctx);
            return;
        }
        let saved = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        shot.taken = Some(saved.clone());
        // Counted again from here, so the time allowed for saving is not spent waiting.
        shot.frames = 0;
        shot.tried = 0;
        let path = shot.path.clone();
        let width = shot.width;
        let ppp = ctx.pixels_per_point();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
            egui::ScreenshotCallback::new(move |img| {
                let [w, h] = img.size;
                let rgba: Vec<u8> = img.pixels.iter().flat_map(|p| p.to_array()).collect();
                let result = image::RgbaImage::from_raw(w as u32, h as u32, rgba)
                    .map(|mut i| {
                        // macOS draws the window buttons itself, over room this window
                        // leaves for them: the picture would have an empty corner.
                        if cfg!(target_os = "macos") {
                            paint_window_buttons(&mut i, ppp);
                        }
                        if let Some(width) = width.filter(|&width| width != i.width()) {
                            let height = (f64::from(i.height()) * f64::from(width)
                                / f64::from(i.width()))
                            .round() as u32;
                            i = image::imageops::resize(
                                &i,
                                width,
                                height.max(1),
                                image::imageops::FilterType::Lanczos3,
                            );
                        }
                        save_picture(&i, &path).map_err(|e| e.to_string())
                    })
                    .unwrap_or_else(|| Err("bad image size".into()));
                if let Err(e) = result {
                    eprintln!("{}: {e}", path.display());
                    SCREENSHOT_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                saved.store(true, std::sync::atomic::Ordering::Release);
            }),
        ));
    }
}

/// Saves a picture of the window. A PNG is packed as small as it goes, without its alpha channel
/// when every pixel is opaque: the documentation keeps dozens of them. The pixels stay the same.
fn save_picture(img: &image::RgbaImage, path: &Path) -> image::ImageResult<()> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder as _;
    if path.extension().is_none_or(|e| e != "png") {
        return img.save(path);
    }
    let (w, h) = img.dimensions();
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let encoder = PngEncoder::new_with_quality(file, CompressionType::Best, FilterType::Adaptive);
    if img.pixels().all(|p| p.0[3] == 255) {
        let rgb: Vec<u8> = img
            .pixels()
            .flat_map(|p| [p.0[0], p.0[1], p.0[2]])
            .collect();
        encoder.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
    } else {
        encoder.write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
    }
}

#[cfg(test)]
#[path = "gui_tests.rs"]
mod gui_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_show_whole_tenth_and_quarter_points() {
        assert_eq!(points(13.0), "13");
        assert_eq!(points(12.5), "12.5");
        assert_eq!(points(9.75), "9.75");
        assert_eq!(points(9.25), "9.25");
        assert_eq!(points(10.7), "10.7");
        assert_eq!(points(f64::from(9.75f32 * 1.1)), "10.7");
    }

    #[test]
    fn tab_overview_status_joins_available_bits() {
        assert!(tab_overview_status(false, None, None, None).is_empty());
        let s = tab_overview_status(true, Some("Build"), Some(2), Some((1, 4)));
        assert!(s.contains(tr("label.read_only")));
        assert!(s.contains("Build"));
        assert!(s.contains(&trf("merge.conflicts_left", &[("n", "2".into())])));
        assert!(s.contains(&trf(
            "workspace.reviewed_of",
            &[("done", "1".into()), ("total", "4".into())],
        )));
        assert_eq!(
            tab_overview_status(false, Some(""), Some(1), None),
            trf("merge.conflicts_left_one", &[("n", "1".into())])
        );
    }

    /// The window buttons go into the plain corner the window leaves for them, once: a picture
    /// that has them already, or another app's, is left alone.
    #[test]
    fn window_buttons_are_drawn_once_into_the_room_left_for_them() {
        let bg = image::Rgba([241, 242, 245, 255]);
        for ppp in [1.0, 1.25, 2.0] {
            let mut img = image::RgbaImage::from_pixel(400, 200, bg);
            assert!(paint_window_buttons(&mut img, ppp));
            for (i, (fill, _)) in WINDOW_BUTTONS.iter().enumerate() {
                let cx = (WINDOW_BUTTON_FIRST + i as f32 * WINDOW_BUTTON_STEP) * ppp;
                let at = img.get_pixel(cx as u32, (WINDOW_BUTTON_FIRST * ppp) as u32);
                assert_eq!(&at.0[..3], fill, "button {i} at {ppp}");
            }
            // Between the buttons, and past them, the corner is as it was.
            let gap = ((WINDOW_BUTTON_FIRST + WINDOW_BUTTON_STEP / 2.0) * ppp) as u32;
            assert_eq!(*img.get_pixel(gap, (WINDOW_BUTTON_FIRST * ppp) as u32), bg);
            assert_eq!(*img.get_pixel(0, 0), bg);
            let before = img.clone();
            assert!(!paint_window_buttons(&mut img, ppp));
            assert_eq!(img, before);
        }
        // Something already in the corner, or a picture too small for it.
        let mut img = image::RgbaImage::from_pixel(400, 200, bg);
        img.put_pixel(30, 10, image::Rgba([0, 0, 0, 255]));
        assert!(!paint_window_buttons(&mut img.clone(), 2.0));
        assert!(!paint_window_buttons(
            &mut image::RgbaImage::from_pixel(20, 20, bg),
            1.0
        ));
    }

    /// A saved picture has the pixels it was given, opaque or not.
    #[test]
    fn saved_pictures_keep_every_pixel() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("window.png");
        for alpha in [255, 128] {
            let img = image::RgbaImage::from_fn(40, 30, |x, y| {
                image::Rgba([
                    x as u8 * 6,
                    y as u8 * 8,
                    (x * y) as u8,
                    if x == 7 { alpha } else { 255 },
                ])
            });
            save_picture(&img, &path).unwrap();
            let read = image::open(&path).unwrap();
            assert_eq!(read.color().has_alpha(), alpha != 255);
            assert_eq!(read.to_rgba8(), img);
        }
    }

    /// Adds the macOS window buttons to the pictures of the documentation taken before the
    /// program drew them into its screenshots: run with
    /// `cargo test --bin oxidemerge window_buttons_for_doc_pictures -- --ignored`.
    /// Full-window pictures only, by their size; each is changed at most once.
    #[test]
    #[ignore = "changes the documentation pictures"]
    fn window_buttons_for_doc_pictures() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for dir in ["docs/images/en", "docs/images/zh-TW", "images"] {
            let mut files: Vec<_> = std::fs::read_dir(root.join(dir))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|e| e == "png"))
                .collect();
            files.sort();
            for path in files {
                let mut img = image::open(&path).unwrap().to_rgba8();
                // The window is 1280 points wide: 1.25 pixels to the point in the guides,
                // one in the README.
                let ppp = match img.dimensions() {
                    (1600, 1025) => 1.25,
                    (1280, 820) => 1.0,
                    _ => {
                        println!("skipped (size)  {}", path.display());
                        continue;
                    }
                };
                if paint_window_buttons(&mut img, ppp) {
                    img.save(&path).unwrap();
                    println!("added           {}", path.display());
                } else {
                    println!("skipped (corner) {}", path.display());
                }
            }
        }
    }

    #[test]
    fn tabs_name_a_shared_file_once_with_the_folders_that_differ() {
        let src = |a: &str, b: &str| vec![PathBuf::from(a), PathBuf::from(b)];
        let native = |p: &str| {
            Path::new(p)
                .components()
                .collect::<PathBuf>()
                .display()
                .to_string()
        };
        let sub = |a: &str, b: &str| native(&format!("{a}/{b}"));
        assert_eq!(
            tab_label(
                "main.rs* ↔ main.rs",
                &src("/w/left/src/main.rs", "/w/right/src/main.rs")
            ),
            (
                "main.rs".into(),
                Some(format!("{} ↔ {}", sub("left", "src"), sub("right", "src")))
            )
        );
        // A file compared with itself, and a relative path next to an absolute one.
        assert_eq!(
            tab_label("a.txt ↔ a.txt", &src("/w/a.txt", "/w/a.txt")),
            ("a.txt ↔ a.txt".into(), None)
        );
        let root = native("/w");
        assert_eq!(
            tab_label("a.txt ↔ a.txt", &src("a.txt", "/w/a.txt")),
            ("a.txt".into(), Some(format!(". ↔ {root}")))
        );
        assert_eq!(
            tab_label("a.txt ↔ a.txt", &src("/w/a.txt", "/w/old/a.txt")),
            ("a.txt".into(), Some(". ↔ old".into()))
        );
        assert_eq!(
            tab_label("a.txt ↔ b.txt", &src("/w/a.txt", "/w/b.txt")),
            ("a.txt ↔ b.txt".into(), None)
        );
    }

    #[test]
    fn options_of_the_command_line_are_not_kept_unless_changed() {
        use crate::core::diff::{DiffOptions, WhitespaceMode};
        let loaded = DiffOptions::default();
        let cli = DiffOptions {
            whitespace: WhitespaceMode::IgnoreAll,
            ..loaded.clone()
        };
        let now = DiffOptions {
            ignore_case: true,
            ..cli.clone()
        };
        let kept = unchanged_as_loaded(&now, &cli, &loaded);
        assert_eq!(kept.whitespace, loaded.whitespace);
        assert!(kept.ignore_case);
        let changed = DiffOptions {
            whitespace: WhitespaceMode::IgnoreChange,
            ..cli.clone()
        };
        let kept = unchanged_as_loaded(&changed, &cli, &loaded);
        assert_eq!(kept.whitespace, WhitespaceMode::IgnoreChange);
    }

    #[test]
    fn untouched_arrow_lines_keep_their_pairs() {
        let old = vec![
            (r"a\) => a".to_string(), "b) => b".to_string()),
            ("x".to_string(), "y".to_string()),
        ];
        let text = arrow_pairs(&old);
        assert_eq!(edited_pairs(&text, &old), old);
        assert!(unclear_arrow_lines(&text, &old, true).is_empty());
        let edited = format!("{text}\nv1 => v\nno arrow\np => q => r");
        let pairs = edited_pairs(&edited, &old);
        assert_eq!(pairs[..2], old[..]);
        assert_eq!(pairs[2], ("v1".to_string(), "v".to_string()));
        assert_eq!(unclear_arrow_lines(&edited, &old, true), [4, 5]);
    }

    #[test]
    fn arrows_without_spaces_and_empty_sides() {
        assert_eq!(
            parse_arrow_pairs("\\d+ =>\na=>b\nx =>y"),
            [
                (r"\d+".to_string(), String::new()),
                ("a".to_string(), "b".to_string()),
                ("x".to_string(), "y".to_string()),
            ]
        );
        let text = "start =>\n=> end\nfind =>";
        assert_eq!(unclear_arrow_lines(text, &[], true), [1, 2, 3]);
        assert_eq!(unclear_arrow_lines(text, &[], false), [2]);
    }
}
