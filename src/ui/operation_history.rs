//! Tools → Operation History: unfinished folder syncs and abandoned session snapshots.

use crate::core::folder_sync::{self, Unfinished};
use crate::core::operation_history::{self, OpKind, OpState, OperationSummary};
use crate::core::recovery;
use crate::i18n::{tr, trf};
use crate::ui::widgets;
use egui::Ui;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Duration;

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
}

/// Background undo of a sync journal.
struct SyncJob {
    handle: JoinHandle<Result<folder_sync::RollbackOutcome, String>>,
    undo: bool,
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
                    self.result = Some((tr("op_history.sync_recovered").to_string(), false));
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
            widgets::dialog_heading(ui, tr("op_history.title"));
            ui.weak(tr("op_history.help"));
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                for (f, key) in [
                    (HistoryFilter::All, "op_history.filter_all"),
                    (HistoryFilter::Recoverable, "op_history.filter_recoverable"),
                    (HistoryFilter::Failed, "op_history.filter_failed"),
                ] {
                    if ui.selectable_label(self.filter == f, tr(key)).clicked() {
                        self.filter = f;
                        self.selected = None;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let failed_n = self
                        .rows
                        .iter()
                        .filter(|r| r.state == OpState::Failed)
                        .count();
                    if failed_n > 0
                        && ui
                            .add_enabled(
                                !self.busy(),
                                egui::Button::new(tr("op_history.clear_failed")),
                            )
                            .on_hover_text(tr("op_history.clear_failed_tip"))
                            .clicked()
                    {
                        self.clear_failed();
                    }
                    if ui.button(tr("op_history.refresh")).clicked() && !self.busy() {
                        self.refresh();
                        self.result = None;
                    }
                });
            });

            ui.add_space(4.0);
            let visible: Vec<(usize, String)> = self
                .visible()
                .into_iter()
                .map(|(i, row)| {
                    let kind = match row.kind {
                        OpKind::FolderSync => tr("op_history.kind_sync"),
                        OpKind::Session => tr("op_history.kind_session"),
                    };
                    let state = match row.state {
                        OpState::Recoverable => tr("op_history.state_recoverable"),
                        OpState::Failed => tr("op_history.state_failed"),
                    };
                    (i, format!("{kind}  {state}\n{}\n{}", row.title, row.detail))
                })
                .collect();
            if visible.is_empty() {
                ui.label(tr("op_history.empty"));
            } else {
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for (i, label) in &visible {
                            let selected = self.selected == Some(*i);
                            if ui.selectable_label(selected, label).clicked() {
                                self.selected = Some(*i);
                            }
                        }
                    });
            }

            let selected_meta = self.selected.and_then(|i| {
                self.rows.get(i).map(|row| {
                    (
                        row.location_display.clone(),
                        row.recoverable,
                        row.session_path.is_some() || row.sync.is_some(),
                    )
                })
            });
            if let Some((loc, recoverable, _)) = &selected_meta {
                ui.separator();
                ui.weak(trf("op_history.location", &[("path", loc.clone())]));
                if *recoverable {
                    ui.weak(tr("op_history.recovery_available"));
                } else {
                    ui.weak(tr("op_history.recovery_unavailable"));
                }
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
                    };
                    if !preview.is_empty() {
                        ui.add_space(4.0);
                        ui.label(tr("op_history.preview"));
                        egui::ScrollArea::vertical()
                            .max_height(120.0)
                            .show(ui, |ui| {
                                for line in &preview {
                                    ui.weak(line);
                                }
                            });
                    }
                }
            }

            if let Some((msg, err)) = &self.result {
                ui.add_space(4.0);
                if *err {
                    ui.colored_label(ui.visuals().error_fg_color, msg);
                } else {
                    ui.label(msg);
                }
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
        ui.separator();
        ui.colored_label(
            ui.visuals().warn_fg_color,
            match &confirm {
                Confirm::DiscardSync(_) => tr("op_history.discard_sync_warn"),
                Confirm::DiscardSession(_) => tr("op_history.discard_session_warn"),
                Confirm::RecoverSync(_) => tr("op_history.recover_sync_warn"),
            },
        );
        ui.horizontal(|ui| {
            let confirm_label = match &confirm {
                Confirm::RecoverSync(_) => tr("op_history.recover_confirm"),
                _ => tr("op_history.discard_confirm"),
            };
            let go = if matches!(confirm, Confirm::RecoverSync(_)) {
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
        self.job = Some(SyncJob { handle, undo: true });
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
        });
    }
}
