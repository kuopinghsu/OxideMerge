//! *File → More comparisons → Compare Revisions…*: two revisions of a file or folder compared
//! with each other, neither of them the working copy. The capture itself is
//! [`crate::core::revisions`]; this is the form that asks what to capture.

use crate::core::revisions::{Provider, Request, Scope, INDEX, WORKTREE};
use crate::core::vcs;
use crate::i18n::tr;
use crate::ui::file_dialog::Ask;
use crate::ui::widgets::{self, Icon};
use egui::Key;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long typing in the path must pause before its log is read.
const LOG_DELAY: Duration = Duration::from_millis(400);
/// Recent revisions offered beside each revision field.
const RECENT: usize = 30;

/// What is compared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Any two revisions.
    #[default]
    Two,
    /// A commit with one of its parents.
    Commit,
    /// The common ancestor of two revisions with the second one (Git).
    MergeBase,
}

/// The recent revisions of a path being read.
struct LogJob {
    path: String,
    rx: Receiver<(Vec<(String, String)>, bool)>,
    cancel: Arc<AtomicBool>,
}

impl Drop for LogJob {
    fn drop(&mut self) {
        // Replaced or closed: its log is no longer wanted.
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub struct RevisionsDialog {
    pub path: String,
    pub left: String,
    pub right: String,
    pub mode: Mode,
    /// With [`Mode::Commit`]: which parent, from 1.
    pub parent: usize,
    pub changed_only: bool,
    /// The version control system to read from.
    pub provider: Provider,
    /// Whether the typed path is in a Git working copy, to offer its index and working tree.
    git: bool,
    /// The commits a saved compare pinned, with the left and right revisions they are of:
    /// kept while those are not changed, so trying again compares the same commits.
    pinned: ([Option<String>; 2], String, String),
    /// Why the last compare could not be made, shown in the form.
    pub error: Option<String>,
    commits: Vec<(String, String)>,
    commits_for: String,
    job: Option<LogJob>,
    typed: (String, Instant),
}

/// What the form asks the window to do.
pub enum Action {
    Keep,
    Close,
    Compare(Request),
}

/// When `left` is `right^` or `right^N`, the parent number that Commit mode should show.
fn commit_parent_num(left: &str, right: &str) -> Option<usize> {
    let rest = left.trim().strip_prefix(right.trim())?.strip_prefix('^')?;
    if rest.is_empty() {
        Some(1)
    } else {
        rest.parse().ok().filter(|&n| (1..=16).contains(&n))
    }
}

/// Whether the form offers *Changed files only*: a folder on disk, or any Perforce depot
/// path (a depot file is forced to Full when the request is built).
fn offers_changed_scope(path: &std::path::Path) -> bool {
    path.is_dir() || crate::core::perforce::is_depot_path(path)
}

/// `Changed` for a local folder, or a Perforce depot path when the checkbox is on (capture
/// falls back to full for a depot file). A local file always uses `Full`. Does not talk to
/// the server: that belongs on the capture thread.
fn scope_for(changed_only: bool, path: &std::path::Path, depot: bool) -> Scope {
    if changed_only && (path.is_dir() || depot) {
        Scope::Changed
    } else {
        Scope::Full
    }
}

/// A system as the form names it.
fn provider_name(p: Provider) -> String {
    match p {
        Provider::Auto => tr("revisions.provider_auto").to_string(),
        Provider::Git => "Git".into(),
        Provider::Subversion => "Subversion".into(),
        Provider::Mercurial => "Mercurial".into(),
        Provider::Perforce => "Perforce".into(),
    }
}

impl RevisionsDialog {
    pub fn new(path: String) -> Self {
        Self {
            path,
            left: String::new(),
            right: String::new(),
            mode: Mode::Two,
            parent: 1,
            changed_only: true,
            provider: Provider::Auto,
            git: false,
            pinned: Default::default(),
            error: None,
            commits: Vec::new(),
            commits_for: String::new(),
            job: None,
            typed: (String::new(), Instant::now()),
        }
    }

    /// The form filled in as `req` asks, to capture it again or change it first.
    pub fn from_request(req: &Request) -> Self {
        let mut d = Self::new(req.path.display().to_string());
        d.left = req.left.clone();
        d.right = req.right.clone();
        d.changed_only = req.scope == Scope::Changed;
        d.provider = req.provider;
        d.pinned = (req.pinned.clone(), req.left.clone(), req.right.clone());
        d.mode = if req.merge_base {
            Mode::MergeBase
        } else if let Some(n) = commit_parent_num(&req.left, &req.right) {
            d.parent = n;
            Mode::Commit
        } else {
            Mode::Two
        };
        d
    }

    /// The pinned commits, while the revisions are still those they were pinned for.
    fn pins(&self) -> [Option<String>; 2] {
        let (pins, left, right) = &self.pinned;
        if self.left == *left && self.right == *right {
            pins.clone()
        } else {
            [None, None]
        }
    }

    /// The capture the form describes, or why it cannot be made.
    pub fn request(&self) -> Result<Request, String> {
        let path = PathBuf::from(self.path.trim());
        // Auto resolves a `//depot/...` path to Perforce, same as capture.
        let depot = crate::core::perforce::is_depot_path(&path);
        let parent_there = path.parent().is_some_and(|p| {
            let p = if p.as_os_str().is_empty() {
                std::path::Path::new(".")
            } else {
                p
            };
            std::fs::symlink_metadata(p).is_ok()
        });
        if self.path.trim().is_empty()
            || !(std::fs::symlink_metadata(&path).is_ok() || depot || parent_there)
        {
            return Err(tr("revisions.err_path").to_string());
        }
        let (left, right) = (self.left.trim(), self.right.trim());
        match self.mode {
            Mode::Commit => {
                if right.is_empty() {
                    return Err(tr("revisions.err_commit").to_string());
                }
                let parent = self.parent.max(1);
                let scope = scope_for(self.changed_only, &path, depot);
                // The parent side must follow `rev^N` (and the right pin), never a stale left
                // pin from a prior two-revision compare or an older parent number.
                let mut pinned = self.pins();
                pinned[0] = None;
                Ok(Request {
                    provider: self.provider,
                    pinned,
                    ..Request::commit(path, right, parent, scope)
                })
            }
            Mode::Two | Mode::MergeBase => {
                if left.is_empty() || right.is_empty() {
                    return Err(tr("revisions.err_two").to_string());
                }
                let scope = scope_for(self.changed_only, &path, depot);
                Ok(Request {
                    path,
                    left: left.to_string(),
                    right: right.to_string(),
                    scope,
                    merge_base: self.mode == Mode::MergeBase,
                    provider: self.provider,
                    pinned: self.pins(),
                    ..Request::default()
                })
            }
        }
    }

    /// Reads the recent revisions of the typed path once typing pauses.
    fn poll_log(&mut self, ctx: &egui::Context) {
        if let Some(job) = &self.job {
            match job.rx.try_recv() {
                Ok((commits, git)) => {
                    self.commits_for = job.path.clone();
                    self.commits = commits;
                    self.git = git;
                    self.job = None;
                }
                Err(TryRecvError::Disconnected) => self.job = None,
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        if self.typed.0 != self.path {
            self.typed = (self.path.clone(), Instant::now());
        }
        if self.commits_for != self.path {
            self.commits.clear();
            self.git = false;
        }
        let running_for = self.job.as_ref().map(|j| j.path.as_str());
        if self.commits_for == self.path || running_for == Some(self.path.as_str()) {
            return;
        }
        let waited = self.typed.1.elapsed();
        if waited < LOG_DELAY {
            ctx.request_repaint_after(LOG_DELAY - waited);
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (p, stop) = (PathBuf::from(self.path.trim()), cancel.clone());
        std::thread::spawn(move || {
            let commits = if p.exists()
                || p.parent().is_some_and(|parent| {
                    let parent = if parent.as_os_str().is_empty() {
                        std::path::Path::new(".")
                    } else {
                        parent
                    };
                    parent.exists()
                }) {
                vcs::recent_revisions(&p, RECENT, &stop)
            } else {
                Vec::new()
            };
            let git = vcs::Vcs::detect(&p) == Some(vcs::Vcs::Git);
            let _ = tx.send((commits, git));
        });
        self.job = Some(LogJob {
            path: self.path.clone(),
            rx,
            cancel,
        });
    }

    pub fn ui(&mut self, ctx: &egui::Context) -> Action {
        self.poll_log(ctx);
        let (mut keep, mut go) = (true, false);
        let modal = widgets::modal(ctx, egui::Id::unique("revisions_dialog")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::LARGE);
            let covered = egui::Popup::is_any_open(ui.ctx());
            if widgets::dialog_title(ui, &crate::ui::app::plain(tr("menu.compare_revisions"))) {
                keep = false;
            }
            widgets::dialog_hint(ui, tr("hint.compare_revisions"));
            ui.add_space(widgets::SECTION_GAP);
            ui.horizontal(|ui| {
                widgets::segmented(
                    ui,
                    &mut self.mode,
                    &[
                        (Mode::Two, tr("revisions.mode_two")),
                        (Mode::Commit, tr("revisions.mode_commit")),
                        (Mode::MergeBase, tr("revisions.mode_merge_base")),
                    ],
                );
            });
            ui.add_space(widgets::SECTION_GAP);
            let commits = &self.commits;
            egui::Grid::new("revisions_grid")
                .num_columns(2)
                .spacing(widgets::FORM_SPACING)
                .show(ui, |ui| {
                    let button_w = widgets::icon_button_size(ui).x + ui.spacing().item_spacing.x;
                    // A screen reader names each field by the caption before it.
                    let caption = ui.label(tr("label.path")).id;
                    widgets::button_row(ui, |ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(
                            widgets::field_width(ui, f32::INFINITY, 2.0 * button_w),
                        ))
                        .labelled_by(caption);
                        if widgets::icon_button(ui, Icon::File, tr("btn.browse_file")).clicked() {
                            if let Some(p) = rfd::FileDialog::new().ask_file() {
                                self.path = p.display().to_string();
                            }
                        }
                        if widgets::icon_button(ui, Icon::Folder, tr("btn.browse_folder")).clicked()
                        {
                            if let Some(p) = rfd::FileDialog::new().ask_folder() {
                                self.path = p.display().to_string();
                            }
                        }
                    });
                    ui.end_row();
                    let caption = ui.label(tr("revisions.provider")).id;
                    egui::ComboBox::from_id_salt("revisions_provider")
                        .selected_text(provider_name(self.provider))
                        .show_ui(ui, |ui| {
                            for p in Provider::ALL {
                                ui.selectable_value(&mut self.provider, p, provider_name(p));
                            }
                        })
                        .response
                        .labelled_by(caption);
                    ui.end_row();
                    let states: &[(&str, &str)] =
                        if self.git && matches!(self.provider, Provider::Auto | Provider::Git) {
                            &[
                                (INDEX, tr("revisions.index")),
                                (WORKTREE, tr("revisions.worktree")),
                            ]
                        } else {
                            &[]
                        };
                    let field = |ui: &mut egui::Ui,
                                 label: &str,
                                 value: &mut String,
                                 hint: &str,
                                 go: &mut bool| {
                        let caption = ui.label(label).id;
                        widgets::button_row(ui, |ui| {
                            let r = ui
                                .add(
                                    egui::TextEdit::singleline(value)
                                        .hint_text(hint)
                                        .desired_width(widgets::field_width(
                                            ui,
                                            f32::INFINITY,
                                            button_w,
                                        )),
                                )
                                .labelled_by(caption);
                            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                *go = true;
                            }
                            let pick = widgets::icon_button_enabled(
                                ui,
                                !commits.is_empty() || !states.is_empty(),
                                Icon::Next,
                                tr("label.recent_commits"),
                            );
                            egui::Popup::menu(&pick)
                                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                                .frame(widgets::pick_frame(ui))
                                .show(|ui| {
                                    widgets::pick_list(ui, 440.0, |ui| {
                                        for (state, name) in states {
                                            let text = format!("{state}  {name}");
                                            let on = value.trim() == *state;
                                            if widgets::pick_row(ui, on, None, &text, false)
                                                .clicked()
                                            {
                                                *value = state.to_string();
                                                ui.close();
                                            }
                                        }
                                        widgets::pick_caption(ui, tr("label.recent_commits"));
                                        for (hash, subject) in commits {
                                            let text = format!("{hash}  {subject}");
                                            let on = value.trim() == hash;
                                            if widgets::pick_row(ui, on, None, &text, false)
                                                .clicked()
                                            {
                                                *value = hash.clone();
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                        });
                        ui.end_row();
                    };
                    match self.mode {
                        Mode::Commit => {
                            field(ui, tr("revisions.commit"), &mut self.right, "HEAD", &mut go);
                            let caption = ui.label(tr("revisions.parent")).id;
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.parent).range(1..=16))
                                    .labelled_by(caption);
                                widgets::dialog_hint(ui, tr("revisions.parent_hint"));
                            });
                            ui.end_row();
                        }
                        Mode::Two | Mode::MergeBase => {
                            field(
                                ui,
                                tr("revisions.left"),
                                &mut self.left,
                                "v1.0, main, HEAD~1",
                                &mut go,
                            );
                            field(ui, tr("revisions.right"), &mut self.right, "HEAD", &mut go);
                        }
                    }
                    if offers_changed_scope(PathBuf::from(self.path.trim()).as_path()) {
                        ui.label("");
                        widgets::checkbox(ui, &mut self.changed_only, tr("revisions.changed_only"))
                            .on_hover_text(tr("revisions.changed_only_tip"));
                        ui.end_row();
                    }
                });
            if self.mode == Mode::MergeBase {
                widgets::dialog_hint(ui, tr("revisions.merge_base_hint"));
            }
            if let Some(e) = &self.error {
                ui.add_space(widgets::SECTION_GAP);
                let p = widgets::pal(ui);
                widgets::dialog_note_row(ui, Icon::Warning, p.danger, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(e).color(p.text)).wrap());
                });
            }
            widgets::dialog_footer(ui, |ui| {
                if widgets::primary_button(ui, tr("btn.compare")).clicked() {
                    go = true;
                }
                if widgets::secondary_button(ui, tr("btn.cancel")).clicked()
                    || (!covered && ui.input(|i| i.key_pressed(Key::Escape)))
                {
                    keep = false;
                }
            });
        });
        if modal.should_close() {
            keep = false;
        }
        if !keep {
            return Action::Close;
        }
        if go {
            match self.request() {
                Ok(req) => {
                    self.error = None;
                    return Action::Compare(req);
                }
                Err(e) => self.error = Some(e),
            }
        }
        Action::Keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_asks_for_what_each_mode_needs() {
        let dir = tempfile::tempdir().unwrap();
        let mut d = RevisionsDialog::new(String::new());
        assert!(d.request().is_err());
        d.path = dir.path().display().to_string();
        assert!(d.request().is_err());
        d.right = "HEAD".into();
        assert!(d.request().is_err(), "two revisions need both");
        d.left = "v1".into();
        let r = d.request().unwrap();
        assert_eq!((r.left.as_str(), r.right.as_str()), ("v1", "HEAD"));
        assert!(!r.merge_base);
        assert_eq!(r.scope, Scope::Changed);
        d.changed_only = false;
        let r = d.request().unwrap();
        assert_eq!(r.scope, Scope::Full);

        d.mode = Mode::MergeBase;
        d.changed_only = true;
        let r = d.request().unwrap();
        assert!(r.merge_base);
        assert_eq!(r.scope, Scope::Changed);

        d.mode = Mode::Commit;
        d.left.clear();
        d.parent = 2;
        let r = d.request().unwrap();
        assert_eq!((r.left.as_str(), r.right.as_str()), ("HEAD^2", "HEAD"));

        // A stale left pin from Two mode must not override the parent spinner.
        d.left = "v1".into();
        d.pinned = (
            [Some("deadbeef".into()), Some("cafebabe".into())],
            "v1".into(),
            "HEAD".into(),
        );
        d.parent = 2;
        let r = d.request().unwrap();
        assert_eq!(r.pinned[0], None);
        assert_eq!(r.pinned[1].as_deref(), Some("cafebabe"));
        assert_eq!(r.left, "HEAD^2");
        d.parent = 1;
        let r = d.request().unwrap();
        assert_eq!(r.left, "HEAD^");

        let again = RevisionsDialog::from_request(&Request::commit(
            dir.path().to_path_buf(),
            "main",
            2,
            Scope::Full,
        ));
        assert_eq!(again.mode, Mode::Commit);
        assert_eq!(again.parent, 2);
        assert_eq!(again.right, "main");

        // A file path keeps Full even when the folder default is Changed.
        let file = dir.path().join("one.txt");
        std::fs::write(&file, "a\n").unwrap();
        d.path = file.display().to_string();
        d.mode = Mode::Two;
        d.left = "v1".into();
        d.right = "HEAD".into();
        d.changed_only = true;
        let r = d.request().unwrap();
        assert_eq!(r.scope, Scope::Full);
        assert!(!offers_changed_scope(&file));
        assert!(offers_changed_scope(dir.path()));

        // Auto + a depot path is accepted (capture resolves Auto to Perforce).
        d.provider = Provider::Auto;
        d.path = "//depot/app/src".into();
        d.changed_only = false;
        let r = d.request().unwrap();
        assert_eq!(r.scope, Scope::Full);
        assert!(crate::core::perforce::is_depot_path(&r.path));

        d.path = dir.path().join("missing").display().to_string();
        assert!(
            d.request().is_ok(),
            "a file gone from the working copy can still be compared between revisions"
        );
        d.path = dir
            .path()
            .join("no-such-folder/missing")
            .display()
            .to_string();
        assert!(d.request().is_err());
    }
}
