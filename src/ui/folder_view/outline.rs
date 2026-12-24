//! What the Outline and the Change inspector tell of a folder compare: its files, how they
//! compare and where they stand in the review.
use super::super::outline_panel::{hash_of, Details, Navigable};
use super::*;
use crate::core::change_explorer::{self, ChangeKind};
use crate::core::outline::{Outline, Place};
use crate::core::review_state::{Standing, State};

impl FolderView {
    fn reviewed(&self) -> bool {
        self.drawer_open && self.drawer_tab == FolderPanel::Review
            || !self.workspace.entries.is_empty()
    }

    pub(super) fn change_of(&self, item: &DirItem) -> Option<ChangeKind> {
        let n = self.n();
        if item.is_dir && item.exists[..n].iter().all(|e| *e) {
            return None;
        }
        change_explorer::kind_from_folder_item(item.status, &item.exists[..n])
    }
}

impl Navigable for FolderView {
    fn sides(&self) -> usize {
        self.n()
    }

    fn outline_version(&mut self, _ctx: &egui::Context) -> Option<u64> {
        if self.is_running() {
            return None;
        }
        let entries = self.workspace.entries.iter();
        let states: Vec<_> = entries
            .map(|(path, d)| (path, d.state.key(), d.stale))
            .collect();
        let review = hash_of(&(states, self.reviewed()));
        let language = crate::i18n::current_language();
        let lists = (self.list_gen, self.statistics_generation, self.items.len());
        Some(hash_of(&(lists, review, language)))
    }

    fn outline(&self) -> Outline {
        let mut out = Outline::default();
        let reviewed = self.reviewed();
        // In the order of the folders, whatever the list is sorted by: what a filter hides
        // there is found here.
        let mut stack: Vec<usize> = (0..self.items.len())
            .rev()
            .filter(|&i| self.items[i].parent.is_none())
            .collect();
        while let Some(i) = stack.pop() {
            let item = &self.items[i];
            stack.extend(item.children.iter().rev());
            let kind = self.change_of(item);
            // Folders are the headings of what they hold.
            if kind.is_none() && !item.is_dir {
                continue;
            }
            let size = |s: usize| item.size[s].map(|b| fmt_size(Some(b)));
            let sizes: Vec<String> = (0..self.n())
                .map(|s| size(s).unwrap_or_else(|| "—".into()))
                .collect();
            let at = match item.is_dir {
                true => String::new(),
                false => sizes.join(" ↔ "),
            };
            let row = out.push(item.depth, &item.name, at, Some(Place::File(i)));
            row.kind = kind;
            row.marks.unreviewed = reviewed
                && !item.is_dir
                && kind.is_some()
                && self.workspace.standing(&item.rel_path()) == Standing::Remaining;
        }
        out.finish()
    }

    fn place(&self) -> Option<Place> {
        self.cursor_item().map(Place::File)
    }

    fn go_to_place(&mut self, place: Place) {
        let Place::File(i) = place else { return };
        if i < self.items.len() {
            // The list is laid out again with the settings, which are not known here.
            self.reveal_next = Some(i);
        }
    }

    fn details(&self, place: Place) -> Details {
        let mut out = Details::default();
        let Place::File(i) = place else { return out };
        let Some(item) = self.items.get(i) else {
            return out;
        };
        out.fact(tr("inspector.path"), item.rel_path());
        let n = self.n();
        for s in 0..n {
            let text = match item.exists[s] {
                false => tr("analysis.tree_missing").to_owned(),
                true => {
                    let size = item.size[s].map(|b| fmt_size(Some(b)));
                    let date = item.mtime[s].map(|t| fmt_time(Some(t)));
                    let parts: Vec<String> = size.into_iter().chain(date).collect();
                    match parts.is_empty() {
                        true => tr("inspector.present").to_owned(),
                        false => parts.join(" · "),
                    }
                }
            };
            out.fact(crate::core::report::side_name(s, n), text);
        }
        if let Some(stats) = self.row_metric(i).filter(|_| n == 2) {
            out.fact(tr("col.changes"), change_details(stats).join(" · "));
        }
        out.why.push(crate::core::report::status_text(item, n));
        if let Some(error) = &item.error {
            out.why.push(error.to_string());
        }
        if !item.is_dir && item.status == CmpStatus::Different {
            let name = tr(self.fopts.method.key()).to_owned();
            out.why.push(trf("explain.method", &[("name", name)]));
        }
        let decision = self.workspace.decision(&item.rel_path());
        if self.reviewed() && !item.is_dir {
            out.fact(tr("inspector.review"), tr(decision.state.key()));
            if decision.state != State::Unreviewed && decision.stale {
                out.why.push(tr("workspace.stale").into());
            }
            if !decision.comment.is_empty() {
                out.fact(tr("workspace.comment"), decision.comment.clone());
            }
        }
        out
    }
}
