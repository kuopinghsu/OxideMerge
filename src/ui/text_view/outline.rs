//! What the Outline and the Change inspector tell of a text compare, for each way it is shown:
//! its lines, a table, the Tree and Semantic views, and formatted pages.
use super::super::outline_panel::{
    excerpt, hash_of, lines_reason, list_error, reasons, shorten, Details, Navigable, Value,
};
use super::super::xml_tree_view;
use super::*;
use crate::core::change_explorer::{self, ChangeKind};
use crate::core::decimal::Decimal;
use crate::core::explain;
use crate::core::outline::{Outline, Place};
use crate::core::review_state::State;
use crate::core::semantic::{self, profile::Order, three_way::MergeState, xml_tree};

/// What a schema finds wrong at one change that is told, for each file.
const MAX_FINDINGS: usize = 5;
/// Hunks of a review that are looked up: finding one takes a digest of all its lines.
const MAX_REVIEWED: usize = 1000;

fn semantic_kind(kind: &semantic::ChangeKind) -> ChangeKind {
    match kind {
        semantic::ChangeKind::Added => ChangeKind::Added,
        semantic::ChangeKind::Removed => ChangeKind::Removed,
        semantic::ChangeKind::Modified | semantic::ChangeKind::TypeChanged => ChangeKind::Modified,
        semantic::ChangeKind::Moved => ChangeKind::Moved,
    }
}

/// How the elements of a semantic change were paired, when that is not by path alone.
fn pairing(confidence: &str) -> Option<&'static str> {
    match confidence {
        "array_key" => Some("analysis.paired_by_key"),
        "reordered" => Some("analysis.paired_by_reordering"),
        "position" => Some("analysis.paired_by_position"),
        _ => None,
    }
}

/// The level and words of a line that is a heading, as of a page of a document or of a section
/// of a Markdown file.
fn heading(line: &str) -> Option<(usize, &str)> {
    let line = line.trim_matches('"');
    let words = line.trim_start_matches('#');
    let level = line.len() - words.len();
    let words = words.strip_prefix(' ')?.trim();
    (matches!(level, 1..=6) && !words.is_empty()).then_some((level, words))
}

/// The depth of an item below headings of rising levels, which may leave some out.
#[derive(Default)]
struct Levels(Vec<usize>);

impl Levels {
    fn enter(&mut self, level: usize) -> usize {
        self.0.retain(|&l| l < level);
        self.0.push(level);
        self.0.len() - 1
    }

    fn below(&self) -> usize {
        self.0.len()
    }
}

impl TextView {
    /// The compare options in use that are not the default, as the toolbar names them.
    fn rules_in_use(&self) -> Option<String> {
        let rules = crate::ui::compare_profile::parts(&self.opts);
        (!rules.is_empty()).then(|| trf("explain.rules", &[("rules", rules.join("; "))]))
    }

    /// What a review says of a difference. One that changed since is to be reviewed again.
    fn hunk_state(&self, block: usize) -> Option<State> {
        let review = self.review_decision.as_ref()?;
        let id = self.review_hunk_id(&self.diff.blocks[block]);
        let decided = review.hunks.get(&id).filter(|d| !d.stale);
        Some(decided.map_or(State::Unreviewed, |d| d.state))
    }

    /// Whether all lines of a difference were found elsewhere on the other side.
    fn is_moved(&self, block: &diff::Block) -> bool {
        let mut lines = 0;
        for p in 0..self.n() {
            for l in block.ranges[p].clone() {
                let blank = self.panes[p].doc.lines[l].trim().is_empty();
                if !blank && !self.diff.moved[p].contains(&l) {
                    return false;
                }
                lines += usize::from(!blank);
            }
        }
        lines > 0
    }

    /// Where the first moved line of a difference is on the other side.
    fn moved_to(&self, block: &diff::Block) -> Option<(usize, usize)> {
        let compare = diff::Normalizer::new(&self.opts);
        let (p, line) = (0..self.n()).find_map(|p| {
            let moved = &self.diff.moved[p];
            let lines = &self.panes[p].doc.lines;
            let found = block.ranges[p]
                .clone()
                .find(|l| moved.contains(l) && !lines[*l].trim().is_empty())?;
            Some((p, compare.key(&lines[found]).into_owned()))
        })?;
        (0..self.n()).filter(|&q| q != p).find_map(|q| {
            let lines = &self.panes[q].doc.lines;
            let mut same = self.diff.moved[q]
                .iter()
                .copied()
                .filter(|&l| compare.key(&lines[l]) == line);
            let first = same.next()?;
            Some((q, same.fold(first, usize::min)))
        })
    }

    /// The first line of a difference that says something, for its name.
    fn change_name(&self, block: usize) -> &str {
        let b = &self.diff.blocks[block];
        let side = |p: usize| &self.panes[p].doc.lines[b.ranges[p].clone()];
        // What is there now, before what was there: the right side first and, of three, one
        // that changed what the middle has.
        let mut sides: Vec<usize> = (0..self.n()).rev().collect();
        if self.n() == 3 {
            sides = vec![2, 0, 1];
            sides.sort_by_key(|&p| p != 1 && side(p) == side(1));
        }
        for p in sides {
            let lines = &self.panes[p].doc.lines[b.ranges[p].clone()];
            if let Some(line) = lines.iter().take(50).find(|l| !l.trim().is_empty()) {
                return line.trim();
            }
        }
        tr("outline.blank_lines")
    }

    /// The headings of the first side, and of another the ones that side has not, by row.
    fn heading_rows(&self) -> Vec<(usize, usize, String)> {
        // Text read from a document or a program has its sheets, slides and parts as headings.
        let extracted = self.panes.iter().any(|p| p.doc.compare_only);
        let markdown = self.panes.iter().any(|p| {
            let extension = p.doc.path.as_deref().map(text::extension);
            matches!(extension.as_deref(), Some("md" | "markdown"))
        });
        if !extracted && !markdown {
            return Vec::new();
        }
        let mut out = Vec::new();
        // Whether the row is within a block of code of a Markdown file, on each side: the lines
        // that open or close one may be at other rows there.
        let mut code = [false; 3];
        for (row, r) in self.diff.rows.iter().enumerate() {
            let line = |p: usize| {
                let lines = &self.panes[p].doc.lines;
                Some((lines, r.line(p)?))
            };
            for (p, code) in code.iter_mut().enumerate().take(self.n()) {
                *code ^= markdown && line(p).is_some_and(|(lines, l)| lines[l].starts_with("```"));
            }
            let found = (0..self.n()).filter(|&p| !code[p]).find_map(|p| {
                let (lines, l) = line(p)?;
                let part = || {
                    let words = lines[l].strip_suffix(':')?;
                    let starts = l > 0 && lines[l - 1].is_empty() && !words.starts_with(' ');
                    (extracted && starts && words.len() < 60).then_some((1, words))
                };
                heading(&lines[l]).or_else(part)
            });
            out.extend(found.map(|(level, words)| (row, level, words.to_owned())));
        }
        out
    }

    fn lines_outline(&self) -> Outline {
        let mut out = Outline::default();
        let mut levels = Levels::default();
        let mut headings = self.heading_rows().into_iter().peekable();
        let reviewed = self.review_decision.is_some()
            && self.diff.blocks.len() <= MAX_REVIEWED
            && self.review_within_budget();
        for (b, block) in self.diff.blocks.iter().enumerate() {
            while let Some((row, level, words)) = headings.next_if(|h| h.0 <= block.first_row) {
                let depth = levels.enter(level);
                out.push(depth, &words, String::new(), Some(Place::Row(row)));
            }
            let lines = self.change_lines(b);
            let place = Some(Place::Difference(b));
            let item = out.push(levels.below(), self.change_name(b), lines, place);
            let kind = change_explorer::kind_from_block(&self.diff, b);
            item.kind = Some(match kind {
                ChangeKind::Added | ChangeKind::Removed | ChangeKind::Modified
                    if self.is_moved(block) =>
                {
                    ChangeKind::Moved
                }
                // A conflict that is settled counts as a change.
                ChangeKind::Conflict if !self.is_open_conflict(b) => ChangeKind::Modified,
                kind => kind,
            });
            item.marks.conflict = item.kind == Some(ChangeKind::Conflict);
            item.marks.ignored = block.ignored;
            item.marks.unreviewed = reviewed
                && !block.ignored
                && self.hunk_state(b).is_none_or(|s| s == State::Unreviewed);
        }
        for (row, level, words) in headings {
            let depth = levels.enter(level);
            out.push(depth, &words, String::new(), Some(Place::Row(row)));
        }
        out.finish()
    }

    fn lines_details(&self, b: usize) -> Details {
        let mut out = Details::default();
        let Some(block) = self.diff.blocks.get(b) else {
            return out;
        };
        out.fact(tr("label.line"), self.change_lines(b));
        if self.n() == 3 {
            out.fact(tr("inspector.change"), self.change_kind(b));
        }
        if let Some(state) = self.hunk_state(b).filter(|_| self.review_within_budget()) {
            out.fact(tr("workspace.hunk_title"), tr(state.key()));
        }
        if let Some((side, line)) = self.moved_to(block) {
            let of = [
                ("side", self.side(side).to_owned()),
                ("line", (line + 1).to_string()),
            ];
            out.why.push(trf("inspector.moved_line", &of));
        }
        for p in 0..self.n() {
            let lines = &self.panes[p].doc.lines[block.ranges[p].clone()];
            if !lines.is_empty() {
                out.excerpts.push((p, excerpt(lines.iter())));
            }
        }
        let side = |p: usize| &self.panes[p].doc.lines[block.ranges[p].clone()];
        // Of three files, each side against the one in the middle, where it changed that.
        let pairs: &[(usize, usize)] = if self.n() == 3 {
            &[(1, 0), (1, 2)]
        } else {
            &[(0, 1)]
        };
        for &(from, to) in pairs {
            let changed = self.n() == 2 || side(from) != side(to);
            if !changed || side(from).is_empty() != side(to).is_empty() && !block.ignored {
                continue;
            }
            if let Some(found) = explain::lines(side(from), side(to), &self.opts, block.ignored) {
                reasons(found, &self.opts, &mut out);
            }
        }
        if out.why.is_empty() {
            let one_sided = (0..self.n()).any(|p| side(p).is_empty());
            out.why.push(lines_reason(block.ignored, one_sided));
        }
        out.why.extend(self.rules_in_use());
        out
    }

    /// Whether a row of the table is a difference, one that is ignored included.
    pub(super) fn record_differs(&self, row: usize) -> bool {
        match self.keyed().and_then(|d| Some((d, d.rows.get(row)?))) {
            Some((d, r)) => r.differs(d.ignore_order),
            None => {
                let aligned = self.table.diff.rows.get(row);
                aligned.is_some_and(|r| r.block().is_some()) && !self.merge_only_row(row)
            }
        }
    }

    fn table_outline(&self) -> Outline {
        let mut out = Outline::default();
        let sheets = self.sheet_ranges();
        let diff = &self.table.diff;
        // The name of the sheet each row is in, where there are several.
        let sheet_of = |row: usize| -> Option<&str> {
            let aligned = diff.rows.get(row)?;
            sheets.as_ref()?.iter().enumerate().find_map(|(p, sheets)| {
                let record = aligned.line(p)?;
                let at = sheets.partition_point(|s| s.1.end <= record);
                Some(sheets.get(at)?.0.as_str())
            })
        };
        let mut sheet = None;
        // The row of its heading, from which its records are counted.
        let mut start = None;
        let normalizer = diff::Normalizer::new(&self.opts);
        for (row, aligned) in diff.rows.iter().enumerate() {
            let found = sheet_of(row);
            if found.is_some() && found != sheet {
                sheet = found;
                start = found.filter(|name| !name.is_empty()).map(|_| row);
                let name = trf("outline.sheet", &[("name", found.unwrap_or("").to_owned())]);
                out.push(0, &name, String::new(), Some(Place::Record(row)));
            }
            let keyed = self.keyed().and_then(|d| Some((d, d.rows.get(row)?)));
            let block = aligned.block().map(|b| &diff.blocks[b]);
            if !self.record_differs(row) {
                continue;
            }
            let columns = self.changed_names(row, &normalizer);
            let place = Some(Place::Record(row));
            let name = self.record_name(row, start);
            let item = out.push(usize::from(sheet.is_some()), &name, columns, place);
            let sides: Vec<bool> = (0..self.n()).map(|p| aligned.line(p).is_some()).collect();
            item.kind = Some(match (keyed.map(|k| k.1.state), &sides[..]) {
                (Some(RowState::Ambiguous), _) => ChangeKind::Ambiguous,
                (Some(RowState::Identical), _) => ChangeKind::Moved,
                (_, [false, true]) => ChangeKind::Added,
                (_, [true, false]) => ChangeKind::Removed,
                _ if block.is_some_and(|b| b.kind == BlockKind::Conflict) => ChangeKind::Conflict,
                _ => ChangeKind::Modified,
            });
            item.marks.conflict = item.kind == Some(ChangeKind::Conflict);
            item.marks.ambiguous = item.kind == Some(ChangeKind::Ambiguous);
            item.marks.ignored = block.is_some_and(|b| b.ignored);
        }
        out.finish()
    }

    /// The columns of a row that differ, by side and place, each pair once.
    fn changed_cells(&self, row: usize, normalizer: &diff::Normalizer) -> Vec<(usize, usize)> {
        if let Some(d) = self.keyed() {
            let Some(r) = d.rows.get(row) else {
                return Vec::new();
            };
            let mut cells: Vec<_> = r.changed[0].iter().map(|&c| (0, c)).collect();
            // The record on the left may have ended before the column.
            let paired = |c: usize| {
                let left = d.paired_column(1, c, 0);
                left.is_some_and(|c| r.changed[0].contains(&c))
            };
            cells.extend(
                r.changed[1]
                    .iter()
                    .filter(|&&c| !paired(c))
                    .map(|&c| (1, c)),
            );
            return cells;
        }
        let Some(aligned) = self.table.diff.rows.get(row) else {
            return Vec::new();
        };
        if (0..self.n()).any(|p| aligned.line(p).is_none()) {
            return Vec::new();
        }
        let width = |p: usize| {
            let record = self.table.docs[p].as_ref().ok()?;
            Some(record.records.get(aligned.line(p)?)?.cells.len())
        };
        let most = (0..self.n()).filter_map(width).max().unwrap_or(0);
        let changed =
            |c: &usize| (0..self.n()).find(|&p| self.cell_changed(row, p, *c, normalizer));
        (0..most).filter_map(|c| Some((changed(&c)?, c))).collect()
    }

    fn changed_names(&self, row: usize, normalizer: &diff::Normalizer) -> String {
        const NAMED: usize = 3;
        let cells = self.changed_cells(row, normalizer);
        let mut names: Vec<String> = cells
            .iter()
            .take(NAMED)
            .map(|&(p, c)| self.column_title(p, c))
            .collect();
        if cells.len() > NAMED {
            names.push(format!("+{}", cells.len() - NAMED));
        }
        names.join(", ")
    }

    fn table_details(&self, row: usize) -> Details {
        let mut out = Details::default();
        let Some(aligned) = self.table.diff.rows.get(row).copied() else {
            return out;
        };
        let numbers: Vec<String> = (0..self.n())
            .map(|p| aligned.line(p).map_or("—".into(), |r| (r + 1).to_string()))
            .collect();
        out.fact(tr("table.record"), numbers.join(" ↔ "));
        out.source = true;
        let keyed = self.keyed().and_then(|d| Some((d, d.rows.get(row)?)));
        if let Some((d, r)) = keyed {
            let names: Vec<String> = d.key_columns[0]
                .iter()
                .map(|&c| self.column_title(0, c))
                .collect();
            let columns = ("columns", names.join(", "));
            out.why.push(match r.state {
                RowState::Ambiguous => tr("table.state_ambiguous").into(),
                RowState::Added => tr("table.state_added").into(),
                RowState::Removed => tr("table.state_removed").into(),
                _ => trf("explain.by_key", &[columns]),
            });
            if r.moved {
                out.why.push(tr("table.state_moved").into());
            }
        } else {
            out.why.push(tr("explain.by_position").into());
        }
        let normalizer = diff::Normalizer::new(&self.opts);
        let cell = |p: usize, c: Option<usize>| {
            let table = self.table.docs[p].as_ref().ok()?;
            let record = table.records.get(aligned.line(p)?)?;
            record.cells.get(c?).map(|v| shorten(v))
        };
        for (p, c) in self.changed_cells(row, &normalizer).into_iter().take(50) {
            let sides = (0..self.n())
                .map(|q| match self.keyed() {
                    Some(d) if q != p => cell(q, d.paired_column(p, c, q)),
                    _ => cell(q, Some(c)),
                })
                .collect();
            out.values.push(Value {
                name: self.column_title(p, c),
                sides,
                note: self.measured_texts(row, p, c).join(" · "),
            });
        }
        if out.values.is_empty() {
            // The whole record, of the side that has it.
            for (p, table) in self.table.docs.iter().enumerate() {
                let record = aligned.line(p).and_then(|r| {
                    let table = table.as_ref().ok()?;
                    Some(table.records.get(r)?.cells.join(" · "))
                });
                out.excerpts.extend(record.map(|text| (p, shorten(&text))));
            }
        }
        out.why.extend(self.rules_in_use());
        out
    }

    fn tree_result(&self) -> Option<&xml_tree_view::TreeResult> {
        match &self.tree.cache {
            Some((_, _, Ok(result))) => Some(result),
            _ => None,
        }
    }

    fn tree_outline(&self) -> Outline {
        let mut out = Outline::default();
        let Some(result) = self.tree_result() else {
            if let Some((_, _, Err(error))) = &self.tree.cache {
                list_error(&mut out, error);
            }
            return out.finish();
        };
        let diff = &result.diff;
        for r in diff.preorder() {
            let row = &diff.rows[r];
            // Only the way to each change, and it.
            if row.blank || row.changes == 0 {
                continue;
            }
            let side =
                usize::from(row.sides[1].is_some() && row.kind != xml_tree::RowKind::Removed);
            let side = if row.sides[side].is_some() {
                side
            } else {
                1 - side
            };
            let at = [0, 1].map(|s| diff.location(s, r).map(|l| l.1));
            let at = match at {
                [None, None] => String::new(),
                at => at
                    .map(|line| line.map_or("—".into(), |l| l.to_string()))
                    .join(" ↔ "),
            };
            let name = xml_tree_view::node_label(diff, side, r);
            let item = out.push(row.depth, &name, at, Some(Place::Node(r)));
            if row.is_change() {
                item.kind = Some(match row.kind {
                    xml_tree::RowKind::Added => ChangeKind::Added,
                    xml_tree::RowKind::Removed => ChangeKind::Removed,
                    xml_tree::RowKind::Modified => ChangeKind::Modified,
                    xml_tree::RowKind::Same => ChangeKind::Moved,
                });
                item.marks.ambiguous = row.ambiguous;
            }
        }
        out.finish()
    }

    fn tree_details(&self, r: usize) -> Details {
        let mut out = Details::default();
        let Some(diff) = self.tree_result().map(|t| &t.diff) else {
            return out;
        };
        let Some(row) = diff.rows.get(r) else {
            return out;
        };
        for s in 0..2 {
            if let (Some(path), Some((_, line, col))) = (diff.path(s, r), diff.location(s, r)) {
                let at = [("line", line.to_string()), ("col", col.to_string())];
                let place = trf("analysis.tree_location", &at);
                out.fact(self.side(s), format!("{path} · {place}"));
            }
        }
        out.source = true;
        let values = [0, 1].map(|s| diff.value(s, r).filter(|v| !v.is_empty()).map(shorten));
        if values.iter().any(Option::is_some) {
            let name = tr("inspector.value").to_owned();
            let note = [0, 1].map(|s| diff.value(s, r).unwrap_or_default().to_owned());
            let step = explain::lines(&note[..1], &note[1..], &DiffOptions::default(), false)
                .filter(|_| row.kind == xml_tree::RowKind::Modified)
                .and_then(|found| found.largest_step)
                .map(|step| trf("explain.largest_step", &[("n", step.to_string())]));
            out.values.push(Value {
                name,
                sides: values.into(),
                note: step.unwrap_or_default(),
            });
        }
        out.why
            .push(tr(xml_tree_view::pairing_key(row.pairing)).into());
        if let Some([from, to]) = row.moved {
            let of = [("from", from.to_string()), ("to", to.to_string())];
            out.why.push(trf("analysis.tree_moved_detail", &of));
        }
        if row.ambiguous {
            out.why.push(tr("analysis.ambiguous_hint").into());
        }
        out
    }

    fn semantic_outline(&self) -> Outline {
        let mut out = Outline::default();
        let mut above: Vec<String> = Vec::new();
        // The headings of the path up to its last step, those not there yet.
        let mut enter = |out: &mut Outline, path: &str| -> (usize, String) {
            let steps: Vec<String> = semantic::segments(path)
                .into_iter()
                .map(step_name)
                .collect();
            let Some((last, up)) = steps.split_last() else {
                above.clear();
                return (0, path.to_owned());
            };
            let same = above.iter().zip(up).take_while(|(a, b)| a == b).count();
            above.truncate(same);
            for step in &up[same..] {
                out.push(above.len(), step, String::new(), None);
                above.push(step.clone());
            }
            (up.len(), last.clone())
        };
        let ignored = |out: &mut Outline, list: &[semantic::Ignored]| {
            if list.is_empty() {
                return;
            }
            out.push(0, tr("outline.ignored"), String::new(), None);
            for i in list {
                let item = out.push(1, &i.path, tr(ignored_key(i.reason)).into(), None);
                item.kind = Some(semantic_kind(&i.kind));
                item.marks.ignored = true;
            }
        };
        let report = self.semantic_cache.as_ref().map(|c| &c.1);
        for error in report.iter().flat_map(|r| r.errors()) {
            list_error(&mut out, error);
        }
        match report {
            Some(Structured::Two(report)) => {
                for (i, change) in report.changes.iter().enumerate() {
                    let (depth, name) = enter(&mut out, &change.path);
                    let lines = [0, 1].map(|s| change.spans[s].as_ref().map(|s| s.line));
                    let item = out.push(depth, &name, span_lines(&lines), Some(Place::Change(i)));
                    item.kind = Some(semantic_kind(&change.kind));
                    item.marks.ambiguous = change.ambiguous;
                }
                ignored(&mut out, &report.ignored);
            }
            Some(Structured::Three(report)) => {
                for (i, entry) in report.entries.iter().enumerate() {
                    let (depth, name) = enter(&mut out, &entry.path);
                    let state = tr(state_key(entry.state)).to_owned();
                    let item = out.push(depth, &name, state, Some(Place::Change(i)));
                    let conflict = entry.state == MergeState::Conflict;
                    let changes = || entry.left.iter().chain(&entry.right);
                    item.kind = Some(match changes().next() {
                        _ if conflict => ChangeKind::Conflict,
                        Some(change) => semantic_kind(&change.kind),
                        None => ChangeKind::Modified,
                    });
                    item.marks.conflict = conflict;
                    item.marks.ambiguous = changes().any(|c| c.ambiguous);
                }
                for list in [&report.left_ignored, &report.right_ignored] {
                    ignored(&mut out, list);
                }
            }
            None => {}
        }
        out.finish()
    }

    fn semantic_details(&self, i: usize) -> Details {
        let mut out = Details {
            source: true,
            ..Default::default()
        };
        let tell = |change: &semantic::Change, sides: [usize; 2], out: &mut Details| {
            let mut value = Value {
                name: change.path.clone(),
                sides: vec![None; self.n()],
                note: change_label(change),
            };
            for (s, text) in [&change.before, &change.after].into_iter().enumerate() {
                value.sides[sides[s]] = text.as_ref().map(|t| shorten(t));
            }
            if let (Some(a), Some(b)) = (&change.before, &change.after) {
                let lines = [vec![a.clone()], vec![b.clone()]];
                let found = explain::lines(&lines[0], &lines[1], &DiffOptions::default(), false);
                if let Some(step) = found.and_then(|f| f.largest_step) {
                    let step = trf("explain.largest_step", &[("n", step.to_string())]);
                    value.note = format!("{} · {step}", value.note);
                }
            }
            out.values.push(value);
            let mut why = |text: &str| {
                if !out.why.iter().any(|w| w == text) {
                    out.why.push(text.to_owned());
                }
            };
            why(tr(pairing(&change.confidence).unwrap_or("explain.by_path")));
            if change.ambiguous {
                why(tr("analysis.ambiguous_hint"));
            }
        };
        let options = match self.semantic_cache.as_ref().map(|c| &c.1) {
            Some(Structured::Two(report)) => {
                if let Some(change) = report.changes.get(i) {
                    out.fact(tr("inspector.path"), change.path.clone());
                    tell(change, [0, 1], &mut out);
                }
                Some(&report.options)
            }
            Some(Structured::Three(report)) => {
                if let Some(entry) = report.entries.get(i) {
                    out.fact(tr("inspector.path"), entry.path.clone());
                    out.fact(tr("inspector.change"), tr(state_key(entry.state)));
                    for (changes, sides) in [(&entry.left, [1, 0]), (&entry.right, [1, 2])] {
                        for change in changes.iter().take(50) {
                            tell(change, sides, &mut out);
                        }
                    }
                }
                Some(&report.options)
            }
            None => None,
        };
        let format = self.semantic_cache.as_ref().map(|(_, r)| r.format());
        let path = out.facts.first().map(|f| f.1.clone()).unwrap_or_default();
        if let Some((profile, format)) = options.and_then(|o| o.profile.as_ref()).zip(format) {
            let (array, near) = profile.at(&path, format);
            if let Some(rule) = array {
                let how = match (&rule.key, rule.order) {
                    (Some(key), _) => trf("explain.rule_key", &[("key", key.clone())]),
                    (None, Order::Strict) => tr("explain.rule_strict").to_owned(),
                    (None, Order::Ignore) => tr("explain.rule_unordered").to_owned(),
                    (None, Order::Moves) => tr("explain.rule_moves").to_owned(),
                };
                let of = [("path", rule.path.clone()), ("rule", how)];
                out.why.push(trf("explain.path_rule", &of));
            }
            if let Some(rule) = near {
                let absolute = rule.absolute.as_ref().map(|n| format!("±{n}"));
                let relative = rule.relative.as_ref().and_then(|n| {
                    let share = Decimal::parse(&n.to_string())?;
                    Some(format!("±{}%", share.times(&Decimal::parse("100")?)?))
                });
                let limits: Vec<String> = absolute.into_iter().chain(relative).collect();
                let limit = trf("table.tolerance_is", &[("value", limits.join(", "))]);
                let of = [("path", rule.path.clone()), ("rule", limit)];
                out.why.push(trf("explain.path_rule", &of));
            }
            let n = profile.ignore.len() + profile.arrays.len() + profile.tolerances.len();
            let n = n.to_string();
            out.why.push(trf("explain.profile", &[("n", n)]));
        }
        let report = self.semantic_cache.as_ref().and_then(|(_, r)| r.schema());
        for file in report.iter().flat_map(|r| &r.files) {
            let side = match (file.name.as_str(), self.n()) {
                ("left", _) => 0,
                ("base", _) | (_, 2) => 1,
                _ => 2,
            };
            let here = file
                .validation
                .findings
                .iter()
                .filter(|f| f.is_about(&path));
            for finding in here.take(MAX_FINDINGS) {
                let of = [
                    ("side", self.side(side).to_owned()),
                    ("error", format!("{}: {}", finding.path, finding.message)),
                ];
                out.why.push(trf("explain.schema", &of));
            }
        }
        out
    }

    /// How many changes the Semantic view shown has, once they are known.
    pub(super) fn semantic_changes(&self) -> Option<usize> {
        if self.view_mode() != ViewMode::Semantic {
            return None;
        }
        let report = &self.semantic_cache.as_ref()?.1;
        // Files that could not be read have no changes, and are not the same.
        if !report.errors().is_empty() {
            return None;
        }
        Some(match report {
            Structured::Two(report) => report.changes.len(),
            Structured::Three(report) => report.entries.len(),
        })
    }

    pub(super) fn semantic_selected(&self) -> Option<usize> {
        match self.semantic_at {
            SemanticAt::Change(i) => Some(i),
            _ => None,
        }
    }

    /// The side and the line, from 0, where change `i` of the Semantic view is.
    pub(super) fn change_source(&self, i: usize) -> Option<(usize, usize)> {
        match &self.semantic_cache.as_ref()?.1 {
            Structured::Two(report) => {
                let change = report.changes.get(i)?;
                let at = |s: usize| Some((s, change.spans[s].as_ref()?.line.saturating_sub(1)));
                at(1).or_else(|| at(0))
            }
            Structured::Three(report) => {
                let entry = report.entries.get(i)?;
                let of = |changes: &[semantic::Change], p: usize| {
                    let span = changes.first()?.spans[1].as_ref()?;
                    Some((p, span.line.saturating_sub(1)))
                };
                // What a side took out is only in the base.
                let base = || {
                    let change = entry.left.iter().chain(&entry.right).next()?;
                    Some((1, change.spans[0].as_ref()?.line.saturating_sub(1)))
                };
                let side = of(&entry.left, 0).or_else(|| of(&entry.right, 2));
                side.or_else(base)
            }
        }
    }

    /// Goes to the next or previous change of the Semantic view; nothing while it is not shown.
    pub(super) fn step_semantic(&mut self, forward: bool, conflicts_only: bool) -> Option<bool> {
        let all = self.semantic_changes()?;
        let wanted = |i: &usize| match self.semantic_cache.as_ref().map(|c| &c.1) {
            Some(Structured::Three(r)) if conflicts_only => {
                r.entries[*i].state == MergeState::Conflict
            }
            _ => !conflicts_only,
        };
        // From the change selected, or from where it was before it was copied.
        let (before, after) = match self.semantic_at {
            SemanticAt::Nowhere => (all, 0),
            SemanticAt::Change(i) => (i.min(all), i + 1),
            SemanticAt::Before(i) => (i.min(all), i),
        };
        let found = match forward {
            true => (after..all).find(wanted),
            false => (0..before).rev().find(wanted),
        };
        if let Some(i) = found {
            self.select_change(i);
        }
        Some(found.is_some())
    }

    /// Selects a change of the Semantic view and brings it into view. A filter that hides it
    /// is taken away.
    pub(super) fn select_change(&mut self, i: usize) {
        let place = match self.semantic_cache.as_ref().map(|c| &c.1) {
            Some(Structured::Two(report)) => {
                let Some(change) = report.changes.get(i) else {
                    return;
                };
                if self
                    .semantic_filter
                    .as_ref()
                    .is_some_and(|f| *f != change.kind)
                {
                    self.semantic_filter = None;
                }
                let filter = &self.semantic_filter;
                let shown = |c: &&semantic::Change| filter.as_ref().is_none_or(|f| *f == c.kind);
                report.changes[..i].iter().filter(shown).count()
            }
            Some(Structured::Three(report)) => {
                let Some(entry) = report.entries.get(i) else {
                    return;
                };
                if self.semantic_state_filter.is_some_and(|f| f != entry.state) {
                    self.semantic_state_filter = None;
                }
                let filter = self.semantic_state_filter;
                let before = report.entries[..i].iter();
                before
                    .filter(|e| filter.is_none_or(|f| f == e.state))
                    .count()
            }
            None => return,
        };
        self.semantic_page = place / SEMANTIC_PAGE;
        self.semantic_at = SemanticAt::Change(i);
        self.semantic_reveal = true;
    }

    fn formatted_view(&self) -> Option<&MarkdownView> {
        match &self.formatted.view {
            Some((_, Ok(view))) => Some(view),
            _ => None,
        }
    }

    /// Which way of showing the files the panels are about.
    fn listed_mode(&self) -> ViewMode {
        match self.view_mode() {
            // The Tree view shows lines instead for files it cannot read.
            ViewMode::Tree if !self.tree_active => ViewMode::Text,
            mode => mode,
        }
    }
}

/// A step of a semantic path as it reads in a list: `name` for `["name"]` and `/name`.
fn step_name(step: &str) -> String {
    let quoted = step.strip_prefix("[\"").and_then(|s| s.strip_suffix("\"]"));
    quoted
        .or_else(|| step.strip_prefix('/'))
        .unwrap_or(step)
        .to_owned()
}

fn span_lines(lines: &[Option<usize>; 2]) -> String {
    let text = lines.map(|l| l.map_or("—".to_string(), |l| l.to_string()));
    text.join(" ↔ ")
}

fn state_key(state: MergeState) -> &'static str {
    match state {
        MergeState::Left => "analysis.state_left",
        MergeState::Right => "analysis.state_right",
        MergeState::Both => "analysis.state_both",
        MergeState::Conflict => "analysis.state_conflict",
    }
}

fn ignored_key(reason: semantic::IgnoredReason) -> &'static str {
    match reason {
        semantic::IgnoredReason::Path => "analysis.ignored_path",
        semantic::IgnoredReason::Tolerance => "analysis.ignored_tolerance",
        semantic::IgnoredReason::Order => "analysis.ignored_order",
    }
}

impl Navigable for TextView {
    fn sides(&self) -> usize {
        self.n()
    }

    fn can_copy(&self) -> bool {
        matches!(self.listed_mode(), ViewMode::Text | ViewMode::Table)
    }

    fn outline_version(&mut self, ctx: &egui::Context) -> Option<u64> {
        let mode = self.listed_mode();
        let language = crate::i18n::current_language();
        let state = match mode {
            ViewMode::Table if self.matching() => return None,
            ViewMode::Table => self.table.results,
            ViewMode::Tree => {
                let (generation, _, result) = self.tree.cache.as_ref()?;
                if *generation != self.layout_gen {
                    return None;
                }
                match result {
                    Ok(result) => result.diff.serial,
                    Err(error) => hash_of(error),
                }
            }
            ViewMode::Semantic => {
                let (generation, _) = self.semantic_cache.as_ref()?;
                if *generation != self.layout_gen {
                    return None;
                }
                self.semantic_results
            }
            ViewMode::Formatted => match self.formatted_failure() {
                Some((error, _)) => hash_of(&error),
                None => {
                    self.formatted_view()?;
                    return self.formatted_step(|view| view.outline_version(ctx))?;
                }
            },
            ViewMode::Text => {
                let mut resolved: Vec<_> = self.resolved.iter().collect();
                resolved.sort_unstable();
                let review = self.review_decision.as_ref();
                let hunks = review.map(|review| {
                    let hunks = review.hunks.iter();
                    hunks
                        .map(|(id, d)| (id, d.state.key(), d.stale))
                        .collect::<Vec<_>>()
                });
                hash_of(&(resolved, hunks))
            }
        };
        let of = (self.serial, self.layout_gen);
        Some(hash_of(&(of, mode as u8, language, state)))
    }

    fn outline(&self) -> Outline {
        match self.listed_mode() {
            ViewMode::Text => self.lines_outline(),
            ViewMode::Table => self.table_outline(),
            ViewMode::Tree => self.tree_outline(),
            ViewMode::Semantic => self.semantic_outline(),
            ViewMode::Formatted => {
                if let Some(view) = self.formatted_view() {
                    return view.outline();
                }
                let mut out = Outline::default();
                match self.formatted_failure() {
                    Some((note, true)) => _ = out.push(0, note, String::new(), None),
                    Some((error, false)) => list_error(&mut out, error),
                    None => {}
                }
                out.finish()
            }
        }
    }

    fn place(&self) -> Option<Place> {
        match self.listed_mode() {
            ViewMode::Text => self.cur_block.map(Place::Difference),
            ViewMode::Table => self.table_cursor().map(Place::Record),
            ViewMode::Tree => self.tree.view.selected.map(Place::Node),
            ViewMode::Semantic => self.semantic_selected().map(Place::Change),
            ViewMode::Formatted => self.formatted_view().and_then(Navigable::place),
        }
    }

    fn go_to_place(&mut self, place: Place) {
        match place {
            Place::Difference(b) if self.listed_mode() == ViewMode::Text => {
                if b < self.diff.blocks.len() {
                    self.select_block(b);
                }
            }
            Place::Row(row) if self.listed_mode() == ViewMode::Text => {
                self.cur_block = None;
                self.sel_anchor = None;
                self.cursor_row = Some(row);
                self.scroll_to = Some(row);
            }
            Place::Record(row) => {
                if self.keyed().is_some() {
                    self.select_keyed_row(row);
                } else if row < self.table.diff.rows.len() {
                    let normalizer = diff::Normalizer::new(&self.opts);
                    let column = self.changed_cells(row, &normalizer).first().map(|c| c.1);
                    let aligned = self.table.diff.rows[row];
                    let pane = std::iter::once(self.active_pane)
                        .chain(0..self.n())
                        .find(|&p| aligned.line(p).is_some())
                        .unwrap_or(self.active_pane);
                    self.select_table_row(row, pane, column.unwrap_or(self.table.column));
                }
            }
            Place::Node(row) => {
                self.tree_step(|view, diff| view.select(diff, row));
            }
            Place::Change(i) => self.select_change(i),
            place => {
                self.formatted_step(|view| view.go_to_place(place));
            }
        }
    }

    fn details(&self, place: Place) -> Details {
        match place {
            Place::Difference(b) if self.listed_mode() == ViewMode::Text => self.lines_details(b),
            Place::Record(row) => self.table_details(row),
            Place::Node(row) => self.tree_details(row),
            Place::Change(i) => self.semantic_details(i),
            place => self
                .formatted_view()
                .map(|view| view.details(place))
                .unwrap_or_default(),
        }
    }

    fn open_source(&mut self, place: Place) {
        let line = match place {
            Place::Record(row) => self.table.diff.rows.get(row).and_then(|aligned| {
                (0..self.n()).rev().find_map(|p| {
                    let table = self.table.docs[p].as_ref().ok()?;
                    let record = table.records.get(aligned.line(p)?)?;
                    Some((p, record.lines.start))
                })
            }),
            Place::Node(row) => self.tree_result().and_then(|t| {
                let at = |s: usize| Some((s, t.diff.location(s, row)?.1.saturating_sub(1)));
                at(1).or_else(|| at(0))
            }),
            Place::Change(i) => self.change_source(i),
            _ => None,
        };
        if let Some((side, line)) = line {
            self.set_view_mode(ViewMode::Text);
            self.show_line(side, line);
        }
    }
}
