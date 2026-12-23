//! What a policy file says of two sides, in a side panel: each check with its status, and what
//! it found. Used by the baselines panel and by the merge verification of a text merge.
use super::analysis::Task;
use super::widgets::{self, Icon};
use crate::core::policy::{report::Finding, report::Status, Checked, Loaded, Policy};
use crate::i18n::{tr, trf};
use crate::ui::file_dialog::Ask;
use egui::RichText;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;

/// Most findings of one check that are drawn.
const SHOWN: usize = 200;

type Work = dyn Fn(&Loaded, &AtomicBool, &AtomicUsize) -> anyhow::Result<Checked> + Send + Sync;

#[derive(Default)]
pub struct PolicyCheck {
    /// What was asked last, for *Check again*.
    asked: Option<(PathBuf, Arc<Work>)>,
    task: Option<Task<(Checked, Vec<PathBuf>)>>,
    done: Option<Box<(Checked, Vec<PathBuf>)>>,
    error: String,
    /// The policy file that was chosen and is not checked yet.
    pub chosen: Option<PathBuf>,
}

impl PolicyCheck {
    /// Asks for a policy file, which is then the chosen one.
    pub fn choose(&mut self) {
        self.chosen = rfd::FileDialog::new()
            .add_filter("OxideMerge policy", &["json"])
            .ask_file();
    }

    /// Forgets the results: what they are about has changed.
    pub fn clear(&mut self) {
        *self = PolicyCheck::default();
    }

    /// Checks the policy in `file` with `work`, on another thread.
    pub fn start(
        &mut self,
        file: PathBuf,
        work: impl Fn(&Loaded, &AtomicBool, &AtomicUsize) -> anyhow::Result<Checked>
            + Send
            + Sync
            + 'static,
    ) {
        self.asked = Some((file, Arc::new(work)));
        self.again();
    }

    /// Reads the policy and what it is checked on again.
    fn again(&mut self) {
        let Some((file, work)) = self.asked.clone() else {
            return;
        };
        self.done = None;
        self.error.clear();
        self.task = Some(Task::start(move |cancel, progress| {
            let loaded = Policy::load(&file)?;
            let checked = work(&loaded, cancel, progress)?;
            let mut inputs = loaded.inputs;
            inputs.extend(checked.sides().map(Path::to_path_buf));
            Ok((checked, inputs))
        }));
    }

    /// Picks up the results once they are there. Called for each frame, shown or not.
    pub fn poll(&mut self) {
        let Some(result) = self.task.as_mut().and_then(Task::poll) else {
            return;
        };
        self.task = None;
        match result {
            Ok(done) => self.done = Some(Box::new(done)),
            Err(e) => self.error = format!("{e:#}"),
        }
    }

    /// Whether there is anything for [`Self::ui`] to draw.
    pub fn has_any(&self) -> bool {
        self.task.is_some() || self.done.is_some() || !self.error.is_empty()
    }

    /// Draws the results, and gives those with the finding whose file is to be opened.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<(&Checked, Finding)> {
        if let Some(task) = &self.task {
            task.status(ui);
        }
        let (mut again, mut close, mut opened) = (false, false, None);
        let pal = widgets::pal(ui);
        if !self.error.is_empty() {
            ui.label(RichText::new(&self.error).color(pal.danger));
        }
        if let Some((checked, inputs)) = self.done.as_deref() {
            let report = &checked.report;
            let look = |status| match status {
                Status::Pass => (Icon::Check, pal.success),
                Status::Warn => (Icon::Warning, pal.warning),
                Status::Fail => (Icon::Close, pal.danger),
                Status::NotEvaluated => (Icon::Help, pal.warning),
            };
            ui.horizontal_wrapped(|ui| {
                let (icon, color) = look(report.outcome);
                widgets::small_icon(ui, icon, color);
                let status = tr(report.outcome.key());
                ui.label(RichText::new(format!("{}: {status}", report.policy)).strong());
            });
            let mut failed = None;
            ui.horizontal(|ui| {
                again = widgets::bar_secondary_button(ui, tr("policy.again")).clicked();
                if widgets::bar_secondary_button(ui, tr("analysis.export")).clicked() {
                    let path = rfd::FileDialog::new()
                        .set_file_name("policy-report.html")
                        .add_filter("HTML", &["html"])
                        .add_filter("Markdown", &["md"])
                        .add_filter("JUnit XML", &["xml"])
                        .add_filter("JSON", &["json"])
                        .ask_save();
                    let written = path.map(|path| report.write(&path, inputs));
                    failed = written.and_then(Result::err);
                }
                close = widgets::bar_secondary_button(ui, tr("btn.close")).clicked();
            });
            if let Some(e) = failed {
                self.error = format!("{e:#}");
            }
            egui::ScrollArea::vertical()
                .id_salt("policy_checks")
                .max_height(widgets::list_height(ui.ctx(), 240.0))
                .show(ui, |ui| {
                    for (n, check) in report.checks.iter().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            let (icon, color) = look(check.status);
                            widgets::small_icon(ui, icon, color);
                            let status = tr(check.status.key());
                            ui.label(format!("{}: {status}", check.shown_name()));
                            let examined = [("n", check.examined.to_string())];
                            ui.small(trf("policy.examined", &examined));
                        });
                        let all = check.findings.iter().chain(&check.not_evaluated);
                        ui.push_id(n, |ui| {
                            for finding in all.clone().take(SHOWN) {
                                let text = finding.text();
                                // One about no file has nothing to open.
                                if checked.change_of(finding).is_none() {
                                    ui.add(egui::Label::new(text).wrap());
                                } else if ui.selectable_label(false, text).clicked() {
                                    opened = Some(finding.clone());
                                }
                            }
                        });
                        let more = check.finding_count + check.not_evaluated_count;
                        let more = more - all.take(SHOWN).count();
                        if more > 0 {
                            ui.small(trf("policy.more", &[("n", more.to_string())]));
                        }
                    }
                });
        }
        if again {
            self.again();
        } else if close {
            self.clear();
        } else {
            let (checked, _) = self.done.as_deref()?;
            return opened.map(|finding| (checked, finding));
        }
        None
    }
}
