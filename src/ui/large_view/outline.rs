//! What the Outline and the Change inspector tell of files compared in parts.
use super::super::outline_panel::{hash_of, lines_reason, list_error, shorten, Details, Navigable};
use super::*;
use crate::core::change_explorer::ChangeKind;
use crate::core::outline::{Outline, Place, MAX_ITEMS};

fn lines_text(range: &Range<u64>) -> String {
    match range.end - range.start {
        0 => "—".into(),
        1 => (range.start + 1).to_string(),
        _ => format!("{}–{}", range.start + 1, range.end),
    }
}

fn offsets_text(range: &Range<u64>) -> String {
    match range.end - range.start {
        0 | 1 => format!("0x{:08X}", range.start),
        _ => format!("0x{:08X}–0x{:08X}", range.start, range.end - 1),
    }
}

impl LargeView {
    /// The first lines a side has in a difference, read from its file: they may not be on the
    /// screen, or not yet.
    fn excerpt(&self, hunk: usize, side: usize) -> Option<String> {
        const LINES: u64 = 12;
        let diff = self.text()?;
        let hunk = diff.hunks.get(hunk)?;
        let lines = [&hunk.left, &hunk.right][side].clone();
        let shown = lines.start..lines.end.min(lines.start + LINES);
        if shown.is_empty() {
            return None;
        }
        // A file that cannot be read any more is told of by the view itself.
        let source = &self.sources[side];
        let read = diff.index[side].read(source, shown, LINE_SHOWN).ok()?;
        let text = |(line, _): &(String, bool)| shorten(line.trim_end_matches(['\r', '\n']));
        let mut out: Vec<String> = read.iter().map(text).collect();
        let more = (lines.end - lines.start).saturating_sub(LINES);
        if more > 0 {
            out.push(trf("inspector.more_lines", &[("n", more.to_string())]));
        }
        Some(out.join("\n"))
    }
}

impl Navigable for LargeView {
    fn sides(&self) -> usize {
        2
    }

    fn outline_version(&mut self, _ctx: &egui::Context) -> Option<u64> {
        if matches!(self.state, State::Running(_)) {
            return None;
        }
        // Stopped, failed or of other files by now: there is no result to come.
        let why = (!self.is_ready()).then(|| self.state_text());
        let moves = self.moves.as_ref().map(|m| m.blocks.len());
        let language = crate::i18n::current_language();
        Some(hash_of(&(self.result, moves, language, why)))
    }

    fn outline(&self) -> Outline {
        let mut out = Outline::default();
        // The names are places, not text: reading each difference would take a while.
        if let Some(diff) = self.text() {
            for (i, h) in diff.hunks.iter().take(MAX_ITEMS + 1).enumerate() {
                let name = format!("{} ↔ {}", lines_text(&h.left), lines_text(&h.right));
                let name = format!("{} {name}", tr("label.line"));
                let item = out.push(0, &name, String::new(), Some(Place::Difference(i)));
                item.kind = Some(match (h.left.is_empty(), h.right.is_empty()) {
                    (true, _) => ChangeKind::Added,
                    (_, true) => ChangeKind::Removed,
                    _ => ChangeKind::Modified,
                });
                item.marks.ignored = h.ignored;
            }
            out.left_out += diff.hunks.len().saturating_sub(MAX_ITEMS + 1);
        } else if let Some(diff) = self.binary() {
            let moves = self.moves.as_ref().map_or(&[][..], |m| &m.blocks);
            let grouped = !moves.is_empty();
            if grouped {
                out.push(0, tr("binary.moved_blocks"), String::new(), None);
            }
            for (i, m) in moves.iter().enumerate().take(MAX_ITEMS / 2) {
                let name = format!("0x{:08X} → 0x{:08X}", m.left.start, m.right.start);
                let size = fmt_size(Some(m.left.end - m.left.start));
                let item = out.push(1, &name, size, Some(Place::Moved(i)));
                item.kind = Some(ChangeKind::Moved);
            }
            if grouped {
                out.push(0, tr("outline.bytes"), String::new(), None);
            }
            let shared = self.sources[0].len().min(self.sources[1].len());
            for (i, run) in diff.runs.iter().take(MAX_ITEMS + 1).enumerate() {
                let size = fmt_size(Some(run.end - run.start));
                let place = Some(Place::Difference(i));
                let item = out.push(usize::from(grouped), &offsets_text(run), size, place);
                item.kind = Some(match run.start >= shared {
                    true if self.sources[0].len() == shared => ChangeKind::Added,
                    true => ChangeKind::Removed,
                    false => ChangeKind::Modified,
                });
            }
            out.left_out += diff.runs.len().saturating_sub(MAX_ITEMS + 1);
            out.left_out += moves.len().saturating_sub(MAX_ITEMS / 2);
        } else if let State::Failed(error) = &self.state {
            list_error(&mut out, error);
        } else if !self.is_ready() {
            out.push(0, &self.state_text(), String::new(), None);
        }
        out.finish()
    }

    fn place(&self) -> Option<Place> {
        if let Some((place, cursor)) = self.chosen {
            if self.cursor == Some(cursor) {
                return Some(place);
            }
        }
        self.cur.map(Place::Difference)
    }

    fn go_to_place(&mut self, place: Place) {
        match place {
            Place::Difference(i) => {
                let all = match (self.text(), self.binary()) {
                    (Some(d), _) => d.hunks.len(),
                    (_, Some(d)) => d.runs.len(),
                    _ => 0,
                };
                if i < all {
                    self.select(i);
                }
            }
            Place::Moved(i) => {
                let at = self.moves.as_ref().and_then(|m| m.blocks.get(i));
                if let Some(at) = at.map(|m| m.right.start) {
                    (self.pane, self.cursor) = (1, Some(at));
                    // From there back to the left side, with both places side by side.
                    self.go_to_partner();
                }
            }
            _ => {}
        }
        self.chosen = self.cursor.map(|cursor| (place, cursor));
    }

    fn details(&self, place: Place) -> Details {
        let mut out = Details::default();
        match place {
            Place::Difference(i) => {
                if let Some(h) = self.text().and_then(|d| d.hunks.get(i)) {
                    let at = format!("{} ↔ {}", lines_text(&h.left), lines_text(&h.right));
                    out.fact(tr("label.line"), at);
                    let missing = h.left.is_empty() || h.right.is_empty();
                    out.why.push(lines_reason(h.ignored, missing));
                }
                if let Some(run) = self.binary().and_then(|d| d.runs.get(i)) {
                    out.fact(tr("label.offset"), offsets_text(run));
                    out.fact(tr("col.size"), fmt_size(Some(run.end - run.start)));
                    let shared = self.sources[0].len().min(self.sources[1].len());
                    let key = match run.end > shared {
                        true => "explain.past_end",
                        false => "explain.bytes_differ",
                    };
                    out.why.push(tr(key).into());
                }
                for side in 0..2 {
                    out.excerpts
                        .extend(self.excerpt(i, side).map(|text| (side, text)));
                }
                if !self.exact() {
                    out.why.push(tr("large.coarse").into());
                }
            }
            Place::Moved(i) => {
                if let Some(m) = self.moves.as_ref().and_then(|m| m.blocks.get(i)) {
                    out.fact(tr("label.offset"), offsets_text(&m.left));
                    out.fact(tr("col.size"), fmt_size(Some(m.left.end - m.left.start)));
                    let of = [
                        ("side", crate::core::report::side_name(1, 2).to_owned()),
                        ("offset", format!("{:08X}", m.right.start)),
                    ];
                    out.why.push(trf("binary.moved_at", &of));
                }
            }
            _ => {}
        }
        out
    }
}
