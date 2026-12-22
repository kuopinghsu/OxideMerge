//! Folder synchronization: a read-only preview of the plan, confirmation, applying it with
//! progress and a way to stop, and how it ended. Also offers to undo a synchronization that
//! did not finish.

use crate::core::folder::DirItem;
use crate::core::folder_sync::{
    self, Action, Kind, Precondition, RollbackOutcome, Scope, SyncMode, SyncOperation, SyncOutcome,
    SyncPlan, SyncPolicy, Unfinished,
};
use crate::core::report::{fmt_size, side_name};
use crate::i18n::{tr, trf};
use crate::ui::file_dialog::Ask;
use crate::ui::icons::Icon;
use crate::ui::{theme, widgets};
use egui::{vec2, Color32, Key, Margin, RichText, Sense, Ui};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

enum State {
    /// Earlier synchronizations of these folders to deal with first.
    Unfinished(Recovery),
    Planning {
        job: JoinHandle<Result<SyncPlan, String>>,
        stop: Arc<AtomicBool>,
    },
    Failed(String),
    Preview(Arc<SyncPlan>),
    /// Asked to apply; `second` once a large deletion asks again, `sure` when its box is ticked.
    Confirm {
        plan: Arc<SyncPlan>,
        second: bool,
        sure: bool,
    },
    Applying {
        total: usize,
        plan: Arc<SyncPlan>,
        job: JoinHandle<SyncOutcome>,
        stop: Arc<AtomicBool>,
        done: Arc<AtomicUsize>,
    },
    /// `rescan` when the folders may have changed since they were compared.
    Done {
        outcome: SyncOutcome,
        rescan: bool,
    },
}

pub struct SyncDialog {
    roots: Vec<PathBuf>,
    names: Vec<String>,
    items: Arc<Vec<DirItem>>,
    scope: Scope,
    /// The sides that may be changed, and so be the destination.
    writable: [bool; 2],
    allow_two_way: bool,
    baseline: Option<PathBuf>,
    policy: SyncPolicy,
    state: State,
    /// The kind of operation listed; all when `None`.
    shown: Option<Action>,
    /// Lists the renames instead: copies paired with a deletion of the same contents.
    renames: bool,
    /// The operation whose details are shown.
    picked: Option<usize>,
    message: Option<String>,
    /// The plan last previewed, kept on show, out of reach, while another is worked out:
    /// the dialog then keeps its size instead of closing up and opening again.
    last: Option<Arc<SyncPlan>>,
    id: egui::Id,
}

impl SyncDialog {
    pub fn new(
        items: Vec<DirItem>,
        roots: Vec<PathBuf>,
        names: Vec<String>,
        scope: Scope,
        writable: [bool; 2],
        allow_two_way: bool,
        id: egui::Id,
    ) -> SyncDialog {
        let policy = SyncPolicy::ALL
            .into_iter()
            .find(|p| writable[p.destination()]);
        let mut d = SyncDialog {
            roots,
            names,
            items: Arc::new(items),
            scope,
            writable,
            allow_two_way: allow_two_way && writable.iter().all(|&w| w),
            baseline: None,
            policy: policy.unwrap_or(SyncPolicy::ALL[0]),
            state: State::Failed(String::new()),
            shown: None,
            renames: false,
            picked: None,
            message: None,
            last: None,
            id,
        };
        let pending = Recovery::for_roots(&d.roots);
        if policy.is_none() {
            d.state = State::Failed(tr("folder_sync.err_read_only").to_string());
        } else if pending.list.is_empty() {
            d.replan();
        } else {
            d.state = State::Unfinished(pending);
        }
        d
    }

    fn replan(&mut self) {
        if let State::Planning { stop, .. } = &self.state {
            stop.store(true, Ordering::Relaxed);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (items, roots, policy, mut scope) = (
            self.items.clone(),
            self.roots.clone(),
            self.policy,
            self.scope.clone(),
        );
        let writable = self.writable;
        let flag = stop.clone();
        let baseline = self.baseline.clone();
        let job = std::thread::spawn(move || {
            // Probe here (not during compare) so ordinary compares stay read-only. Skew each
            // root's clock back to compared_at so a delayed sync still settles correctly.
            if scope.content_checked {
                if let Some(at) = scope.compared_at {
                    let (clocks, devs) = folder_sync::probe_compare_roots(&roots, writable, at);
                    scope.root_clocks = clocks;
                    scope.root_devs = devs;
                }
            }
            if policy.mode == SyncMode::TwoWay {
                let baseline =
                    baseline.ok_or_else(|| tr("folder_sync.choose_baseline").to_owned())?;
                folder_sync::plan_two_way(&items, &roots, &baseline, scope, &flag)
            } else {
                folder_sync::plan(&items, &roots, policy, scope, &flag)
            }
        });
        self.state = State::Planning { job, stop };
    }

    /// Whether it is changing files: applying, or undoing an earlier synchronization.
    pub fn busy(&self) -> bool {
        match &self.state {
            State::Applying { .. } => true,
            State::Unfinished(r) => r.busy(),
            _ => false,
        }
    }

    /// Whether the preview is still being worked out.
    pub fn planning(&self) -> bool {
        matches!(self.state, State::Planning { .. })
    }

    /// Stops planning or applying, as when the view closes; applying then undoes its changes.
    pub fn stop(&self) {
        match &self.state {
            State::Planning { stop, .. } | State::Applying { stop, .. } => {
                stop.store(true, Ordering::Relaxed);
            }
            _ => {}
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let finished = match &self.state {
            State::Planning { job, .. } => job.is_finished(),
            State::Applying { job, .. } => job.is_finished(),
            _ => return,
        };
        if !finished {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let state = std::mem::replace(&mut self.state, State::Failed(String::new()));
        self.state = match state {
            State::Planning { job, .. } => match job.join() {
                Ok(Ok(plan)) => {
                    let plan = Arc::new(plan);
                    // Its operations are other ones: none of them is picked.
                    self.picked = None;
                    self.last = Some(plan.clone());
                    State::Preview(plan)
                }
                Ok(Err(e)) => {
                    (self.picked, self.last) = (None, None);
                    State::Failed(e)
                }
                Err(_) => {
                    (self.picked, self.last) = (None, None);
                    State::Failed(tr("status.error").to_string())
                }
            },
            State::Applying { job, .. } => match job.join() {
                Ok(outcome) => State::Done {
                    rescan: !matches!(outcome, SyncOutcome::NotApplied(..)),
                    outcome,
                },
                // What it changed before it failed is not known, so the folders are read again.
                Err(_) => State::Done {
                    outcome: folder_sync::abandoned(
                        folder_sync::journal_root().as_deref(),
                        &self.roots,
                        tr("status.error").to_string(),
                    ),
                    rescan: true,
                },
            },
            other => other,
        };
    }

    fn start_apply(&mut self, plan: Arc<SyncPlan>) {
        let (stop, done) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
        );
        let roots = self.roots.clone();
        let (flag, count) = (stop.clone(), done.clone());
        let applied = plan.clone();
        let job = std::thread::spawn(move || match folder_sync::journal_root() {
            Some(journal) => folder_sync::apply(&applied, &roots, &journal, &flag, &count),
            None => SyncOutcome::NotApplied(
                crate::core::problem::Problem::WriteFailure,
                vec![tr("folder_sync.journal").to_string()],
            ),
        });
        self.state = State::Applying {
            total: plan.changes(),
            plan,
            job,
            stop,
            done,
        };
    }

    fn export(&mut self, plan: &SyncPlan) {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("sync-plan.json")
            .ask_save()
        else {
            return;
        };
        let written = plan
            .to_json()
            .and_then(|json| crate::core::fsutil::write_atomic_report(&path, json.as_bytes()));
        self.message = Some(match written {
            Ok(()) => trf("folder_sync.saved", &[("path", path.display().to_string())]),
            Err(e) => e.to_string(),
        });
    }

    /// Draws the dialog; `Some(rescan)` once it is closed, `rescan` when folders changed.
    pub fn show(&mut self, ui: &Ui) -> Option<bool> {
        self.poll(ui.ctx());
        let mut close = None;
        let mut action: Option<Step> = None;
        // No way out while files are being changed: only stopping, in the footer.
        let busy = self.busy();
        let dialog_id = self.id.with("sync");
        let shown = widgets::modal(ui.ctx(), dialog_id).show(ui.ctx(), |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::WIDE);
            let pal = widgets::pal(ui);
            let dismissed = if busy {
                title(ui);
                false
            } else {
                // Preview / Done / Failed dismiss with Close, matching the tip language.
                widgets::dialog_title_info(ui, tr("folder_sync.title"))
            };
            self.roots_line(ui);
            ui.add_space(widgets::SECTION_GAP);
            match &mut self.state {
                State::Unfinished(recovery) => {
                    let dealt_with = recovery.ui(ui);
                    // Undoing changed files the compare listed, so its results are out of date.
                    if dealt_with && recovery.changed {
                        ui.label(RichText::new(tr("folder_sync.compare_again")).strong());
                    } else if dealt_with {
                        action = Some(Step::Replan);
                    }
                    let busy = recovery.busy();
                    widgets::dialog_footer(ui, |ui| {
                        let b = ui.add_enabled_ui(!busy, |ui| {
                            widgets::secondary_button(ui, tr("btn.close"))
                        });
                        if b.inner.clicked() || (!busy && ui.input(|i| i.key_pressed(Key::Escape)))
                        {
                            close = Some(recovery.changed);
                        }
                    });
                }
                State::Planning { .. } => {
                    let planning = |ui: &mut Ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr("folder_sync.planning")).color(pal.text_dim),
                            )
                            .truncate(),
                        );
                        ui.spinner();
                    };
                    let cancel = |ui: &mut Ui| {
                        widgets::secondary_button(ui, tr("btn.cancel")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                    };
                    match self.last.clone() {
                        // The plan it replaces stays where it was, out of reach, with the
                        // buttons of a preview: only what is listed changes when the new
                        // one is there.
                        Some(plan) => {
                            widgets::dialog_body(ui, dialog_id, |ui| {
                                self.policy_picker(ui, &mut action, true);
                                ui.add_enabled_ui(false, |ui| self.preview(ui, &plan));
                            });
                            widgets::dialog_footer(ui, |ui| {
                                // The same button, out of reach.
                                ui.add_enabled_ui(false, |ui| {
                                    let deletes = plan.deletions() > 0;
                                    apply_button(ui, tr("folder_sync.apply"), deletes)
                                });
                                if cancel(ui) {
                                    close = Some(false);
                                }
                                ui.add_enabled_ui(false, |ui| {
                                    widgets::secondary_button(ui, tr("folder_sync.export"))
                                });
                                planning(ui);
                            });
                        }
                        None => {
                            self.policy_picker(ui, &mut action, true);
                            ui.add_space(theme::space::SM as f32);
                            widgets::dialog_footer(ui, |ui| {
                                if cancel(ui) {
                                    close = Some(false);
                                }
                                planning(ui);
                            });
                        }
                    }
                }
                State::Failed(e) => {
                    let e = e.clone();
                    self.policy_picker(ui, &mut action, true);
                    ui.add_space(theme::space::SM as f32);
                    widgets::dialog_note_row(ui, Icon::Warning, pal.danger, |ui| {
                        ui.label(e);
                    });
                    widgets::dialog_footer(ui, |ui| {
                        if widgets::secondary_button(ui, tr("btn.close")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            close = Some(false);
                        }
                    });
                }
                State::Preview(plan) => {
                    let plan = plan.clone();
                    widgets::dialog_body(ui, dialog_id, |ui| {
                        self.policy_picker(ui, &mut action, true);
                        self.preview(ui, &plan);
                    });
                    widgets::dialog_footer(ui, |ui| {
                        let apply = ui.add_enabled_ui(plan.changes() > 0, |ui| {
                            apply_button(ui, tr("folder_sync.apply"), plan.deletions() > 0)
                        });
                        if apply.inner.clicked() {
                            action = Some(Step::Confirm(plan.clone()));
                        }
                        if widgets::secondary_button(ui, tr("btn.close")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            close = Some(false);
                        }
                        if plan.policy.mode != SyncMode::TwoWay
                            && widgets::secondary_button(ui, tr("folder_sync.export")).clicked()
                        {
                            action = Some(Step::Export(plan.clone()));
                        }
                    });
                }
                State::Confirm { plan, second, sure } => {
                    let destination = if plan.policy.mode == SyncMode::TwoWay {
                        self.names.join(" ↔ ")
                    } else {
                        self.names[plan.policy.destination()].clone()
                    };
                    let e = &plan.estimate;
                    if *second {
                        widgets::dialog_note_row(ui, Icon::Warning, pal.danger, |ui| {
                            ui.label(
                                RichText::new(trf(
                                    "folder_sync.confirm_large",
                                    &[("n", e.deletes.to_string()), ("root", destination.clone())],
                                ))
                                .color(pal.danger)
                                .strong(),
                            );
                        });
                        ui.add_space(theme::space::SM as f32);
                        widgets::checkbox(
                            ui,
                            sure,
                            trf("folder_sync.confirm_tick", &[("n", e.deletes.to_string())]),
                        );
                    } else {
                        // In the color of the button that applies it.
                        let color = if e.deletes > 0 {
                            pal.danger
                        } else {
                            pal.accent
                        };
                        widgets::dialog_note_row(ui, Icon::Warning, color, |ui| {
                            ui.label(
                                RichText::new(trf(
                                    "folder_sync.confirm",
                                    &[
                                        ("n", plan.changes().to_string()),
                                        ("root", destination.clone()),
                                    ],
                                ))
                                .strong(),
                            );
                        });
                        ui.add_space(theme::space::SM as f32);
                        ui.label(
                            RichText::new(trf(
                                "folder_sync.confirm_detail",
                                &[
                                    ("replaces", e.replaces.to_string()),
                                    ("deletes", e.deletes.to_string()),
                                ],
                            ))
                            .color(pal.text_dim),
                        );
                    }
                    let ready = !*second || *sure;
                    let mut go = false;
                    let mut back = false;
                    widgets::dialog_footer(ui, |ui| {
                        let apply = ui.add_enabled_ui(ready, |ui| {
                            apply_button(ui, tr("folder_sync.apply_now"), e.deletes > 0)
                        });
                        go = apply.inner.clicked();
                        back = widgets::secondary_button(ui, tr("btn.cancel")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape));
                    });
                    if go && !*second && plan.large_deletion() {
                        *second = true;
                    } else if go {
                        action = Some(Step::Apply(plan.clone()));
                    } else if back {
                        action = Some(Step::Back(plan.clone()));
                    }
                }
                State::Applying {
                    total,
                    plan,
                    stop,
                    done,
                    ..
                } => {
                    let n = done.load(Ordering::Relaxed);
                    let stopping = stop.load(Ordering::Relaxed);
                    ui.label(
                        RichText::new(trf(
                            "folder_sync.applying",
                            &[("done", n.to_string()), ("total", total.to_string())],
                        ))
                        .strong(),
                    );
                    // Operations are applied in plan order, so the next one is under way; after
                    // the last, the copies are checked once more.
                    let next = plan.operations.iter().filter(|o| o.action.changes()).nth(n);
                    if stopping || next.is_none() {
                        let key = if stopping {
                            "folder_sync.undoing"
                        } else {
                            "folder_sync.verifying"
                        };
                        ui.label(
                            RichText::new(tr(key))
                                .size(theme::size::dense())
                                .color(pal.text_dim),
                        );
                    } else if let Some(o) = next {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{}  {}", tr(o.action.key()), o.path))
                                    .monospace()
                                    .size(theme::size::dense())
                                    .color(pal.text_dim),
                            )
                            .truncate(),
                        );
                    }
                    ui.add_space(theme::space::XS as f32);
                    ui.add(
                        egui::ProgressBar::new(n as f32 / (*total).max(1) as f32)
                            .fill(pal.accent)
                            .corner_radius(theme::radius::XS)
                            .desired_height(6.0),
                    );
                    widgets::dialog_footer(ui, |ui| {
                        let b = ui.add_enabled_ui(!stopping, |ui| {
                            widgets::secondary_button(ui, tr("btn.stop"))
                        });
                        if b.inner.clicked() {
                            stop.store(true, Ordering::Relaxed);
                        }
                    });
                }
                State::Done { outcome, rescan } => {
                    outcome_ui(ui, outcome);
                    let changed = *rescan;
                    widgets::dialog_footer(ui, |ui| {
                        if widgets::secondary_button(ui, tr("btn.close")).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            close = Some(changed);
                        }
                    });
                }
            }
            if let Some(m) = &self.message {
                ui.label(
                    RichText::new(m)
                        .size(theme::size::small())
                        .color(pal.text_dim),
                );
            }
            // The title's close button does what the footer's way out does.
            // Closing wins over whatever the body was about to start.
            if dismissed && close.is_none() {
                match &self.state {
                    State::Confirm { plan, .. } => action = Some(Step::Back(plan.clone())),
                    State::Applying { .. } => {}
                    State::Done { rescan, .. } => close = Some(*rescan),
                    State::Unfinished(recovery) => close = Some(recovery.changed),
                    _ => close = Some(false),
                }
                if close.is_some() {
                    action = None;
                }
            }
        });
        widgets::fit_dialog(ui.ctx(), dialog_id, shown.response.rect.height());
        match action {
            Some(Step::Replan) => self.replan(),
            Some(Step::ChooseBaseline) => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(tr("folder_sync.choose_baseline"))
                    .ask_folder()
                {
                    self.baseline = Some(path);
                    self.policy = SyncPolicy::TWO_WAY;
                    self.replan();
                }
            }
            Some(Step::Confirm(plan)) => {
                self.state = State::Confirm {
                    plan,
                    second: false,
                    sure: false,
                }
            }
            Some(Step::Back(plan)) => self.state = State::Preview(plan),
            Some(Step::Apply(plan)) => self.start_apply(plan),
            Some(Step::Export(plan)) => self.export(&plan),
            None => {}
        }
        if close.is_some() {
            self.stop();
        }
        close
    }

    /// The two folders, each after the chip of its side.
    fn roots_line(&self, ui: &mut Ui) {
        let paths: Vec<(usize, &str)> = self
            .names
            .iter()
            .enumerate()
            .map(|(s, name)| (s, name.as_str()))
            .collect();
        widgets::side_paths(ui, "sync_roots", 2, &paths);
    }

    /// The direction and kind of synchronization, as a strip of choices, and the note that
    /// nothing has been changed yet.
    fn policy_picker(&mut self, ui: &mut Ui, action: &mut Option<Step>, enabled: bool) {
        let pal = widgets::pal(ui);
        ui.add_enabled_ui(enabled, |ui| {
            // Same radius as the pills inside, so the track and the selected pill share one shape.
            egui::Frame::new()
                .fill(pal.control_group)
                .corner_radius(theme::radius::MD)
                .inner_margin(Margin::same(theme::space::XXS))
                .show(ui, |ui| {
                    // (label, allowed, selected, two-way) for each choice.
                    let mut choices: Vec<(&str, bool, bool, Option<SyncPolicy>)> = SyncPolicy::ALL
                        .into_iter()
                        // A side that may not be changed cannot be the destination.
                        .map(|p| {
                            (
                                tr(p.key()),
                                self.writable[p.destination()],
                                self.policy == p,
                                Some(p),
                            )
                        })
                        .collect();
                    if self.allow_two_way {
                        choices.push((
                            tr("folder_sync.two_way"),
                            true,
                            self.policy == SyncPolicy::TWO_WAY,
                            None,
                        ));
                    }
                    let gap = 2.0;
                    let widths: Vec<f32> = choices
                        .iter()
                        .map(|c| widgets::segment_button_width(ui, c.0))
                        .collect();
                    let room = ui.available_width();
                    let one_row = widths.iter().sum::<f32>() + gap * (widths.len() - 1) as f32;
                    // On one row when they fit; else in even columns, so long labels (German)
                    // still make a tidy block rather than a ragged last row.
                    let (columns, cell) = if one_row <= room {
                        (choices.len(), 0.0)
                    } else {
                        let widest = widths.iter().copied().fold(0.0, f32::max);
                        let n = (((room + gap) / (widest + gap)).floor() as usize)
                            .clamp(1, choices.len());
                        (n, (room - gap * (n - 1) as f32) / n as f32)
                    };
                    ui.spacing_mut().item_spacing = vec2(gap, gap);
                    for row in choices.chunks(columns) {
                        ui.horizontal(|ui| {
                            for &(label, allowed, selected, policy) in row {
                                let clicked =
                                    widgets::segment_button(ui, allowed, selected, label, cell)
                                        .clicked();
                                match policy {
                                    Some(p) if clicked && self.policy != p => {
                                        self.policy = p;
                                        *action = Some(Step::Replan);
                                    }
                                    None if clicked => *action = Some(Step::ChooseBaseline),
                                    _ => {}
                                }
                            }
                        });
                    }
                });
            if self.policy == SyncPolicy::TWO_WAY {
                if let Some(path) = &self.baseline {
                    ui.label(trf(
                        "folder_sync.baseline_path",
                        &[("path", path.display().to_string())],
                    ));
                }
            } else if cfg!(unix)
                && widgets::checkbox(ui, &mut self.scope.copy_links, tr("folder_sync.copy_links"))
                    .on_hover_text(tr("folder_sync.copy_links_tip"))
                    .changed()
            {
                *action = Some(Step::Replan);
            }
        });
        ui.add_space(theme::space::SM as f32);
        widgets::dialog_note_row(ui, Icon::Eye, pal.accent, |ui| {
            ui.label(
                RichText::new(tr("folder_sync.preview_only"))
                    .color(pal.accent)
                    .strong(),
            );
        });
        ui.add_space(theme::space::SM as f32);
    }

    fn preview(&mut self, ui: &mut Ui, plan: &SyncPlan) {
        let pal = widgets::pal(ui);
        let e = &plan.estimate;
        if plan.changes() == 0 {
            widgets::dialog_note_row(ui, Icon::Check, pal.success, |ui| {
                ui.label(tr("folder_sync.nothing"));
            });
        } else {
            // What the plan does: its share of each kind of change as one bar, in the colors
            // of the rows and filters below, with the same in words under it.
            share_bar(
                ui,
                &[
                    (e.create_dirs, Action::CreateDir),
                    (e.copies, Action::Copy),
                    (e.replaces, Action::Replace),
                    (e.deletes, Action::Delete),
                ],
            );
            ui.add_space(theme::space::XS as f32);
            ui.label(
                RichText::new(trf(
                    "folder_sync.summary",
                    &[
                        ("dirs", e.create_dirs.to_string()),
                        ("copies", e.copies.to_string()),
                        ("replaces", e.replaces.to_string()),
                        ("deletes", e.deletes.to_string()),
                        ("bytes", fmt_size(Some(e.bytes))),
                    ],
                ))
                .size(theme::size::dense())
                .color(pal.text),
            );
            if e.renames > 0 {
                ui.label(
                    RichText::new(trf(
                        "folder_sync.summary_renames",
                        &[("n", e.renames.to_string())],
                    ))
                    .size(theme::size::small())
                    .color(pal.text_dim),
                );
            }
        }
        for w in &plan.warnings {
            ui.add_space(theme::space::XS as f32);
            widgets::dialog_note_row(ui, Icon::Warning, pal.warning, |ui| {
                ui.label(w.text());
            });
        }
        if plan.operations.is_empty() {
            return;
        }
        // a new plan may have nothing of the group shown
        if self.renames && e.renames == 0 {
            self.renames = false;
        }
        if self.shown.is_some_and(|a| plan.count(a) == 0) {
            self.shown = None;
        }
        ui.add_space(widgets::SECTION_GAP);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            let all = Some(plan.operations.len());
            let all_on = self.shown.is_none() && !self.renames;
            if widgets::filter_chip(ui, all_on, tr("folder_sync.all"), all, None).clicked() {
                (self.shown, self.renames) = (None, false);
            }
            for a in Action::ALL {
                let n = plan.count(a);
                let on = self.shown == Some(a) && !self.renames;
                let dot = Some(share_color(a, &pal));
                if n > 0 && widgets::filter_chip(ui, on, tr(a.key()), Some(n), dot).clicked() {
                    (self.shown, self.renames) = (Some(a), false);
                }
            }
            let renames = tr("folder_sync.action_rename");
            // Renames are copies, so they have no part of the bar of their own, and no dot.
            if e.renames > 0
                && widgets::filter_chip(ui, self.renames, renames, Some(e.renames), None)
                    .on_hover_text(tr("tip.sync_renames"))
                    .clicked()
            {
                (self.shown, self.renames) = (None, true);
            }
        });
        ui.add_space(theme::space::XS as f32);
        let listed: Vec<usize> = (0..plan.operations.len())
            .filter(|&i| {
                let o = &plan.operations[i];
                if self.renames {
                    o.action == Action::Copy && o.renamed.is_some()
                } else {
                    self.shown.is_none_or(|a| o.action == a)
                }
            })
            .collect();
        if self.picked.is_some_and(|i| !listed.contains(&i)) {
            self.picked = None;
        }
        widgets::dialog_list(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 1.0;
            // As tall as the paths, which follow the size of the text style they are in.
            let row_height =
                row_height().max(ui.text_style_height(&egui::TextStyle::Monospace) + 8.0);
            let dialog_id = self.id.with("sync");
            let list = egui::ScrollArea::vertical()
                .max_height(widgets::fitted_list_height(ui.ctx(), dialog_id, 280.0))
                .auto_shrink([false, true])
                .show_rows(ui, row_height, listed.len(), |ui, range| {
                    for &i in &listed[range] {
                        let picked = self.picked == Some(i);
                        if self.operation_row(ui, &plan.operations[i], picked, row_height) {
                            self.picked = Some(i);
                        }
                    }
                });
            widgets::list_shown(ui.ctx(), dialog_id, list.inner_rect.height());
        });
        if let Some(o) = self.picked.and_then(|i| plan.operations.get(i)) {
            self.detail(ui, plan, o);
        }
    }

    /// One operation of the plan: what it does as a badge in its color, how much it
    /// copies, and the path, each in a column of its own. The whole row picks it and is
    /// the one thing named to assistive technologies; whether it was clicked.
    fn operation_row(&self, ui: &mut Ui, o: &SyncOperation, picked: bool, height: f32) -> bool {
        let pal = widgets::pal(ui);
        let action = if self.renames {
            tr("folder_sync.action_rename")
        } else {
            tr(o.action.key())
        };
        let path = match (o.action, &o.renamed) {
            (Action::Copy, Some(from)) => format!("{from} → {}", o.path),
            (_, Some(to)) => format!("{} → {to}", o.path),
            _ => o.path.clone(),
        };
        let path = if let Some(side) = o.from.filter(|_| o.action.changes()) {
            let s = side.index();
            format!("{} → {}  |  {path}", side_name(s, 2), side_name(1 - s, 2))
        } else {
            path
        };
        let size = if o.bytes > 0 {
            fmt_size(Some(o.bytes))
        } else {
            String::new()
        };
        let (rect, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let resp = resp.on_hover_text(tr(o.reason.key()));
        resp.widget_info(|| {
            let name = format!("{action}  {size}  {path}");
            egui::WidgetInfo::selected(egui::Role::Button, true, picked, name)
        });
        if !ui.is_rect_visible(rect) {
            return resp.clicked();
        }
        let fill = if picked {
            pal.item_selected
        } else if resp.hovered() || resp.has_focus() {
            pal.item_hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, theme::radius::SM, fill);
        let cut = Some(egui::TextWrapMode::Truncate);
        let mid = rect.center().y;
        // The badge, cut short where a language's word for the action is longer than it.
        let color = action_color(o.action, &pal);
        let left = rect.left() + theme::space::SM as f32;
        let badge = egui::WidgetText::from(action).into_galley(
            ui,
            cut,
            BADGE_WIDTH - 2.0 * BADGE_PADDING,
            theme::semibold(theme::size::small()),
        );
        let badge_size = widgets::chip_size(&badge).min(vec2(f32::INFINITY, rect.height()));
        let badge_rect =
            egui::Rect::from_min_size(egui::pos2(left, mid - badge_size.y / 2.0), badge_size);
        widgets::paint_chip(
            ui.painter(),
            badge_rect,
            badge,
            color,
            widgets::tint(ui, color),
        );
        let size_right = left + BADGE_WIDTH + SIZE_WIDTH;
        ui.painter().text(
            egui::pos2(size_right, mid),
            egui::Align2::RIGHT_CENTER,
            size,
            egui::FontId::proportional(theme::size::small()),
            pal.text_dim,
        );
        let path_left = size_right + theme::space::LG as f32;
        let font = egui::FontId::monospace(theme::size::dense());
        let galley = egui::WidgetText::from(path.as_str()).into_galley(
            ui,
            cut,
            (rect.right() - path_left - theme::space::SM as f32).max(24.0),
            font,
        );
        ui.painter().galley(
            egui::pos2(path_left, mid - galley.size().y / 2.0),
            galley,
            pal.text,
        );
        resp.clicked()
    }

    /// What the picked operation finds on each side, and why it is in the plan.
    fn detail(&self, ui: &mut Ui, plan: &SyncPlan, o: &SyncOperation) {
        let pal = widgets::pal(ui);
        ui.add_space(theme::space::SM as f32);
        widgets::dialog_list(ui)
            .fill(Color32::TRANSPARENT)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(&o.path)
                            .monospace()
                            .size(theme::size::dense())
                            .strong(),
                    );
                    let risk = if o.action.destructive() {
                        (tr("folder_sync.risk_destructive"), pal.danger)
                    } else if o.action.changes() {
                        (tr("folder_sync.risk_adds"), pal.success)
                    } else {
                        (tr("folder_sync.risk_none"), pal.text_dim)
                    };
                    widgets::chip(ui, risk.0, risk.1, widgets::tint(ui, risk.1));
                });
                ui.label(RichText::new(tr(o.reason.key())).color(pal.text_dim));
                if let Some(other) = &o.renamed {
                    let (from, to) = if o.action == Action::Copy {
                        (other.as_str(), o.path.as_str())
                    } else {
                        (o.path.as_str(), other.as_str())
                    };
                    ui.label(trf(
                        "folder_sync.renamed_detail",
                        &[("from", from.to_string()), ("to", to.to_string())],
                    ));
                }
                ui.add_space(theme::space::XS as f32);
                let (s, d) = o.direction(plan.policy);
                egui::Grid::new(self.id.with("sync_detail"))
                    .spacing(vec2(theme::space::XL as f32, 2.0))
                    .show(ui, |ui| {
                        for (key, side, found) in [
                            ("folder_sync.source", s, &o.source),
                            ("folder_sync.destination", d, &o.destination),
                        ] {
                            ui.label(
                                RichText::new(trf(key, &[("side", self.names[side].clone())]))
                                    .size(theme::size::small())
                                    .color(pal.text_dim),
                            );
                            ui.label(describe(found));
                            ui.end_row();
                        }
                    });
            });
    }
}

/// Least height of one operation in the preview's list.
fn row_height() -> f32 {
    26.0 + crate::ui::theme::grow()
}
/// Room for the badge naming what an operation does, and for how much it copies.
const BADGE_WIDTH: f32 = 124.0;
const BADGE_PADDING: f32 = 8.0;
const SIZE_WIDTH: f32 = 68.0;

/// The dialog's name, where its title has no close button (busy / recovery).
fn title(ui: &mut Ui) {
    widgets::dialog_heading(ui, tr("folder_sync.title"));
}

/// Diameter of the color dot that keys a filter to its part of [`share_bar`].
const DOT: f32 = 7.0;

/// The color dot of a kind of change, centered on `center`; dimmed when `ui` is disabled.
fn paint_dot(ui: &Ui, center: egui::Pos2, color: Color32) {
    let fill = if ui.is_enabled() {
        color
    } else {
        widgets::pal(ui).text_disabled
    };
    ui.painter().circle_filled(center, DOT / 2.0, fill);
}

/// The color of `a` as a fill, in [`share_bar`] and on its filter's dot: as [`action_color`],
/// but a folder to make in a softer, still opaque green than a file to copy, so the two adding
/// kinds stay apart side by side in either theme. Kept apart from [`action_color`] on purpose:
/// text, as on the rows' badges, keeps the full color, which a softer green would leave too
/// faint to read.
fn share_color(a: Action, pal: &theme::Palette) -> Color32 {
    match a {
        Action::CreateDir => pal.success.lerp_to_gamma(pal.background, 0.4),
        _ => action_color(a, pal),
    }
}

/// How wide each of `counts` is drawn in a bar `width` wide with `gap` between them: in
/// proportion to its count, but never narrower than [`SLIVER`] (or an equal share, where even
/// that does not fit), so a kind with a small share still shows. The widths and gaps fill the
/// bar exactly; none when there is no room.
fn share_widths(counts: &[usize], width: f32, gap: f32) -> Vec<f32> {
    let total: usize = counts.iter().sum();
    let room = width - gap * counts.len().saturating_sub(1) as f32;
    if total == 0 || counts.is_empty() || room <= 0.0 {
        return Vec::new();
    }
    let min = SLIVER.min(room / counts.len() as f32);
    // Kinds whose share would be narrower than the sliver get the sliver, set aside first; the
    // rest of the room is shared in proportion among the others. Setting one aside narrows
    // the rest, so this repeats until no more fall short, at most once a kind.
    let mut sliver = vec![false; counts.len()];
    loop {
        let set_aside = sliver.iter().filter(|&&s| s).count() as f32 * min;
        let others: usize = counts
            .iter()
            .zip(&sliver)
            .filter(|(_, &s)| !s)
            .map(|(n, _)| n)
            .sum();
        let left = room - set_aside;
        let mut more = false;
        for (i, &n) in counts.iter().enumerate() {
            if !sliver[i] && (others == 0 || left * n as f32 / (others as f32) < min) {
                sliver[i] = true;
                more = true;
            }
        }
        if !more {
            return counts
                .iter()
                .zip(&sliver)
                .map(|(&n, &s)| {
                    if s {
                        min
                    } else {
                        left * n as f32 / others as f32
                    }
                })
                .collect();
        }
    }
}

/// The narrowest a kind of change is drawn in [`share_bar`].
const SLIVER: f32 = 6.0;

/// One thin bar split in proportion to how many of each kind of change the plan makes, so
/// its shape (mostly adds, or mostly deletes) reads at a glance. Hovering tells the numbers.
fn share_bar(ui: &mut Ui, parts: &[(usize, Action)]) {
    let pal = widgets::pal(ui);
    let height = 6.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let r = (height / 2.0) as u8;
    ui.painter().rect_filled(rect, r, pal.control_group);
    let shown: Vec<_> = parts.iter().filter(|&&(n, _)| n > 0).collect();
    let gap = 2.0;
    let counts: Vec<usize> = shown.iter().map(|&&(n, _)| n).collect();
    let widths = share_widths(&counts, rect.width(), gap);
    if widths.is_empty() {
        return;
    }
    let mut x = rect.left();
    for (i, (&&(_, a), &w)) in shown.iter().zip(&widths).enumerate() {
        let seg = egui::Rect::from_min_size(egui::pos2(x, rect.top()), vec2(w, height));
        let (first, last) = (i == 0, i == shown.len() - 1);
        let corners = egui::CornerRadius {
            nw: if first { r } else { 0 },
            sw: if first { r } else { 0 },
            ne: if last { r } else { 0 },
            se: if last { r } else { 0 },
        };
        ui.painter().rect_filled(seg, corners, share_color(a, &pal));
        x += w + gap;
    }
    resp.on_hover_ui(|ui| {
        for &&(n, a) in &shown {
            ui.horizontal(|ui| {
                let (spot, _) = ui.allocate_exact_size(vec2(DOT, DOT), Sense::hover());
                paint_dot(ui, spot.center(), share_color(a, &pal));
                ui.label(format!("{} {n}", tr(a.key())));
            });
        }
    });
}

enum Step {
    Replan,
    ChooseBaseline,
    Confirm(Arc<SyncPlan>),
    Back(Arc<SyncPlan>),
    Apply(Arc<SyncPlan>),
    Export(Arc<SyncPlan>),
}

/// A filled button, red when it deletes, so applying never looks like previewing.
fn apply_button(ui: &mut Ui, label: &str, deletes: bool) -> egui::Response {
    widgets::commit_button(ui, label, deletes)
}

/// The color of `a` for text: its badge on a row. See [`share_color`] for its fills.
fn action_color(a: Action, pal: &theme::Palette) -> Color32 {
    match a {
        Action::Delete | Action::RemoveDir => pal.danger,
        Action::Replace | Action::Conflict => pal.warning,
        Action::Skip => pal.text_dim,
        Action::CreateDir | Action::Copy => pal.success,
    }
}

fn describe(p: &Precondition) -> String {
    let what = match p.kind {
        Kind::Missing => tr("folder_sync.kind_missing").to_string(),
        Kind::File => trf("folder_sync.kind_file", &[("size", fmt_size(p.size))]),
        Kind::Dir => tr("folder_sync.kind_dir").to_string(),
        Kind::Link => tr("folder_sync.kind_link").to_string(),
        Kind::Other => tr("folder_sync.kind_other").to_string(),
        Kind::Unreadable => tr("folder_sync.kind_unreadable").to_string(),
    };
    match &p.sha256 {
        Some(h) => format!("{what} · SHA-256 {}", &h[..h.len().min(12)]),
        None => what,
    }
}

fn outcome_ui(ui: &mut Ui, outcome: &SyncOutcome) {
    let pal = widgets::pal(ui);
    match outcome {
        SyncOutcome::Applied { changes, kept } => {
            widgets::dialog_note_row(ui, Icon::Check, pal.success, |ui| {
                ui.label(
                    RichText::new(trf("folder_sync.done", &[("n", changes.to_string())])).strong(),
                );
            });
            if !kept.is_empty() {
                ui.label(trf("folder_sync.kept", &[("n", kept.len().to_string())]));
                list(ui, kept.iter().map(String::as_str));
            }
        }
        SyncOutcome::NotApplied(_, errors) => {
            widgets::dialog_note_row(ui, Icon::Warning, pal.warning, |ui| {
                ui.label(RichText::new(tr("folder_sync.not_applied")).strong());
            });
            list(ui, errors.iter().map(String::as_str));
        }
        SyncOutcome::Stopped {
            reason, rollback, ..
        } if rollback.complete() => {
            let text = match reason {
                None => trf(
                    "folder_sync.stopped_undone",
                    &[("n", rollback.restored.to_string())],
                ),
                Some(r) => trf("folder_sync.failed_undone", &[("reason", r.clone())]),
            };
            widgets::dialog_note_row(ui, Icon::Warning, pal.warning, |ui| {
                ui.label(text);
            });
        }
        SyncOutcome::Stopped {
            reason, rollback, ..
        } => {
            widgets::dialog_note_row(ui, Icon::Warning, pal.danger, |ui| {
                ui.label(
                    RichText::new(tr("folder_sync.recovery_required"))
                        .color(pal.danger)
                        .strong(),
                );
                if let Some(r) = reason {
                    ui.label(r);
                }
            });
            let path = rollback
                .journal
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            ui.label(trf("folder_sync.recovery_detail", &[("path", path)]));
            let failed: Vec<String> = rollback
                .failed
                .iter()
                .map(|(p, e)| format!("{p}: {e}"))
                .collect();
            list(ui, failed.iter().map(String::as_str));
            ui.label(tr("folder_sync.recovery_next"));
        }
    }
}

fn list<'a>(ui: &mut Ui, lines: impl Iterator<Item = &'a str>) {
    let pal = widgets::pal(ui);
    egui::ScrollArea::vertical()
        .max_height(widgets::list_height(ui.ctx(), 160.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for l in lines.take(200) {
                ui.label(
                    RichText::new(l)
                        .monospace()
                        .size(theme::size::small())
                        .color(pal.text_dim),
                );
            }
        });
}

/// Synchronizations that did not finish, offered to be undone or forgotten.
pub struct Recovery {
    list: Vec<Unfinished>,
    /// What happened to the last one dealt with.
    result: Option<(String, bool)>,
    /// Whether folders were changed by undoing.
    pub changed: bool,
    job: Option<Job>,
}

/// One being undone, or forgotten when `undo` is off, on another thread.
struct Job {
    at: usize,
    item: Unfinished,
    undo: bool,
    handle: JoinHandle<Result<RollbackOutcome, String>>,
}

impl Recovery {
    /// Those under the settings folder, all of them.
    pub fn all() -> Recovery {
        let list = folder_sync::journal_root()
            .map(|r| folder_sync::unfinished(&r))
            .unwrap_or_default();
        Recovery {
            list,
            result: None,
            changed: false,
            job: None,
        }
    }

    /// Those that changed one of `roots`.
    fn for_roots(roots: &[PathBuf]) -> Recovery {
        let same = |a: &Path, b: &Path| {
            std::fs::canonicalize(a)
                .ok()
                .is_some_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
        };
        let mut r = Recovery::all();
        r.list.retain(|u| {
            u.roots
                .iter()
                .any(|j| roots.iter().any(|root| same(j, root)))
        });
        r
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty() && self.result.is_none()
    }

    /// Whether one is being undone or forgotten now.
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn start(&mut self, at: usize, undo: bool) {
        let item = self.list.remove(at);
        let u = item.clone();
        let handle = std::thread::spawn(move || {
            if undo {
                Ok(folder_sync::recover(&u))
            } else {
                folder_sync::discard(&u)
                    .map(|()| RollbackOutcome::default())
                    .map_err(|e| e.to_string())
            }
        });
        self.result = None;
        self.job = Some(Job {
            at,
            item,
            undo,
            handle,
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = self.job.take_if(|j| j.handle.is_finished()) else {
            if self.job.is_some() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        };
        let result = job
            .handle
            .join()
            .unwrap_or_else(|_| Err(tr("status.error").to_string()));
        let mut put_back = || {
            self.list
                .insert(job.at.min(self.list.len()), job.item.clone())
        };
        self.result = Some(match result {
            Ok(r) if job.undo => {
                self.changed |= r.restored > 0;
                if r.complete() {
                    (tr("folder_sync.recovered").to_string(), true)
                } else {
                    put_back();
                    let path = r
                        .journal
                        .as_deref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    let mut text = format!(
                        "{} {}",
                        tr("folder_sync.recovery_required"),
                        trf("folder_sync.recovery_detail", &[("path", path)])
                    );
                    for (p, e) in &r.failed {
                        text.push_str(&format!("\n{p}: {e}"));
                    }
                    text.push_str(&format!("\n{}", tr("folder_sync.recovery_next")));
                    (text, false)
                }
            }
            Ok(_) => (tr("folder_sync.discarded").to_string(), true),
            Err(e) => {
                put_back();
                (e, false)
            }
        });
    }

    /// Lists them with their choices; whether all are dealt with.
    pub fn ui(&mut self, ui: &mut Ui) -> bool {
        self.poll(ui.ctx());
        let pal = widgets::pal(ui);
        if let Some((text, ok)) = &self.result {
            ui.label(RichText::new(text).color(if *ok { pal.success } else { pal.danger }));
        }
        if let Some(job) = &self.job {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr(if job.undo {
                    "folder_sync.undoing"
                } else {
                    "folder_sync.forgetting"
                }));
            });
            return false;
        }
        let mut chosen: Option<(usize, bool)> = None;
        for (i, u) in self.list.iter().enumerate() {
            ui.add_space(theme::space::XS as f32);
            widgets::dialog_note_row(ui, Icon::Warning, pal.warning, |ui| {
                ui.label(RichText::new(tr("folder_sync.unfinished_title")).strong());
                ui.label(trf(
                    "folder_sync.unfinished",
                    &[
                        ("left", u.roots[0].display().to_string()),
                        ("right", u.roots[1].display().to_string()),
                        ("n", u.changes.to_string()),
                        (
                            "root",
                            if u.two_way {
                                format!("{} ↔ {}", u.roots[0].display(), u.roots[1].display())
                            } else {
                                u.roots[u.destination].display().to_string()
                            },
                        ),
                    ],
                ));
                ui.add_space(theme::space::XS as f32);
                ui.horizontal(|ui| {
                    if widgets::primary_button(ui, tr("folder_sync.recover")).clicked() {
                        chosen = Some((i, true));
                    }
                    if widgets::danger_button(ui, tr("folder_sync.discard")).clicked() {
                        chosen = Some((i, false));
                    }
                });
            });
        }
        if let Some((i, undo)) = chosen {
            self.start(i, undo);
            return false;
        }
        self.list.is_empty()
    }

    /// Shown by itself, as at startup; whether to keep showing it.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        let mut keep = true;
        widgets::modal(ctx, egui::Id::unique("sync_recovery")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::FORM);
            title(ui);
            self.ui(ui);
            widgets::dialog_footer(ui, |ui| {
                let label = if self.list.is_empty() {
                    tr("btn.close")
                } else {
                    tr("folder_sync.later")
                };
                let busy = self.busy();
                let b = ui.add_enabled_ui(!busy, |ui| widgets::secondary_button(ui, label));
                if b.inner.clicked() || (!busy && ui.input(|i| i.key_pressed(Key::Escape))) {
                    keep = false;
                }
            });
        });
        keep
    }
}

#[cfg(test)]
mod tests {
    use super::{share_widths, SLIVER};

    /// The parts fill the bar with their gaps, in proportion, and a small share keeps a sliver.
    #[test]
    fn shares_fill_the_bar_and_keep_a_sliver() {
        let widths = share_widths(&[1, 2, 1, 2], 306.0, 2.0);
        assert_eq!(widths.len(), 4);
        let total: f32 = widths.iter().sum::<f32>() + 3.0 * 2.0;
        assert!((total - 306.0).abs() < 0.01, "{widths:?}");
        assert!((widths[1] - 2.0 * widths[0]).abs() < 0.01, "{widths:?}");

        let widths = share_widths(&[1, 10_000], 400.0, 2.0);
        assert!(widths[0] >= SLIVER, "a small share disappears: {widths:?}");
        assert!((widths.iter().sum::<f32>() + 2.0 - 400.0).abs() < 0.01);

        // Several small kinds beside a large one each keep the whole sliver, which a
        // rescale after raising them would shave off.
        let widths = share_widths(&[1, 1, 1, 10_000], 100.0, 2.0);
        for w in &widths[..3] {
            assert!((w - SLIVER).abs() < 0.001, "{widths:?}");
        }
        assert!((widths.iter().sum::<f32>() + 3.0 * 2.0 - 100.0).abs() < 0.01);
        // The large one is still in proportion among the rest.
        assert!(widths[3] > 70.0, "{widths:?}");
    }

    /// Where even the slivers do not fit, the kinds share the room equally.
    #[test]
    fn too_narrow_for_slivers_shares_equally() {
        let widths = share_widths(&[1, 50, 1000], 16.0, 2.0);
        assert_eq!(widths.len(), 3);
        for w in &widths {
            assert!((w - 4.0).abs() < 0.001, "{widths:?}");
        }
    }

    /// No room, or nothing to show, draws no parts rather than ones of negative width.
    #[test]
    fn no_parts_without_room_or_counts() {
        assert!(share_widths(&[1, 1, 1, 1], 4.0, 2.0).is_empty());
        assert!(share_widths(&[], 100.0, 2.0).is_empty());
        assert!(share_widths(&[0, 0], 100.0, 2.0).is_empty());
    }
}
