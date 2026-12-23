//! What the Outline and the Change inspector tell of formatted pages: their headings, and the
//! blocks that differ below each.
use super::super::outline_panel::{hash_of, shorten, Details, Navigable};
use super::*;
use crate::core::change_explorer::ChangeKind;
use crate::core::outline::{Outline, Place};

/// The Markdown of a block without the signs that only say how it looks.
fn words(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = line.trim_start_matches(['#', '>', '|', ' ', '-', '*']);
    line.replace("**", "").replace('`', "")
}

fn level(text: &str) -> Option<usize> {
    let words = text.trim_start_matches('#');
    let level = text.len() - words.len();
    (matches!(level, 1..=6) && words.starts_with(' ')).then_some(level)
}

impl MarkdownView {
    fn text_at(&self, page: usize, row: usize) -> Option<&str> {
        let block = self.rows.get(row)?.cells.get(page).copied()??;
        Some(self.pages.get(page)?.get(block)?.text.as_str())
    }

    /// The text of a row on the last page that has one, which is the newer one.
    fn row_text(&self, row: usize) -> &str {
        (0..self.pages.len())
            .rev()
            .find_map(|p| self.text_at(p, row))
            .unwrap_or_default()
    }
}

impl Navigable for MarkdownView {
    fn sides(&self) -> usize {
        self.pages.len()
    }

    fn outline_version(&mut self, _ctx: &egui::Context) -> Option<u64> {
        // The pages of a view never change; another comparison is another view.
        let serial = self.serial;
        let language = crate::i18n::current_language();
        Some(hash_of(&(
            serial,
            self.rows.len(),
            self.diffs.len(),
            language,
        )))
    }

    fn outline(&self) -> Outline {
        let mut out = Outline::default();
        let mut levels: Vec<usize> = Vec::new();
        let mut next = 0;
        for (r, row) in self.rows.iter().enumerate() {
            while self.diffs.get(next).is_some_and(|d| d.end <= r) {
                next += 1;
            }
            let difference = row.changed.then_some(next);
            let text = self.row_text(r);
            let level = level(text);
            if level.is_none() && difference.is_none() {
                continue;
            }
            if let Some(level) = level {
                levels.retain(|&l| l < level);
            }
            let place = match difference {
                Some(d) => Place::Difference(d),
                None => Place::Row(r),
            };
            let name = words(text);
            let name = match name.trim() {
                "" => tr("outline.blank_lines"),
                name => name,
            };
            let item = out.push(levels.len(), name, String::new(), Some(place));
            if difference.is_some() {
                let has = |p: usize| row.cells.get(p).copied().flatten().is_some();
                let sides: Vec<bool> = (0..self.pages.len()).map(has).collect();
                item.kind = Some(match sides[..] {
                    [false, true] => ChangeKind::Added,
                    [true, false] => ChangeKind::Removed,
                    _ => ChangeKind::Modified,
                });
            }
            levels.extend(level);
        }
        out.finish()
    }

    fn place(&self) -> Option<Place> {
        self.cur
            .map(Place::Difference)
            .or(self.cursor.map(Place::Row))
    }

    fn go_to_place(&mut self, place: Place) {
        match place {
            Place::Difference(d) if d < self.diffs.len() => self.go(d),
            Place::Row(row) if row < self.rows.len() => {
                self.click(row, self.active);
                self.scroll_to = Some(row);
            }
            _ => {}
        }
    }

    fn details(&self, place: Place) -> Details {
        let mut out = Details::default();
        let row = match place {
            Place::Difference(d) => self.diffs.get(d).map(|d| d.start),
            Place::Row(row) => Some(row),
            _ => None,
        };
        let Some(row) = row else { return out };
        for p in 0..self.pages.len() {
            let text = self.text_at(p, row).map(shorten);
            out.excerpts.extend(text.map(|t| (p, t)));
        }
        if matches!(place, Place::Difference(_)) {
            let one_sided = out.excerpts.len() < self.pages.len();
            let key = match one_sided {
                true => "explain.block_missing",
                false => "explain.block_differs",
            };
            out.why.push(tr(key).into());
        }
        out
    }
}
