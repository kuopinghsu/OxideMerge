//! *File → Projects and jobs → Save as job…* and *Run job…*: a folder comparison saved as a job
//! file (`.oxjob`), and a job file run as `--job` runs it, with its results listed.
//!
//! Running goes through the same code as `--job`, so a job gives in the program what it gives on
//! the command line. A job file that synchronizes folders, or writes outside its own folder, runs
//! only after it says which folders it changes and which files it writes and the user agrees,
//! each time; that agreement stands for `--yes`. What runs is the file as it was when the user
//! agreed.

use crate::config::Config;
use crate::core::job::{Job, JobFile, JobKind};
use crate::i18n::{tr, trf};
use crate::ui::widgets;
use egui::{Key, RichText};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

/// Width of the Save job dialog's fields, at most.
const FIELD_WIDTH: f32 = f32::INFINITY;

/// What the job saved from a folder comparison does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveKind {
    Compare,
    SyncPlan,
    Sync,
}

pub struct SaveJob {
    /// The comparison, as a compare job.
    template: Job,
    pub name: String,
    pub kind: SaveKind,
    /// The report (compare) or plan (sync plan) file, relative to the job file unless absolute.
    pub output: String,
    pub update: bool,
    /// Right to left rather than left to right.
    pub reverse: bool,
    pub relative: bool,
    pub allow_large_deletion: bool,
    /// Synchronize symbolic links as links.
    pub copy_links: bool,
    error: Option<String>,
}

/// What the save dialog asks of the app.
#[derive(Debug, PartialEq, Eq)]
pub enum SaveStep {
    /// Pick the job file and call [`SaveJob::write`].
    Save,
    Close,
}

impl SaveJob {
    /// `template` is the comparison as a compare job; `stem` names the files it suggests.
    pub fn new(template: Job, stem: &str) -> SaveJob {
        SaveJob {
            template,
            name: stem.to_string(),
            kind: SaveKind::Compare,
            output: format!("{stem}.html"),
            update: false,
            reverse: false,
            relative: false,
            allow_large_deletion: false,
            copy_links: false,
            error: None,
        }
    }

    /// Whether the job compares two folders that may be synchronized: not three, and not a
    /// folder with a revision of it, which cannot be written to.
    fn two_sides(&self) -> bool {
        let t = &self.template;
        t.base.is_none() && t.rev.is_none() && t.revisions.is_none()
    }

    /// The job as set in the dialog, to be saved as `job_file`.
    pub fn job(&self, job_file: &Path) -> Result<Job, String> {
        let t = &self.template;
        if self.kind != SaveKind::Compare && !self.two_sides() {
            return Err(tr("job.two_folders").into());
        }
        let output = Some(self.output.trim().to_string()).filter(|o| !o.is_empty());
        let mut job = match self.kind {
            SaveKind::Compare => Job {
                kind: JobKind::Compare,
                report: output,
                ..t.clone()
            },
            SaveKind::SyncPlan | SaveKind::Sync => {
                let (source, destination) = if self.reverse {
                    (t.right.clone(), t.left.clone())
                } else {
                    (t.left.clone(), t.right.clone())
                };
                let sync = self.kind == SaveKind::Sync;
                Job {
                    kind: if sync {
                        JobKind::Sync
                    } else {
                        JobKind::SyncPlan
                    },
                    source,
                    destination,
                    mode: Some(if self.update { "update" } else { "mirror" }.into()),
                    apply: sync,
                    allow_large_deletion: sync && self.allow_large_deletion,
                    copy_links: self.copy_links,
                    report: if sync { None } else { output },
                    filter: t.filter.clone(),
                    method: t.method.clone(),
                    rules: t.rules.clone(),
                    structured: t.structured,
                    whitespace: t.whitespace.clone(),
                    ignore_case: t.ignore_case,
                    ignore_blank: t.ignore_blank,
                    ignore_eol: t.ignore_eol,
                    ignore_numbers: t.ignore_numbers,
                    ignore_comments: t.ignore_comments,
                    prettify: t.prettify,
                    numeric_tolerance: t.numeric_tolerance,
                    ..Default::default()
                }
            }
        };
        job.name = Some(self.name.trim().to_string()).filter(|n| !n.is_empty());
        if self.relative {
            job = job.relative_to(job_file).map_err(|e| e.to_string())?;
        }
        job.validate()?;
        Ok(job)
    }

    /// Writes the job to `path`.
    pub fn write(&self, path: &Path) -> Result<Option<std::io::Error>, String> {
        let job = self.job(path)?;
        crate::core::fsutil::write_atomic(path, JobFile::single(job).to_text().as_bytes())
            .map_err(|e| format!("{}: {e:#}", path.display()))
    }

    /// Shows why saving failed, in the dialog.
    pub fn failed(&mut self, e: String) {
        self.error = Some(e);
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<SaveStep> {
        let mut step = None;
        let modal = widgets::modal(ctx, egui::Id::unique("save_job_dialog")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
            let keys = widgets::DialogKeys::begin(ui);
            let moved = keys.moved();
            let pal = widgets::pal(ui);
            if widgets::dialog_title(ui, &tr("dlg.save_job").replace("...", "")) {
                step = Some(SaveStep::Close);
            }
            let side = |s: &Option<String>| s.clone().unwrap_or_default();
            let at = |rev: &str| format!("{} @ {rev}", side(&self.template.right));
            let (left, right) = match (&self.template.rev, &self.template.revisions) {
                (_, Some(revisions)) => (at(&revisions.left), at(&revisions.right)),
                (Some(rev), None) => (at(rev), side(&self.template.right)),
                (None, None) => (side(&self.template.left), side(&self.template.right)),
            };
            let mut paths = vec![(0, left.as_str())];
            if let Some(b) = &self.template.base {
                paths.push((1, b.as_str()));
            }
            paths.push((paths.len(), right.as_str()));
            let panes = paths.len();
            widgets::side_paths(ui, "save_job", panes, &paths);
            ui.add_space(widgets::SECTION_GAP);
            let mut name_r = None;
            egui::Grid::new("save_job_grid")
                .num_columns(2)
                .spacing(widgets::FORM_SPACING)
                .show(ui, |ui| {
                    let caption = ui.label(tr("job.name")).id;
                    name_r = Some(
                        ui.add(
                            egui::TextEdit::singleline(&mut self.name)
                                .desired_width(widgets::field_width(ui, FIELD_WIDTH, 0.0)),
                        )
                        .labelled_by(caption),
                    );
                    ui.end_row();
                    widgets::form_label_top(ui, tr("job.kind"));
                    ui.vertical(|ui| {
                        let before = self.kind;
                        widgets::radio_value(
                            ui,
                            &mut self.kind,
                            SaveKind::Compare,
                            tr("job.kind_compare"),
                        );
                        ui.add_enabled_ui(self.two_sides(), |ui| {
                            widgets::radio_value(
                                ui,
                                &mut self.kind,
                                SaveKind::SyncPlan,
                                tr("job.kind_sync_plan"),
                            );
                            widgets::radio_value(
                                ui,
                                &mut self.kind,
                                SaveKind::Sync,
                                tr("job.kind_sync"),
                            );
                        });
                        if before != self.kind {
                            self.suggest_output(before);
                        }
                    });
                    ui.end_row();
                    if self.kind != SaveKind::Sync {
                        let caption = widgets::form_label_top(
                            ui,
                            if self.kind == SaveKind::Compare {
                                tr("job.report")
                            } else {
                                tr("job.plan")
                            },
                        )
                        .id;
                        ui.vertical(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.output)
                                    .desired_width(widgets::field_width(ui, FIELD_WIDTH, 0.0)),
                            )
                            .labelled_by(caption);
                            ui.label(
                                RichText::new(if self.kind == SaveKind::Compare {
                                    tr("job.report_hint")
                                } else {
                                    tr("job.plan_hint")
                                })
                                .size(crate::ui::theme::size::small())
                                .color(pal.text_dim),
                            );
                        });
                        ui.end_row();
                    }
                    if self.kind != SaveKind::Compare {
                        ui.label(tr("job.direction"));
                        ui.horizontal(|ui| {
                            widgets::radio_value(
                                ui,
                                &mut self.reverse,
                                false,
                                tr("job.left_to_right"),
                            );
                            widgets::radio_value(
                                ui,
                                &mut self.reverse,
                                true,
                                tr("job.right_to_left"),
                            );
                        });
                        ui.end_row();
                        ui.label(tr("job.mode"));
                        ui.vertical(|ui| {
                            widgets::radio_value(ui, &mut self.update, false, tr("job.mirror"));
                            widgets::radio_value(ui, &mut self.update, true, tr("job.update"));
                        });
                        ui.end_row();
                    }
                });
            widgets::checkbox(ui, &mut self.relative, tr("job.relative"));
            if let Some(revisions) = &mut self.template.revisions {
                // Without commits to keep there is nothing to choose: the names are all it has.
                if revisions.left_commit.is_some() || revisions.right_commit.is_some() {
                    widgets::checkbox(ui, &mut revisions.floating, tr("job.floating"))
                        .on_hover_text(tr("job.floating_tip"));
                }
            }
            if self.kind != SaveKind::Compare && cfg!(unix) {
                widgets::checkbox(ui, &mut self.copy_links, tr("folder_sync.copy_links"))
                    .on_hover_text(tr("folder_sync.copy_links_tip"));
            }
            if self.kind == SaveKind::Sync {
                if !self.update {
                    widgets::checkbox(ui, &mut self.allow_large_deletion, tr("job.large_deletion"));
                }
                ui.label(RichText::new(tr("job.sync_note")).color(pal.warning));
            }
            if let Some(e) = &self.error {
                ui.label(RichText::new(e).color(pal.danger));
            }
            let mut ok_r = None;
            let mut cancel_r = None;
            widgets::dialog_footer(ui, |ui| {
                let ok = widgets::primary_button(ui, &tr("btn.save").replace("...", ""));
                if ok.clicked()
                    || (!moved
                        && name_r.as_ref().is_some_and(|r| r.lost_focus())
                        && ui.input(|i| i.key_pressed(Key::Enter)))
                {
                    step = Some(SaveStep::Save);
                }
                let cancel = widgets::secondary_button(ui, tr("btn.cancel"));
                if cancel.clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    step = Some(SaveStep::Close);
                }
                ok_r = Some(ok);
                cancel_r = Some(cancel);
            });
            if let (Some(name), Some(ok), Some(cancel)) =
                (name_r.as_ref(), ok_r.as_ref(), cancel_r.as_ref())
            {
                keys.end(ui.ctx(), &[name, ok, cancel]);
            }
        });
        if modal.should_close() && step.is_none() {
            step = Some(SaveStep::Close);
        }
        step
    }

    /// Follows the kind with the output name, unless the user typed their own.
    fn suggest_output(&mut self, before: SaveKind) {
        let stem = self.name.trim();
        let suggested = |k: SaveKind| match k {
            SaveKind::Compare => format!("{stem}.html"),
            SaveKind::SyncPlan => format!("{stem}-plan.json"),
            SaveKind::Sync => String::new(),
        };
        if self.output.trim().is_empty() || self.output == suggested(before) {
            self.output = suggested(self.kind);
        }
    }
}

enum RunState {
    /// The file changes folders or writes outside its folder: waiting for the user to agree.
    Confirm,
    Running(Receiver<crate::JobsReport>),
    Done(crate::JobsReport),
    Failed(String),
}

pub struct RunJob {
    pub path: PathBuf,
    /// The folder of the job file, which its relative paths are in.
    dir: PathBuf,
    file: Option<JobFile>,
    /// The reports and patches it writes outside `dir`.
    outside: Vec<PathBuf>,
    state: RunState,
    stop: Arc<AtomicBool>,
}

/// The kinds of report a finished job offers to open; anything else could be a program.
const OPENABLE: &[&str] = &[
    "html", "htm", "pdf", "csv", "txt", "xml", "json", "diff", "patch",
];

/// What the run dialog asks of the app.
#[derive(Debug, PartialEq, Eq)]
pub enum RunStep {
    Close,
    /// Run the file; `yes` lets its sync jobs change folders.
    Start {
        yes: bool,
    },
    Open(PathBuf),
    Compare(Vec<PathBuf>),
    /// Compare the working file or folder with its revision, as the job did.
    CompareRevision(PathBuf, String),
    /// Compare the two revisions that the job did.
    CompareRevisions(Box<crate::core::revisions::Request>),
}

/// What *Open compare* opens for `job`, read from a job file in `dir`: the compare of its paths
/// (the working one with its revision, for a job with `rev`, or two revisions of it), when they
/// all still exist.
fn compare_step(job: &Job, dir: &Path) -> Option<RunStep> {
    let paths = job.paths(dir);
    if !paths.iter().all(|p| p.exists()) {
        return None;
    }
    if let (Some(revisions), [work]) = (&job.revisions, &paths[..]) {
        let request = revisions.request(work.clone());
        return Some(RunStep::CompareRevisions(Box::new(request)));
    }
    match (&job.rev, &paths[..]) {
        (Some(rev), [work]) => Some(RunStep::CompareRevision(work.clone(), rev.clone())),
        (None, [_, _, ..]) => Some(RunStep::Compare(paths)),
        _ => None,
    }
}

impl RunJob {
    /// Reads the job file at `path`. A file that changes no folder and writes only inside its
    /// own folder can be started at once.
    pub fn new(path: PathBuf) -> RunJob {
        let dir = crate::job_dir(&path).unwrap_or_default();
        let read = JobFile::read(&path);
        let mut run = RunJob {
            path,
            dir,
            file: None,
            outside: Vec::new(),
            state: RunState::Confirm,
            stop: Arc::new(AtomicBool::new(false)),
        };
        match read {
            Ok(file) => {
                run.outside = file.outputs_outside(&run.dir);
                run.file = Some(file);
            }
            Err(e) => run.state = RunState::Failed(format!("{}: {e}", run.path.display())),
        }
        run
    }

    /// Whether running the file needs the user's agreement first.
    pub fn needs_confirmation(&self) -> bool {
        matches!(self.state, RunState::Confirm)
            && (self.changes_folders() || !self.outside.is_empty())
    }

    /// Whether the file holds a job that synchronizes folders.
    pub fn changes_folders(&self) -> bool {
        self.file.as_ref().is_some_and(JobFile::changes_folders)
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, RunState::Running(_))
    }

    /// Runs the file as it was read, on another thread, from the settings `cfg`.
    pub fn start(&mut self, cfg: Config, yes: bool) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = self.dir.clone();
        self.stop = Arc::new(AtomicBool::new(false));
        let stop = self.stop.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::job_summary(&file, &dir, yes, &cfg, &stop));
        });
        self.state = RunState::Running(rx);
    }

    /// Stops a synchronization being applied, and the jobs after the one running.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Picks up the result of a run, once there is one. Returns whether it just ended.
    pub fn poll(&mut self) -> bool {
        let RunState::Running(rx) = &self.state else {
            return false;
        };
        self.state = match rx.try_recv() {
            Ok(summary) => RunState::Done(summary),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => RunState::Failed(tr("status.error").into()),
        };
        true
    }

    /// The worst exit code of the run, once it has ended.
    #[cfg(test)]
    pub fn exit_code(&self) -> Option<u8> {
        match &self.state {
            RunState::Done(s) => Some(s.exit_code),
            RunState::Failed(_) => Some(2),
            _ => None,
        }
    }

    /// One line per job of a finished run: name, how it ended, and whether that is a problem.
    pub fn results(&self) -> Vec<(String, String, bool)> {
        let (RunState::Done(s), Some(file)) = (&self.state, &self.file) else {
            return Vec::new();
        };
        let mut rows: Vec<(String, String, bool)> = s
            .jobs
            .iter()
            .zip(&file.jobs)
            .map(|(r, job)| {
                let (text, bad) = outcome(r, job.kind);
                (r.name.clone(), text, bad)
            })
            .collect();
        let why = if s.stopped {
            tr("job.not_run_stopped")
        } else {
            tr("job.not_run")
        };
        rows.extend(s.not_run.iter().map(|n| (n.clone(), why.into(), true)));
        rows
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<RunStep> {
        if self.poll() {
            ctx.request_repaint();
        }
        let mut step = None;
        let mut again = false;
        let dir = self.dir.clone();
        let modal = widgets::modal(ctx, egui::Id::unique("run_job_dialog")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::WIDE);
            let pal = widgets::pal(ui);
            let running = self.is_running();
            if widgets::dialog_title(ui, &tr("dlg.run_job").replace("...", "")) && !running {
                step = Some(RunStep::Close);
            }
            ui.label(
                RichText::new(self.path.display().to_string())
                    .monospace()
                    .size(crate::ui::theme::size::small()),
            );
            ui.add_space(widgets::SECTION_GAP);
            match &self.state {
                RunState::Confirm => {
                    let syncs: Vec<(usize, &Job)> = self
                        .file
                        .iter()
                        .flat_map(|f| f.jobs.iter().enumerate())
                        .filter(|(_, j)| j.kind == JobKind::Sync)
                        .collect();
                    if !syncs.is_empty() {
                        ui.label(RichText::new(tr("job.confirm")).color(pal.warning).strong());
                    }
                    for &(i, j) in &syncs {
                        let p = j.paths(&dir);
                        let at = |i: usize| {
                            p.get(i)
                                .map(|p| p.display().to_string())
                                .unwrap_or_default()
                        };
                        let mode = if j.mode.as_deref() == Some("update") {
                            tr("job.update")
                        } else {
                            tr("job.mirror")
                        };
                        ui.label(format!("• {}", j.label(i)));
                        ui.label(
                            RichText::new(format!("   {mode}\n   {} → {}", at(0), at(1)))
                                .monospace()
                                .size(crate::ui::theme::size::small()),
                        );
                        if j.allow_large_deletion {
                            ui.label(
                                RichText::new(format!("   {}", tr("job.confirm_large")))
                                    .color(pal.danger),
                            );
                        }
                    }
                    if !self.outside.is_empty() {
                        ui.add_space(widgets::SECTION_GAP);
                        ui.label(
                            RichText::new(tr("job.confirm_outside"))
                                .color(pal.warning)
                                .strong(),
                        );
                        for p in &self.outside {
                            ui.label(
                                RichText::new(format!("• {}", p.display()))
                                    .monospace()
                                    .size(crate::ui::theme::size::small()),
                            );
                        }
                    }
                    // Sync jobs can delete or overwrite; treat the confirm as destructive.
                    let destructive = !syncs.is_empty() || !self.outside.is_empty();
                    widgets::dialog_footer(ui, |ui| {
                        if widgets::commit_button(ui, tr("job.run_changes"), destructive).clicked()
                        {
                            step = Some(RunStep::Start { yes: true });
                        }
                        if widgets::secondary_button(ui, tr("btn.cancel")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            step = Some(RunStep::Close);
                        }
                    });
                }
                RunState::Running(_) => {
                    let stopping = self.stop.load(Ordering::Relaxed);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if stopping {
                            tr("job.stopping")
                        } else {
                            tr("job.running")
                        });
                    });
                    widgets::dialog_footer(ui, |ui| {
                        if ui
                            .add_enabled_ui(!stopping, |ui| {
                                widgets::secondary_button(ui, tr("btn.stop"))
                            })
                            .inner
                            .clicked()
                        {
                            self.stop();
                        }
                    });
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                }
                RunState::Failed(e) => {
                    ui.label(RichText::new(e).color(pal.danger));
                    widgets::dialog_footer(ui, |ui| {
                        if widgets::secondary_button(ui, tr("btn.close")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            step = Some(RunStep::Close);
                        }
                    });
                }
                RunState::Done(_) => {
                    let rows = self.results();
                    let jobs = self
                        .file
                        .as_ref()
                        .map(|f| f.jobs.as_slice())
                        .unwrap_or_default();
                    egui::Grid::new("run_job_results")
                        .num_columns(3)
                        .striped(true)
                        .spacing([16.0, 6.0])
                        .show(ui, |ui| {
                            ui.strong(tr("job.col_job"));
                            ui.strong(tr("job.col_result"));
                            ui.label("");
                            ui.end_row();
                            for (i, (name, text, bad)) in rows.iter().enumerate() {
                                ui.label(name);
                                let color = if *bad { pal.danger } else { pal.text };
                                ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                                ui.horizontal(|ui| {
                                    let Some(job) = jobs.get(i) else { return };
                                    for out in job.outputs(&dir).into_iter().filter(|o| openable(o))
                                    {
                                        let name = out
                                            .file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_default();
                                        if widgets::bar_secondary_button(ui, tr("job.open_output"))
                                            .on_hover_text(name)
                                            .clicked()
                                        {
                                            step = Some(RunStep::Open(out));
                                        }
                                    }
                                    if let Some(open) = compare_step(job, &dir) {
                                        if widgets::bar_secondary_button(ui, tr("job.open_compare"))
                                            .clicked()
                                        {
                                            step = Some(open);
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    widgets::dialog_footer(ui, |ui| {
                        if widgets::secondary_button(ui, tr("btn.close")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            step = Some(RunStep::Close);
                        }
                        if widgets::secondary_button(ui, tr("job.run_again")).clicked() {
                            again = true;
                        }
                    });
                }
            }
        });
        if again {
            // Read again, and ask again before every run of a file that needs agreement.
            *self = RunJob::new(self.path.clone());
            if matches!(self.state, RunState::Confirm) && !self.needs_confirmation() {
                step = Some(RunStep::Start { yes: false });
            }
        }
        if modal.should_close() && step.is_none() && !self.is_running() {
            step = Some(RunStep::Close);
        }
        step
    }
}

/// Whether a job's output is a report file to open: a plain file of a report type, not a link.
fn openable(path: &Path) -> bool {
    let ext = crate::core::text::extension(path);
    OPENABLE.contains(&ext.as_str())
        && std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

/// How a job ended, in words, and whether that is a problem.
fn outcome(r: &crate::JobReport, kind: JobKind) -> (String, bool) {
    if let Some(e) = &r.error {
        return (trf("job.failed", &[("error", e.clone())]), true);
    }
    if let Some(s) = &r.sync {
        let mut text = match s.status {
            "applied" => trf("job.applied", &[("n", s.changes.to_string())]),
            "not_applied" => tr("job.not_applied").into(),
            "rolled_back" => tr("job.rolled_back").into(),
            _ => tr("job.recovery").into(),
        };
        for m in &s.messages {
            text.push('\n');
            text.push_str(m);
        }
        return (text, s.status != "applied");
    }
    match (kind, r.exit_code) {
        (JobKind::Compare, 0) => (tr("job.identical").into(), false),
        (JobKind::Compare, 1) => (tr("job.different").into(), false),
        (JobKind::SyncPlan, 0 | 1) => (tr("job.planned").into(), false),
        (JobKind::CheckPolicy, 0) => (tr("policy.pass").into(), false),
        (JobKind::CheckPolicy, 1) => (tr("policy.fail").into(), true),
        (JobKind::CheckPolicy, 3) => (tr("policy.not_evaluated").into(), true),
        (_, code) => (trf("job.exit_code", &[("code", code.to_string())]), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (l, r) = (dir.path().join("left"), dir.path().join("right"));
        for (side, text) in [(&l, "one\n"), (&r, "two\n")] {
            std::fs::create_dir_all(side).unwrap();
            std::fs::write(side.join("a.txt"), text).unwrap();
            std::fs::write(side.join("same.txt"), "same\n").unwrap();
        }
        std::fs::write(l.join("only.txt"), "left only\n").unwrap();
        (dir, l, r)
    }

    fn template(l: &Path, r: &Path) -> Job {
        Job {
            left: Some(l.display().to_string()),
            right: Some(r.display().to_string()),
            recursive: true,
            filter: Some("*.txt".into()),
            method: Some("full".into()),
            ignore_case: true,
            ..Default::default()
        }
    }

    fn run(path: &Path, yes: bool) -> RunJob {
        let mut run = RunJob::new(path.to_path_buf());
        run.start(Config::default(), yes);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while run.is_running() {
            assert!(std::time::Instant::now() < until, "the job finishes");
            run.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        run
    }

    #[test]
    fn a_saved_compare_job_runs_and_writes_its_report_beside_the_job_file() {
        let (dir, l, r) = folders();
        let mut d = SaveJob::new(template(&l, &r), "left_vs_right");
        d.relative = true;
        let file = dir.path().join("jobs").join("nightly.oxjob");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        d.write(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let saved = JobFile::parse(&text).unwrap();
        let job = &saved.jobs[0];
        assert_eq!(job.kind, JobKind::Compare);
        assert_eq!(job.left.as_deref(), Some("../left"), "{text}");
        assert_eq!(job.right.as_deref(), Some("../right"));
        assert_eq!(job.report.as_deref(), Some("left_vs_right.html"));
        assert_eq!(job.filter.as_deref(), Some("*.txt"));
        assert!(job.ignore_case && job.recursive);
        assert_eq!(job.name.as_deref(), Some("left_vs_right"));

        let run = run(&file, false);
        assert_eq!(run.exit_code(), Some(1), "the folders differ");
        let rows = run.results();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, tr("job.different"));
        assert!(!rows[0].2);
        let report = file.parent().unwrap().join("left_vs_right.html");
        assert!(std::fs::read_to_string(report)
            .unwrap()
            .contains("only.txt"));
    }

    #[test]
    fn a_job_saved_from_a_revision_tab_takes_the_revision_again_and_skips_ignored_files() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        // Git as installed, without the user's own settings (hooks, signing and the like).
        let empty = dir.path().join("empty.gitconfig");
        std::fs::write(&empty, "").unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .env("GIT_CONFIG_GLOBAL", &empty)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "core.hooksPath=",
                ])
                .args(args)
                .current_dir(&repo)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !git(&["init", "-q"]) {
            eprintln!("git is not installed; skipped");
            return;
        }
        std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        assert!(git(&["add", "."]) && git(&["commit", "-q", "-m", "first"]));
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        std::fs::write(repo.join("new.txt"), "new\n").unwrap();
        std::fs::write(repo.join("build.log"), "noise\n").unwrap();

        // The tab as *compare with revision* opens it, on a temporary copy of the revision.
        let cfg = Config::default();
        let never = std::sync::atomic::AtomicBool::new(false);
        let (temp, copy) = crate::core::vcs::copy_of(&repo, "HEAD", &never).unwrap();
        let mut v = crate::ui::folder_view::FolderView::against_revision(
            vec![copy, repo.clone()],
            vec![
                format!("{} @ HEAD", repo.display()),
                repo.display().to_string(),
            ],
            "",
            &[],
            &cfg,
            repo.clone(),
            "HEAD",
        );
        v.start_compare();
        // *Save as job...* takes the tab: the job does not need its copy of the revision.
        assert!(!v.job_needs_copies(&[temp.path()]));
        let template = v.as_job(&cfg);
        assert_eq!(template.left, None, "not the temporary copy");
        assert_eq!(template.right, Some(repo.display().to_string()));
        assert_eq!(template.rev.as_deref(), Some("HEAD"));
        // The tab closes, and its copy of the revision goes with it, once nothing reads it.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while v.is_running() {
            assert!(std::time::Instant::now() < until, "the compare finishes");
            std::thread::sleep(std::time::Duration::from_millis(10));
            v.poll_background();
        }
        drop(v);
        drop(temp);

        let mut d = SaveJob::new(template, "revision");
        assert!(!d.two_sides(), "a revision cannot be synchronized");
        d.kind = SaveKind::Sync;
        assert!(d.job(&dir.path().join("x.oxjob")).is_err());
        d.kind = SaveKind::Compare;
        d.relative = true;
        let file = dir.path().join("revision.oxjob");
        d.write(&file).unwrap();
        let saved = JobFile::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(saved.jobs[0].right.as_deref(), Some("repo"));

        let run = run(&file, false);
        assert_eq!(run.exit_code(), Some(1), "{:?}", run.results());
        let report = std::fs::read_to_string(dir.path().join("revision.html")).unwrap();
        assert!(
            report.contains("a.txt") && report.contains("new.txt"),
            "{report}"
        );
        assert!(!report.contains("build.log"), "Git ignores it: {report}");
        // *Open compare* opens the working folder with its revision again.
        assert_eq!(
            compare_step(&saved.jobs[0], dir.path()),
            Some(RunStep::CompareRevision(repo.clone(), "HEAD".into()))
        );
    }

    #[test]
    fn a_saved_sync_job_swaps_sides_and_asks_before_it_changes_anything() {
        let (dir, l, r) = folders();
        let mut d = SaveJob::new(template(&l, &r), "sync");
        d.kind = SaveKind::Sync;
        d.reverse = true;
        d.update = true;
        let file = dir.path().join("sync.oxjob");
        d.write(&file).unwrap();
        let job = JobFile::parse(&std::fs::read_to_string(&file).unwrap())
            .unwrap()
            .jobs[0]
            .clone();
        assert_eq!(job.kind, JobKind::Sync);
        assert!(job.apply);
        assert_eq!(job.source, Some(r.display().to_string()));
        assert_eq!(job.destination, Some(l.display().to_string()));
        assert_eq!(job.mode.as_deref(), Some("update"));
        assert!(job.report.is_none() && job.left.is_none() && !job.recursive);

        let fresh = RunJob::new(file.clone());
        assert!(
            fresh.needs_confirmation(),
            "a job that changes folders asks first"
        );
        // Without the user's agreement the job refuses and nothing changes.
        let refused = run(&file, false);
        assert_eq!(refused.exit_code(), Some(2));
        assert!(refused.results()[0].2);
        assert_eq!(std::fs::read_to_string(l.join("a.txt")).unwrap(), "one\n");
    }

    #[test]
    fn a_sync_plan_job_writes_a_plan_and_changes_nothing() {
        let (dir, l, r) = folders();
        let mut d = SaveJob::new(template(&l, &r), "plan");
        d.kind = SaveKind::SyncPlan;
        d.suggest_output(SaveKind::Compare);
        assert_eq!(d.output, "plan-plan.json");
        let file = dir.path().join("plan.oxjob");
        d.write(&file).unwrap();
        let run = RunJob::new(file.clone());
        assert!(!run.needs_confirmation());
        let run = self::run(&file, false);
        assert!(!run.results()[0].2, "{:?}", run.results());
        assert!(dir.path().join("plan-plan.json").is_file());
        assert_eq!(std::fs::read_to_string(r.join("a.txt")).unwrap(), "two\n");
        assert!(!r.join("only.txt").exists());
    }

    #[test]
    fn a_job_file_that_cannot_be_read_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bad.oxjob");
        std::fs::write(&file, r#"{"version": 99, "jobs": []}"#).unwrap();
        let run = RunJob::new(file);
        assert!(!run.needs_confirmation());
        assert_eq!(run.exit_code(), Some(2));
        assert!(matches!(&run.state, RunState::Failed(e) if e.contains("newer")));
    }

    #[test]
    fn a_job_writing_outside_its_folder_asks_and_runs_the_file_as_agreed() {
        let (dir, l, r) = folders();
        let jobs = dir.path().join("jobs");
        std::fs::create_dir_all(&jobs).unwrap();
        let file = jobs.join("out.oxjob");
        let text = |report: &str| {
            format!(
                r#"{{"version": 1, "jobs": [{{"left": {}, "right": {}, "report": "{report}"}}]}}"#,
                serde_json::to_string(&l).unwrap(),
                serde_json::to_string(&r).unwrap()
            )
        };
        std::fs::write(&file, text("../outside.html")).unwrap();
        let mut agreed = RunJob::new(file.clone());
        assert!(agreed.needs_confirmation(), "it writes outside its folder");
        assert!(!agreed.changes_folders());
        // Changed after the user saw it: the run is of what was shown.
        std::fs::write(&file, text("../elsewhere.html")).unwrap();
        agreed.start(Config::default(), true);
        while agreed.is_running() {
            agreed.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(agreed.exit_code(), Some(1), "{:?}", agreed.results());
        assert!(dir.path().join("outside.html").is_file());
        assert!(!dir.path().join("elsewhere.html").exists());

        // Without agreement, nothing is written outside.
        std::fs::remove_file(dir.path().join("outside.html")).unwrap();
        std::fs::write(&file, text("../outside.html")).unwrap();
        let refused = run(&file, false);
        assert_eq!(refused.exit_code(), Some(2));
        assert!(!dir.path().join("outside.html").exists());
    }

    #[test]
    fn only_plain_report_files_are_offered_to_open() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["r.html", "r.command", "r.app"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        assert!(openable(&dir.path().join("r.html")));
        assert!(!openable(&dir.path().join("r.command")));
        assert!(!openable(&dir.path().join("r.app")));
        assert!(!openable(&dir.path().join("missing.html")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("r.command"), dir.path().join("l.html"))
                .unwrap();
            assert!(!openable(&dir.path().join("l.html")));
        }
    }

    #[test]
    fn a_three_way_compare_saves_only_as_a_compare_job() {
        let (_dir, l, r) = folders();
        let mut t = template(&l, &r);
        t.base = Some(l.display().to_string());
        let mut d = SaveJob::new(t, "three");
        assert!(!d.two_sides());
        d.kind = SaveKind::Sync;
        assert!(
            d.job(Path::new("x.oxjob")).is_err(),
            "a sync needs a source"
        );
    }
}
