//! Tools → Operation History: unfinished folder syncs and abandoned session snapshots.

use crate::core::folder_sync::{self, Unfinished};
use crate::core::merge_journal;
use crate::core::operation_history::{self, OpKind, OpState, OperationSummary};
use crate::core::recovery;
use crate::i18n::{tr, trf};
use crate::ui::icons::Icon;
use crate::ui::{theme, widgets};
use egui::Ui;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Duration;

/// Height of the list of operations before it scrolls.
const LIST_HEIGHT: f32 = 280.0;
/// Height of the selected operation's preview before it scrolls.
const PREVIEW_HEIGHT: f32 = 120.0;

/// Filter chips in the dialog.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryFilter {
    #[default]
    All,
    Recoverable,
    Failed,
}

/// Confirm before discarding recovery material or applying a sync undo (writes).
#[derive(Clone)]
enum Confirm {
    DiscardSync(Unfinished),
    DiscardSession(PathBuf),
    RecoverSync(Unfinished),
    DiscardMerge(merge_journal::Unfinished),
    RecoverMerge(merge_journal::Unfinished),
}

/// Background undo or discard of a sync or merge journal.
struct SyncJob {
    handle: JoinHandle<Result<folder_sync::RollbackOutcome, String>>,
    /// True when the job undoes changes; false when it only discards the journal.
    undo: bool,
    /// True when undoing a folder merge (not a folder sync).
    merge: bool,
}

pub struct OperationHistoryDialog {
    rows: Vec<OperationSummary>,
    filter: HistoryFilter,
    selected: Option<usize>,
    confirm: Option<Confirm>,
    job: Option<SyncJob>,
    /// Last action message and whether it is an error.
    result: Option<(String, bool)>,
    /// Session snapshot the app should offer to restore (taken on Restore).
    pub restore_session: Option<recovery::Found>,
    /// Sync recovery changed folders.
    pub sync_changed: bool,
}

impl OperationHistoryDialog {
    pub fn open() -> Self {
        Self {
            rows: operation_history::list(),
            filter: HistoryFilter::All,
            selected: None,
            confirm: None,
            job: None,
            result: None,
            restore_session: None,
            sync_changed: false,
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn refresh(&mut self) {
        let sel_loc = self
            .selected
            .and_then(|i| self.rows.get(i).map(|r| r.location.clone()));
        self.rows = operation_history::list();
        self.selected = sel_loc.and_then(|loc| self.rows.iter().position(|r| r.location == loc));
    }

    fn visible(&self) -> Vec<(usize, &OperationSummary)> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| match self.filter {
                HistoryFilter::All => true,
                HistoryFilter::Recoverable => r.state == OpState::Recoverable && r.recoverable,
                HistoryFilter::Failed => r.state == OpState::Failed,
            })
            .collect()
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = self.job.take_if(|j| j.handle.is_finished()) else {
            if self.job.is_some() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        };
        match job
            .handle
            .join()
            .unwrap_or_else(|_| Err(tr("status.error").to_string()))
        {
            Ok(out) if job.undo => {
                self.sync_changed = true;
                if !out.failed.is_empty() {
                    let msg = out
                        .failed
                        .into_iter()
                        .map(|(p, e)| format!("{p}: {e}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    self.result = Some((msg, true));
                } else {
                    let key = if job.merge {
                        "op_history.merge_recovered"
                    } else {
                        "op_history.sync_recovered"
                    };
                    self.result = Some((tr(key).to_string(), false));
                }
            }
            Ok(_) => {
                self.result = Some((tr("op_history.discarded").to_string(), false));
            }
            Err(e) => self.result = Some((e, true)),
        }
        self.refresh();
    }

    /// Draws the dialog. Returns false when it should close.
    pub fn ui(&mut self, ctx: &egui::Context) -> bool {
        self.poll(ctx);
        let mut open = true;
        let mut close = false;
        let modal = widgets::modal(ctx, egui::Id::unique("operation_history")).show(ctx, |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::WIDE);
            if widgets::dialog_title_info(ui, tr("op_history.title")) && !self.busy() {
                close = true;
            }
            widgets::dialog_hint(ui, tr("op_history.help"));
            ui.add_space(widgets::SECTION_GAP);

            let failed_n = self
                .rows
                .iter()
                .filter(|r| r.state == OpState::Failed)
                .count();
            let recoverable_n = self
                .rows
                .iter()
                .filter(|r| r.state == OpState::Recoverable && r.recoverable)
                .count();
            ui.horizontal(|ui| {
                // As tall as the buttons at its end, so the chips are centred on their line.
                ui.set_min_height(widgets::icon_button_size(ui).y);
                ui.spacing_mut().item_spacing.x = theme::space::SM as f32;
                for (f, key, n) in [
                    (HistoryFilter::All, "op_history.filter_all", self.rows.len()),
                    (
                        HistoryFilter::Recoverable,
                        "op_history.filter_recoverable",
                        recoverable_n,
                    ),
                    (HistoryFilter::Failed, "op_history.filter_failed", failed_n),
                ] {
                    if widgets::filter_chip(ui, self.filter == f, tr(key), Some(n), None).clicked()
                    {
                        self.filter = f;
                        self.selected = None;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = theme::space::MD as f32;
                    if widgets::bar_secondary_button_enabled(
                        ui,
                        !self.busy(),
                        tr("op_history.refresh"),
                    )
                    .clicked()
                    {
                        self.refresh();
                        self.result = None;
                    }
                    if failed_n > 0
                        && widgets::bar_secondary_button_enabled(
                            ui,
                            !self.busy(),
                            tr("op_history.clear_failed"),
                        )
                        .on_hover_text(tr("op_history.clear_failed_tip"))
                        .clicked()
                    {
                        self.clear_failed();
                    }
                });
            });

            ui.add_space(widgets::SECTION_GAP);
            let visible: Vec<(usize, String)> = self
                .visible()
                .into_iter()
                .map(|(i, row)| {
                    let kind = match row.kind {
                        OpKind::FolderSync => tr("op_history.kind_sync"),
                        OpKind::FolderMerge => tr("op_history.kind_merge"),
                        OpKind::Session => tr("op_history.kind_session"),
                    };
                    let state = match row.state {
                        OpState::Recoverable => tr("op_history.state_recoverable"),
                        OpState::Failed => tr("op_history.state_failed"),
                    };
                    (i, format!("{kind}  {state}\n{}\n{}", row.title, row.detail))
                })
                .collect();
            widgets::dialog_list(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if visible.is_empty() {
                    widgets::dialog_empty(ui, tr("op_history.empty"));
                } else {
                    // As wide as the frame, so the scroll bar is at its right edge.
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, true])
                        .max_height(widgets::list_height(ui.ctx(), LIST_HEIGHT))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = theme::space::XS as f32;
                            for (i, label) in &visible {
                                let selected = self.selected == Some(*i);
                                if ui.selectable_label(selected, label).clicked() {
                                    self.selected = Some(*i);
                                }
                            }
                        });
                }
            });

            let selected_meta = self.selected.and_then(|i| {
                self.rows.get(i).map(|row| {
                    (
                        row.location_display.clone(),
                        row.recoverable,
                        row.session_path.is_some() || row.sync.is_some() || row.merge.is_some(),
                    )
                })
            });
            if let Some((loc, recoverable, _)) = &selected_meta {
                ui.add_space(widgets::SECTION_GAP);
                widgets::dialog_hint(ui, &trf("op_history.location", &[("path", loc.clone())]));
                widgets::dialog_hint(
                    ui,
                    if *recoverable {
                        tr("op_history.recovery_available")
                    } else {
                        tr("op_history.recovery_unavailable")
                    },
                );
            }
            if let Some(i) = self.selected {
                if let Some(row) = self.rows.get(i) {
                    let preview = match row.kind {
                        OpKind::Session => row
                            .session
                            .as_ref()
                            .map(operation_history::session_preview)
                            .unwrap_or_default(),
                        OpKind::FolderSync => row
                            .sync
                            .as_ref()
                            .map(operation_history::sync_preview)
                            .unwrap_or_default(),
                        OpKind::FolderMerge => row
                            .merge
                            .as_ref()
                            .map(merge_journal::preview)
                            .unwrap_or_default(),
                    };
                    if !preview.is_empty() {
                        ui.add_space(widgets::SECTION_GAP);
                        widgets::dialog_subheading(ui, tr("op_history.preview"));
                        widgets::dialog_list(ui).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, true])
                                .max_height(widgets::list_height(ui.ctx(), PREVIEW_HEIGHT))
                                .show(ui, |ui| {
                                    let dim = widgets::pal(ui).text_dim;
                                    for line in &preview {
                                        ui.label(
                                            egui::RichText::new(line)
                                                .monospace()
                                                .size(theme::size::small())
                                                .color(dim),
                                        );
                                    }
                                });
                        });
                    }
                }
            }

            if let Some((msg, err)) = &self.result {
                ui.add_space(widgets::SECTION_GAP);
                let p = widgets::pal(ui);
                let (icon, color) = if *err {
                    (Icon::Warning, p.danger)
                } else {
                    (Icon::Check, p.success)
                };
                widgets::dialog_note_row(ui, icon, color, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(msg).color(p.text)).wrap());
                });
            }

            if let Some(confirm) = self.confirm.clone() {
                self.confirm_ui(ui, confirm);
            }

            widgets::dialog_footer(ui, |ui| {
                let busy = self.busy() || self.confirm.is_some();
                let can_recover = selected_meta
                    .as_ref()
                    .is_some_and(|(_, recoverable, _)| *recoverable);
                let can_discard = selected_meta.as_ref().is_some_and(|(_, _, d)| *d);
                ui.add_enabled_ui(!busy && can_recover, |ui| {
                    if widgets::primary_button(ui, tr("op_history.recover")).clicked() {
                        if let Some(i) = self.selected {
                            self.start_recover(i);
                        }
                    }
                });
                ui.add_enabled_ui(!busy && can_discard, |ui| {
                    if widgets::danger_button(ui, tr("op_history.discard")).clicked() {
                        if let Some(i) = self.selected {
                            self.ask_discard(i);
                        }
                    }
                });
                if ui
                    .add_enabled_ui(!self.busy(), |ui| {
                        widgets::secondary_button(ui, tr("btn.close"))
                    })
                    .inner
                    .clicked()
                {
                    close = true;
                }
            });
        });
        if !self.busy() && (close || modal.should_close()) {
            open = false;
        }
        open
    }

    fn confirm_ui(&mut self, ui: &mut Ui, confirm: Confirm) {
        ui.add_space(widgets::SECTION_GAP);
        let p = widgets::pal(ui);
        let warn = match &confirm {
            Confirm::DiscardSync(_) => tr("op_history.discard_sync_warn"),
            Confirm::DiscardSession(_) => tr("op_history.discard_session_warn"),
            Confirm::RecoverSync(_) => tr("op_history.recover_sync_warn"),
            Confirm::DiscardMerge(_) => tr("op_history.discard_merge_warn"),
            Confirm::RecoverMerge(_) => tr("op_history.recover_merge_warn"),
        };
        widgets::dialog_note_row(ui, Icon::Warning, p.warning, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(warn).color(p.text)).wrap());
        });
        ui.add_space(theme::space::SM as f32);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::space::MD as f32;
            let confirm_label = match &confirm {
                Confirm::RecoverSync(_) => tr("op_history.recover_confirm"),
                Confirm::RecoverMerge(_) => tr("op_history.recover_merge_confirm"),
                _ => tr("op_history.discard_confirm"),
            };
            let go = if matches!(confirm, Confirm::RecoverSync(_) | Confirm::RecoverMerge(_)) {
                widgets::primary_button(ui, confirm_label).clicked()
            } else {
                widgets::danger_button(ui, confirm_label).clicked()
            };
            if go {
                match confirm {
                    Confirm::DiscardSync(u) => self.start_discard_sync(u),
                    Confirm::DiscardSession(path) => {
                        self.result = Some(match recovery::try_forget(&path) {
                            Ok(()) => (tr("op_history.discarded").to_string(), false),
                            Err(e) => (e.to_string(), true),
                        });
                        self.refresh();
                    }
                    Confirm::RecoverSync(u) => self.start_recover_sync(u),
                    Confirm::DiscardMerge(u) => self.start_discard_merge(u),
                    Confirm::RecoverMerge(u) => self.start_recover_merge(u),
                }
                self.confirm = None;
            }
            if widgets::secondary_button(ui, tr("btn.cancel")).clicked() {
                self.confirm = None;
            }
        });
    }

    fn ask_discard(&mut self, i: usize) {
        let Some(row) = self.rows.get(i) else { return };
        if let Some(u) = row.sync.clone() {
            self.confirm = Some(Confirm::DiscardSync(u));
        } else if let Some(u) = row.merge.clone() {
            self.confirm = Some(Confirm::DiscardMerge(u));
        } else if let Some(path) = row.session_path.clone() {
            self.confirm = Some(Confirm::DiscardSession(path));
        }
    }

    fn start_recover(&mut self, i: usize) {
        let Some(row) = self.rows.get(i).cloned() else {
            return;
        };
        match row.kind {
            OpKind::FolderSync => {
                let Some(u) = row.sync else { return };
                // Sync undo writes to destinations; require an explicit confirm after preview.
                self.confirm = Some(Confirm::RecoverSync(u));
            }
            OpKind::FolderMerge => {
                let Some(u) = row.merge else { return };
                self.confirm = Some(Confirm::RecoverMerge(u));
            }
            OpKind::Session => {
                if let Some(found) = row.session.filter(|f| f.snapshot.is_ok()) {
                    self.restore_session = Some(found);
                }
            }
        }
    }

    fn start_recover_sync(&mut self, u: Unfinished) {
        let handle = std::thread::spawn(move || Ok(folder_sync::recover(&u)));
        self.result = None;
        self.job = Some(SyncJob {
            handle,
            undo: true,
            merge: false,
        });
    }

    fn start_recover_merge(&mut self, u: merge_journal::Unfinished) {
        let handle = std::thread::spawn(move || {
            let out = merge_journal::recover(&u);
            Ok(folder_sync::RollbackOutcome {
                restored: out.restored,
                failed: out.failed,
                journal: out.journal,
            })
        });
        self.result = None;
        self.job = Some(SyncJob {
            handle,
            undo: true,
            merge: true,
        });
    }

    fn start_discard_merge(&mut self, u: merge_journal::Unfinished) {
        let handle = std::thread::spawn(move || {
            merge_journal::discard(&u)
                .map(|()| folder_sync::RollbackOutcome::default())
                .map_err(|e| e.to_string())
        });
        self.result = None;
        self.job = Some(SyncJob {
            handle,
            undo: false,
            merge: true,
        });
    }

    /// Removes unreadable session snapshots only; never discards valid recovery journals.
    fn clear_failed(&mut self) {
        let mut removed = 0;
        let mut errors = Vec::new();
        for row in self.rows.iter().filter(|r| r.state == OpState::Failed) {
            if let Some(path) = &row.session_path {
                match recovery::try_forget(path) {
                    Ok(()) => removed += 1,
                    Err(e) => errors.push(e.to_string()),
                }
            }
        }
        self.result = Some(if !errors.is_empty() {
            (errors.join("\n"), true)
        } else {
            (
                trf("op_history.cleared_failed", &[("n", removed.to_string())]),
                false,
            )
        });
        self.refresh();
    }

    fn start_discard_sync(&mut self, u: Unfinished) {
        let handle = std::thread::spawn(move || {
            folder_sync::discard(&u)
                .map(|()| folder_sync::RollbackOutcome {
                    restored: 0,
                    failed: Vec::new(),
                    journal: None,
                })
                .map_err(|e| e.to_string())
        });
        self.result = None;
        self.job = Some(SyncJob {
            handle,
            undo: false,
            merge: false,
        });
    }
}
