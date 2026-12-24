use super::analysis::Task;
use super::policy_panel::PolicyCheck;
use super::theme;
use super::widgets::{self, Icon};
use crate::ui::file_dialog::Ask;
use crate::{
    core::{
        analysis,
        baseline::{self, BaselineSpec, Capture, ReleaseSummary},
        impact,
        policy::{self, check::Review, report::Finding},
        text::{self, TextDoc},
    },
    i18n::{tr, trf},
};
use std::{collections::BTreeSet, sync::Arc};
pub enum CapturedComparison {
    Text(Vec<TextDoc>),
    /// Opened at `line` of the last file.
    Source {
        docs: Vec<TextDoc>,
        line: usize,
    },
    Bytes(Vec<(String, Vec<u8>)>),
}
pub struct ResultSet {
    pub left: Arc<Capture>,
    pub right: Arc<Capture>,
    pub summary: ReleaseSummary,
    pub impact: Option<impact::ImpactReport>,
}

/// Summarizes `left` and `right`, with the impact of the changes when asked.
fn summarize(
    left: Arc<Capture>,
    right: Arc<Capture>,
    important: &[String],
    split: &BTreeSet<String>,
    index: Option<&std::sync::Mutex<impact::Index>>,
    cancel: &std::sync::atomic::AtomicBool,
) -> anyhow::Result<ResultSet> {
    let summary = baseline::compare_with(&left, &right, important, split, cancel)?;
    let impact = match index {
        Some(index) => Some(
            index
                .lock()
                .map_err(|_| anyhow::anyhow!("Impact index worker failed; reopen the comparison"))?
                .analyze(&summary, &left, &right, cancel)?,
        ),
        None => None,
    };
    Ok(ResultSet {
        left,
        right,
        summary,
        impact,
    })
}
#[derive(Default)]
pub struct BaselinePanel {
    specs: [String; 2],
    pub open: bool,
    pub(crate) important: String,
    impact_enabled: bool,
    job: Option<Task<ResultSet>>,
    result: Option<std::sync::Arc<ResultSet>>,
    export_job: Option<Task<()>>,
    error: String,
    dismissed: BTreeSet<String>,
    changes_only: bool,
    /// Categories shown in the change list, by name; empty shows all.
    categories: BTreeSet<&'static str>,
    priority_only: bool,
    /// Suspected renames the user split back into an added and a deleted file.
    split: BTreeSet<String>,
    policy_id: String,
    index: std::sync::Arc<std::sync::Mutex<impact::Index>>,
    initialized: bool,
    scope: String,
    /// Shows a link from each impact finding to the review workspace of the folder compare.
    pub review_links: bool,
    /// The evidence path of the finding whose review link was clicked, for the folder compare.
    pub review_request: Option<String>,
    /// When set, only findings for this release change id are listed.
    focus_change_id: Option<String>,
    /// Path awaiting resolution to [`Self::focus_change_id`] once a summary exists.
    pending_investigate: Option<String>,
    /// True after Investigate asked for a compare that has not finished yet.
    investigate_compare: bool,
    /// True when the last Investigate path was not in the summary (drives the miss banner).
    investigate_miss: bool,
    pub policy: PolicyCheck,
}
impl BaselinePanel {
    pub fn with_review_links() -> Self {
        BaselinePanel {
            review_links: true,
            ..Default::default()
        }
    }
    pub fn invalidate(&mut self) {
        self.policy.clear();
        self.job = None;
        self.result = None;
        self.error.clear();
        self.focus_change_id = None;
        self.pending_investigate = None;
        self.investigate_compare = false;
        self.clear_investigate_miss();
    }

    fn clear_investigate_miss(&mut self) {
        if self.investigate_miss {
            self.investigate_miss = false;
            self.error.clear();
        }
    }

    /// Open potential-impact findings for the folder item at `path` (rel path).
    /// Enables impact analysis and focuses the list once a summary is available.
    pub fn investigate_path(&mut self, path: String) {
        self.impact_enabled = true;
        self.focus_change_id = None;
        self.clear_investigate_miss();
        self.pending_investigate = Some(path);
        let needs_impact = self.result.as_ref().is_none_or(|r| r.impact.is_none());
        if needs_impact {
            // Drop an in-flight compare that cannot produce impact findings, then restart.
            if self.job.take().is_some() {
                self.result = None;
                self.error.clear();
            }
            self.investigate_compare = true;
        }
        if let Some(result) = self.result.clone().filter(|r| r.impact.is_some()) {
            self.resolve_investigate_focus(&result);
        }
    }

    pub fn clear_investigate_focus(&mut self) {
        self.focus_change_id = None;
        self.pending_investigate = None;
        self.investigate_compare = false;
        self.clear_investigate_miss();
    }

    fn resolve_investigate_focus(&mut self, result: &ResultSet) {
        let Some(path) = self.pending_investigate.clone() else {
            return;
        };
        // Result is in: either we focused a change, or the path is not in the summary.
        // Clear pending either way so findings are not filtered into an empty list forever.
        self.pending_investigate = None;
        if let Some(change) = result
            .summary
            .changes
            .iter()
            .find(|c| c.path == path || c.old_path.as_deref() == Some(path.as_str()))
        {
            self.clear_investigate_miss();
            self.focus_change_id = Some(change.id.clone());
        } else {
            // Keep a focus id that matches nothing so findings stay filtered empty.
            // No focus banner: focus_label skips empty ids.
            self.focus_change_id = Some(String::new());
            self.investigate_miss = true;
            self.error = tr("impact.none_for_focus").into();
        }
    }

    fn focus_label(&self, result: &ResultSet) -> Option<String> {
        if let Some(id) = &self.focus_change_id {
            if id.is_empty() {
                return None;
            }
            return result
                .summary
                .changes
                .iter()
                .find(|c| c.id == *id)
                .map(|c| c.path.clone())
                .or_else(|| Some(id.clone()));
        }
        self.pending_investigate.clone()
    }

    fn finding_in_focus(&self, finding: &impact::ImpactFinding) -> bool {
        match &self.focus_change_id {
            Some(id) => finding.origin_change_id == *id,
            None => self.pending_investigate.is_none(),
        }
    }
    pub fn ui(
        &mut self,
        ui: Option<&mut egui::Ui>,
        roots: &[std::path::PathBuf],
        options: &crate::core::diff::DiffOptions,
        filter: &str,
        review: Option<&dyn Fn() -> Review>,
    ) -> Option<CapturedComparison> {
        if !self.initialized {
            for (i, root) in roots.iter().take(2).enumerate() {
                self.specs[i] = format!("folder:{}", root.display());
            }
            self.scope = filter.into();
            self.initialized = true;
        }
        let policy = analysis::identity(&(options, &self.scope, &options.unpackers));
        if self.policy_id != policy {
            self.invalidate();
            self.policy_id = policy;
        }
        if let Some(task) = &mut self.export_job {
            if let Some(result) = task.poll() {
                if let Err(e) = result {
                    self.error = e.to_string();
                }
                self.export_job = None;
            }
        }
        self.policy.poll();
        let ui = ui?;
        if let Some(task) = &self.export_job {
            task.status(ui);
        }
        let mut open_files = None;
        let mut resplit = None;
        let mut restore = false;
        let mut clear_focus = false;
        let mut focus_id: Option<String> = None;
        let mut dismiss_id: Option<String> = None;
        let mut review_path: Option<String> = None;
        {
            let mut changed = false;
            ui.horizontal(|ui| {
                let caption = ui.label(tr("baseline.filter")).id;
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.scope)
                            .char_limit(1024)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(caption)
                    .changed();
            });
            ui.small(tr("baseline.syntax"));
            for (side, spec) in self.specs.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    widgets::side_chip(ui, side, 2);
                    let label = tr(if side == 0 {
                        "baseline.left"
                    } else {
                        "baseline.right"
                    });
                    // The field takes what the two buttons after it leave, so both rows'
                    // buttons line up.
                    let font = egui::FontId::proportional(theme::size::control());
                    let button = |text: &str| {
                        ui.painter()
                            .layout_no_wrap(text.into(), font.clone(), egui::Color32::PLACEHOLDER)
                            .size()
                    };
                    let (folder, snapshot) = (
                        button(tr("baseline.folder")),
                        button(tr("baseline.snapshot")),
                    );
                    // as `paint_button` sizes a bar's text button: its text and room around it
                    let buttons = folder.x + snapshot.x + 40.0 + 2.0 * ui.spacing().item_spacing.x;
                    let height = (folder.y.max(snapshot.y) + 8.0).max(28.0);
                    let width = (ui.available_width() - buttons).max(80.0);
                    // as tall as the buttons, at any font
                    let response = ui.add_sized(
                        [width, height],
                        egui::TextEdit::singleline(spec)
                            .hint_text(label)
                            .desired_width(f32::INFINITY)
                            .align(egui::Align2::LEFT_CENTER),
                    );
                    changed |= response.changed();
                    response.widget_info(|| {
                        let mut info =
                            egui::WidgetInfo::text_edit(true, spec.as_str(), spec.as_str(), "");
                        info.label = Some(label.into());
                        info
                    });
                    if widgets::bar_secondary_button(ui, tr("baseline.folder")).clicked() {
                        if let Some(p) = rfd::FileDialog::new().ask_folder() {
                            *spec = format!("folder:{}", p.display());
                            changed = true;
                        }
                    }
                    if widgets::bar_secondary_button(ui, tr("baseline.snapshot")).clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("OxideMerge review", &["oxmreview"])
                            .ask_file()
                        {
                            *spec = format!("review:0:{}", p.display());
                            changed = true;
                        }
                    }
                });
            }
            changed |=
                widgets::checkbox(ui, &mut self.impact_enabled, tr("impact.title")).changed();
            ui.horizontal(|ui| {
                let caption = ui.label(tr("baseline.important"));
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.important)
                            .desired_width(f32::INFINITY),
                    )
                    // A screen reader names the field by its caption.
                    .labelled_by(caption.id)
                    .changed();
            });
            if changed {
                self.policy.clear();
                self.job = None;
                self.result = None;
                self.error.clear();
                self.focus_change_id = None;
                self.pending_investigate = None;
                self.clear_investigate_miss();
            }
            let (mut compare, mut check) = (false, false);
            ui.horizontal_wrapped(|ui| {
                compare = widgets::primary_button(ui, tr("baseline.compare")).clicked();
                check = widgets::secondary_button(ui, tr("policy.choose"))
                    .on_hover_text(tr("policy.choose_tip"))
                    .clicked();
            });
            if check {
                self.policy.choose();
            }
            if let Some(file) = self.policy.chosen.take() {
                self.check_policy(file, review.map(|review| review()));
            }
            if self.policy.has_any() {
                ui.add_space(f32::from(theme::space::SM));
                if let Some((checked, finding)) = self.policy.ui(ui) {
                    open_files = open_finding(checked, &finding);
                }
                ui.separator();
            }
            if compare || self.investigate_compare {
                self.investigate_compare = false;
                self.result = None;
                self.error.clear();
                self.focus_change_id = None;
                self.clear_investigate_miss();
                self.split.clear();
                let specs = [
                    BaselineSpec::parse(&self.specs[0]),
                    BaselineSpec::parse(&self.specs[1]),
                ];
                match specs {
                    [Ok(a), Ok(b)] => {
                        let options = options.clone();
                        let filter = self.scope.clone();
                        let important = self.important_paths();
                        let index = self.impact_enabled.then(|| self.index.clone());
                        self.job = Some(Task::start(move |cancel, progress| {
                            let left = baseline::capture(&a, &options, &filter, cancel, progress)?;
                            let right = baseline::capture(&b, &options, &filter, cancel, progress)?;
                            summarize(
                                Arc::new(left),
                                Arc::new(right),
                                &important,
                                &BTreeSet::new(),
                                index.as_deref(),
                                cancel,
                            )
                        }));
                    }
                    _ => {
                        self.error = tr("baseline.invalid").into();
                        self.pending_investigate = None;
                        self.investigate_compare = false;
                    }
                }
            }
            if let Some(job) = &mut self.job {
                if let Some(result) = job.poll() {
                    match result {
                        Ok(r) => {
                            let fresh = self.result.as_ref().is_none_or(|old| {
                                old.left.metadata.fingerprint != r.left.metadata.fingerprint
                                    || old.right.metadata.fingerprint
                                        != r.right.metadata.fingerprint
                            });
                            if fresh {
                                self.dismissed.clear();
                            }
                            self.resolve_investigate_focus(&r);
                            self.result = Some(Arc::new(r));
                        }
                        Err(e) => {
                            self.error = e.to_string();
                            self.pending_investigate = None;
                            self.investigate_compare = false;
                        }
                    };
                    self.job = None;
                }
            }
            if let Some(job) = &self.job {
                job.status(ui);
            }
            if !self.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &self.error);
            }
            if let Some(result) = &self.result {
                ui.add_space(theme::space::SM as f32);
                ui.separator();
                ui.small(tr("baseline.captured"));
                for (side, meta) in [&result.summary.left, &result.summary.right]
                    .into_iter()
                    .enumerate()
                {
                    ui.horizontal(|ui| {
                        widgets::side_chip(ui, side, 2);
                        ui.label(trf(
                            "baseline.captured_at",
                            &[("time", meta.captured_at.clone())],
                        ));
                    })
                    .response
                    .on_hover_text(format!(
                        "{} · {}",
                        meta.resolved_commit.as_deref().unwrap_or("SHA-256"),
                        meta.fingerprint
                    ));
                }
                let counts = &result.summary.counts;
                self.categories
                    .retain(|name| counts.get(*name).is_some_and(|&n| n > 0));
                ui.horizontal_wrapped(|ui| {
                    let all = self.categories.is_empty() && !self.priority_only;
                    if widgets::filter_chip(ui, all, tr("analysis.all"), None, None).clicked() {
                        self.categories.clear();
                        self.priority_only = false;
                    }
                    for category in baseline::Category::ALL {
                        let name = category.name();
                        let Some(&n) = counts.get(name).filter(|&&n| n > 0) else {
                            continue;
                        };
                        let on = self.categories.contains(name);
                        let label = category_label(&category);
                        if widgets::filter_chip(ui, on, label, Some(n), None).clicked()
                            && !self.categories.remove(name)
                        {
                            self.categories.insert(name);
                        }
                    }
                    let n = counts.get("high_priority").copied().unwrap_or(0);
                    if n > 0 {
                        let warning = widgets::pal(ui).warning;
                        let label = tr("baseline.high_priority");
                        let on = self.priority_only;
                        if widgets::filter_chip(ui, on, label, Some(n), Some(warning)).clicked() {
                            self.priority_only = !on;
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    widgets::checkbox(ui, &mut self.changes_only, tr("baseline.changes_only"));
                    if widgets::bar_secondary_button(ui, tr("analysis.export")).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_file_name("release.json")
                            .ask_save()
                        {
                            let inputs: Vec<_> = roots
                                .iter()
                                .cloned()
                                .chain([
                                    result.summary.left.spec.path().to_owned(),
                                    result.summary.right.spec.path().to_owned(),
                                ])
                                .collect();
                            let result = result.clone();
                            let dismissed: Vec<_> = self.dismissed.iter().cloned().collect();
                            self.export_job = Some(Task::start(move |cancel, _| {
                                analysis::check_cancel(cancel)?;
                                if let Some(impact) = &result.impact {
                                    let mut report = serde_json::to_value(impact)?;
                                    report.as_object_mut().unwrap().insert(
                                        "dismissed_findings".into(),
                                        serde_json::to_value(dismissed)?,
                                    );
                                    analysis::check_cancel(cancel)?;
                                    analysis::report(&report, &path, &inputs)
                                } else if ["html", "htm"].contains(&text::extension(&path).as_str())
                                {
                                    let html = baseline::html_report(
                                        &result.summary,
                                        &result.left,
                                        &result.right,
                                    )?;
                                    analysis::check_cancel(cancel)?;
                                    analysis::write_report_text(&path, &html, &inputs)
                                } else {
                                    analysis::report(&result.summary, &path, &inputs)
                                }
                            }));
                        }
                    }
                });
                let priority: Vec<_> = result
                    .summary
                    .changes
                    .iter()
                    .filter(|c| c.high_priority())
                    .collect();
                if !priority.is_empty() && !self.priority_only {
                    ui.horizontal(|ui| {
                        widgets::small_icon(ui, Icon::Warning, widgets::pal(ui).warning);
                        ui.label(format!(
                            "{} ({})",
                            tr("baseline.high_priority"),
                            priority.len()
                        ));
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("release_priority")
                        .max_height(90.0)
                        .show(ui, |ui| {
                            for change in priority {
                                if ui.selectable_label(false, &change.path).clicked() {
                                    open_files =
                                        Some(open_change(&result.left, &result.right, change));
                                }
                                for flag in &change.risk_flags {
                                    ui.small(shown_flag(flag));
                                }
                            }
                        });
                    ui.separator();
                }
                egui::ScrollArea::vertical()
                    .id_salt("release_rows")
                    .max_height(190.0)
                    .show(ui, |ui| {
                        for change in &result.summary.changes {
                            let name = change.category.name();
                            if (self.changes_only
                                && matches!(change.category, baseline::Category::Unchanged))
                                || (!self.categories.is_empty() && !self.categories.contains(name))
                                || (self.priority_only && !change.high_priority())
                            {
                                continue;
                            }
                            let label = format!(
                                "{} {}{}",
                                category_label(&change.category),
                                change.path,
                                if change.ignored_by_text_rules {
                                    tr("baseline.ignored")
                                } else {
                                    ""
                                },
                            );
                            ui.horizontal_wrapped(|ui| {
                                let focused =
                                    self.focus_change_id.as_deref() == Some(change.id.as_str());
                                if ui.selectable_label(focused, label).clicked() {
                                    focus_id = Some(change.id.clone());
                                    open_files =
                                        Some(open_change(&result.left, &result.right, change));
                                }
                                if change.high_priority() {
                                    let priority = tr("baseline.high_priority");
                                    let mark = widgets::small_icon(
                                        ui,
                                        Icon::Warning,
                                        widgets::pal(ui).warning,
                                    );
                                    mark.widget_info(|| {
                                        egui::WidgetInfo::labeled(egui::Role::Image, true, priority)
                                    });
                                    mark.on_hover_text(priority);
                                }
                            });
                            if let Some(old) = &change.old_path {
                                ui.horizontal_wrapped(|ui| {
                                    ui.add_space(f32::from(theme::space::LG));
                                    match change.similarity {
                                        Some(n) => {
                                            ui.small(trf(
                                                "baseline.renamed_from",
                                                &[("path", old.clone()), ("n", n.to_string())],
                                            ));
                                            if widgets::compact_button(
                                                ui,
                                                tr("baseline.not_rename"),
                                            )
                                            .clicked()
                                            {
                                                resplit = Some(change.path.clone());
                                            }
                                        }
                                        None => {
                                            ui.small(trf(
                                                "baseline.moved_from",
                                                &[("path", old.clone())],
                                            ));
                                        }
                                    }
                                });
                            }
                        }
                        for (side, path, error) in &result.summary.excluded {
                            ui.colored_label(
                                ui.visuals().warn_fg_color,
                                format!("{side}: {path}: {error}"),
                            );
                        }
                    });
                if !self.split.is_empty()
                    && widgets::compact_button(
                        ui,
                        &trf(
                            "baseline.restore_renames",
                            &[("n", self.split.len().to_string())],
                        ),
                    )
                    .clicked()
                {
                    restore = true;
                }
                if let Some(impact) = &result.impact {
                    ui.separator();
                    ui.label(tr("impact.title"));
                    ui.small(&impact.assessment);
                    for note in &impact.notes {
                        ui.colored_label(widgets::pal(ui).warning, note);
                    }
                    let focus_path = self.focus_label(result);
                    if let Some(path) = &focus_path {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(trf("impact.focus", &[("path", path.clone())]));
                            if widgets::compact_button(ui, tr("impact.clear_focus")).clicked() {
                                clear_focus = true;
                            }
                        });
                    }
                    let focused: Vec<_> = impact
                        .findings
                        .iter()
                        .filter(|f| !self.dismissed.contains(&f.id) && self.finding_in_focus(f))
                        .collect();
                    let review_links = self.review_links;
                    egui::ScrollArea::vertical()
                        .id_salt("impact_rows")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            if focused.is_empty() {
                                ui.small(tr("impact.none_for_focus"));
                            }
                            for finding in &focused {
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .selectable_label(
                                            false,
                                            format!(
                                                "{} · {}:{}",
                                                tr(if finding.confidence == "exact" {
                                                    "impact.exact"
                                                } else {
                                                    "analysis.heuristic"
                                                }),
                                                finding.evidence.path,
                                                finding.evidence.line
                                            ),
                                        )
                                        .clicked()
                                    {
                                        if let Some(file) =
                                            result.right.files.get(&finding.evidence.path)
                                        {
                                            let mut d =
                                                text::doc_from_bytes(None, &file.bytes, None);
                                            d.read_only = true;
                                            d.description = Some(format!(
                                                "{}:{}",
                                                finding.evidence.path, finding.evidence.line
                                            ));
                                            open_files = Some(CapturedComparison::Source {
                                                docs: vec![d.clone(), d],
                                                line: finding.evidence.line,
                                            });
                                        }
                                    }
                                    if review_links
                                        && widgets::compact_button(ui, tr("impact.review"))
                                            .clicked()
                                    {
                                        review_path = Some(finding.evidence.path.clone());
                                    }
                                    if widgets::compact_button(ui, tr("impact.dismiss")).clicked() {
                                        dismiss_id = Some(finding.id.clone());
                                    }
                                });
                                ui.monospace(&finding.evidence.excerpt);
                                ui.small(&finding.limitations);
                            }
                        });
                }
            }
        }
        if clear_focus {
            self.clear_investigate_focus();
        }
        if let Some(id) = focus_id {
            self.focus_change_id = Some(id);
            self.pending_investigate = None;
            self.clear_investigate_miss();
        }
        if let Some(id) = dismiss_id {
            self.dismissed.insert(id);
        }
        if let Some(path) = review_path {
            self.review_request = Some(path);
        }
        let rerun = resplit.is_some() || restore;
        if let Some(path) = resplit {
            self.split.insert(path);
        }
        if restore {
            self.split.clear();
        }
        if let Some(result) = self.result.as_ref().filter(|_| rerun) {
            let (left, right) = (result.left.clone(), result.right.clone());
            let important = self.important_paths();
            let split = self.split.clone();
            let index = self.impact_enabled.then(|| self.index.clone());
            self.job = Some(Task::start(move |cancel, _| {
                summarize(left, right, &important, &split, index.as_deref(), cancel)
            }));
        }
        open_files
    }

    /// Checks the two sides against the policy in `file`, with the decisions of `review`.
    fn check_policy(&mut self, file: std::path::PathBuf, review: Option<Review>) {
        let specs = [0, 1].map(|side| BaselineSpec::parse(&self.specs[side]));
        let [Ok(left), Ok(right)] = specs else {
            self.error = tr("baseline.invalid").into();
            return;
        };
        self.error.clear();
        self.policy.start(file, move |loaded, cancel, progress| {
            let review = review.as_ref();
            policy::run(loaded, [&left, &right], review, None, cancel, progress)
        });
    }

    fn important_paths(&self) -> Vec<String> {
        self.important
            .split(';')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

fn category_label(category: &baseline::Category) -> &'static str {
    use baseline::Category::*;
    tr(match category {
        Added => "baseline.cat.added",
        Deleted => "baseline.cat.deleted",
        Modified => "baseline.cat.modified",
        RenamedModified => "baseline.cat.renamed_modified",
        Moved => "baseline.cat.moved",
        BinaryChanged => "baseline.cat.binary_changed",
        FileTypeChanged => "baseline.cat.file_type_changed",
        Unchanged => "baseline.cat.unchanged",
    })
}

/// The two captured sides of `change`, read-only, as text or as bytes.
fn open_change(
    left: &Capture,
    right: &Capture,
    change: &baseline::ReleaseChange,
) -> CapturedComparison {
    let sides = [left, right];
    let keys = [
        change.old_path.as_deref().unwrap_or(&change.path),
        change.path.as_str(),
    ];
    let bytes: Vec<_> = sides
        .iter()
        .zip(keys)
        .map(|(capture, key)| {
            let file = capture.files.get(key).map(|f| f.bytes.clone());
            (key.to_string(), file.unwrap_or_default())
        })
        .collect();
    if bytes.iter().any(|(_, b)| text::looks_binary(b)) {
        return CapturedComparison::Bytes(bytes);
    }
    let docs = sides
        .iter()
        .zip(&bytes)
        .map(|(capture, (key, bytes))| {
            let mut doc = text::doc_from_bytes(None, bytes, None);
            doc.read_only = true;
            doc.description = Some(format!("{key} · {}", &capture.metadata.fingerprint[..12]));
            doc.syntax = Some(crate::ui::syntax::key(std::path::Path::new(key)));
            doc
        })
        .collect();
    CapturedComparison::Text(docs)
}

/// The file that a finding of a policy is about, at its line.
fn open_finding(checked: &policy::Checked, finding: &Finding) -> Option<CapturedComparison> {
    let change = checked.change_of(finding)?;
    let opened = open_change(&checked.left, &checked.right, change);
    Some(match (opened, finding.line) {
        (CapturedComparison::Text(docs), Some(line)) => CapturedComparison::Source { docs, line },
        (opened, _) => opened,
    })
}

/// A risk flag in the app's language: the flags the summary makes are kept in English for
/// exported reports, and shown here through their translation.
fn shown_flag(flag: &str) -> &str {
    match flag {
        baseline::FLAG_IMPORTANT_PATH => tr("baseline.flag_important_path"),
        baseline::FLAG_CONFLICT_MARKERS => tr("baseline.flag_conflict_markers"),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_risk_flags_are_shown_through_their_translation() {
        // English keeps the report text; another flag passes through unchanged.
        assert_eq!(
            shown_flag(baseline::FLAG_IMPORTANT_PATH),
            tr("baseline.flag_important_path")
        );
        assert_eq!(
            shown_flag(baseline::FLAG_CONFLICT_MARKERS),
            tr("baseline.flag_conflict_markers")
        );
        assert_eq!(shown_flag("Something else"), "Something else");
    }
}
