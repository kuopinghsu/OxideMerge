//! What the Outline and the Change inspector tell of *All differences*: the files with their
//! differences below them.
use super::super::outline_panel::{excerpt, hash_of, lines_reason, reasons, Details, Navigable};
use super::*;
use crate::core::outline::{Outline, Place};

impl DiffsView {
    fn hunk(&self, f: usize, h: usize) -> Option<(&Diffs, &diff::Block)> {
        let d = self.cards.get(f)?.diffs()?;
        Some((d, d.result.blocks.get(d.hunks.get(h)?.0)?))
    }

    fn lines_text(&self, block: &diff::Block) -> String {
        let ranges = block.ranges.iter().take(self.n());
        let texts: Vec<String> = ranges
            .map(|r| match r.len() {
                0 => "—".to_string(),
                1 => (r.start + 1).to_string(),
                _ => format!("{}–{}", r.start + 1, r.end),
            })
            .collect();
        texts.join(" ↔ ")
    }
}

impl Navigable for DiffsView {
    fn sides(&self) -> usize {
        self.n()
    }

    fn outline_version(&mut self, _ctx: &egui::Context) -> Option<u64> {
        let of = |c: &Card| {
            let diffs = c.diffs().map(|d| (d.serial, d.size > 0));
            let loading = matches!(c.body, Body::Loading);
            (c.serial, diffs, loading, c.item.status as u8, c.item.exists)
        };
        let cards: Vec<_> = self.cards.iter().map(of).collect();
        Some(hash_of(&(cards, crate::i18n::current_language())))
    }

    fn outline(&self) -> Outline {
        let mut out = Outline::default();
        for (f, card) in self.cards.iter().enumerate() {
            let item = &card.item;
            let kind =
                change_explorer::kind_from_folder_item(item.status, &item.exists[..self.n()]);
            let place = Some(Place::Hunk(f, 0));
            let name = item.rel_path();
            let Some(d) = card.diffs().filter(|d| !d.hunks.is_empty()) else {
                out.push(0, &name, String::new(), place).kind = kind;
                continue;
            };
            out.push(0, &name, String::new(), None);
            for (h, &(b, _)) in d.hunks.iter().enumerate() {
                let block = &d.result.blocks[b];
                // The first line there is; dropped texts are named by their place alone.
                let line = (0..self.n()).rev().find_map(|p| {
                    let lines = d.docs.get(p)?.lines.get(block.ranges[p].clone())?;
                    lines.iter().take(50).find(|l| !l.trim().is_empty())
                });
                let lines = self.lines_text(block);
                let (name, at) = match line {
                    Some(line) => (line.trim(), lines.as_str()),
                    None => (lines.as_str(), ""),
                };
                let item = out.push(1, name, at.to_owned(), Some(Place::Hunk(f, h)));
                let kind = change_explorer::kind_from_block(&d.result, b);
                item.kind = Some(kind);
                item.marks.conflict = kind == ChangeKind::Conflict;
            }
        }
        out.finish()
    }

    fn place(&self) -> Option<Place> {
        self.current.map(|(f, h)| Place::Hunk(f, h))
    }

    fn go_to_place(&mut self, place: Place) {
        let Place::Hunk(f, h) = place else { return };
        if f >= self.cards.len() {
            return;
        }
        if !self.shown(f) || !self.hunk_matches_filter(f, h) {
            self.clear_location_filters();
        }
        if h < self.cards[f].hunk_count() {
            self.go((f, h));
        } else {
            self.reveal(f);
        }
    }

    fn details(&self, place: Place) -> Details {
        let mut out = Details::default();
        let Place::Hunk(f, h) = place else { return out };
        let Some(card) = self.cards.get(f) else {
            return out;
        };
        out.fact(tr("inspector.path"), card.item.rel_path());
        let Some((d, block)) = self.hunk(f, h) else {
            return out;
        };
        out.fact(tr("label.line"), self.lines_text(block));
        let side = |p: usize| d.docs.get(p)?.lines.get(block.ranges[p].clone());
        for p in 0..self.n() {
            if let Some(lines) = side(p).filter(|l| !l.is_empty()) {
                out.excerpts.push((p, excerpt(lines.iter())));
            }
        }
        if let (2, Some(a), Some(b)) = (self.n(), side(0), side(1)) {
            if !a.is_empty() && !b.is_empty() {
                let found = crate::core::explain::lines(a, b, &self.dopts, block.ignored);
                if let Some(found) = found {
                    reasons(found, &self.dopts, &mut out);
                }
            }
        }
        if out.why.is_empty() {
            let missing = (0..self.n()).any(|p| block.ranges[p].is_empty());
            out.why.push(lines_reason(block.ignored, missing));
        }
        out
    }
}
