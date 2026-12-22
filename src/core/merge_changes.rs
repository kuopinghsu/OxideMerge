//! Which changes a 3-way merge result still lacks.
//!
//! A change made on one side only, or the same on both, needs no decision: *Auto-merge* copies
//! it into the result. It is *missing* while the result is, at that place, still as the base was
//! when the merge opened. Anything else there is somebody's decision: a side taken, both, or an
//! edit by hand. Comparing the sides with the result as it is now cannot tell the two apart: a
//! conflict settled for the left looks just like a change that only the right made.

use super::diff::{self, BlockKind, DiffOptions, SyncPoint};
use super::text::{Eol, TextDoc, TextEncoding};
use std::ops::Range;

/// Lines of one side that the result lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The side it comes from: 0 left, 2 right. The left for the same change on both.
    pub from: usize,
    /// Its lines there; empty for a deletion.
    pub source: Range<usize>,
    /// The lines of the base it replaces.
    pub base: Range<usize>,
    /// Where those are in the result.
    pub at: Range<usize>,
    /// The line endings of `source`, a change of only the endings by the other side included.
    pub endings: Vec<Eol>,
}

/// What a merge result lacks; see [`missing`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Missing {
    /// In the order of the result.
    pub changes: Vec<Change>,
    /// Lines of the result whose text stays, with the line ending one side gave them.
    pub endings: Vec<(usize, Eol)>,
    pub encoding: Option<TextEncoding>,
    pub bom: Option<bool>,
    pub final_newline: Option<bool>,
}

impl Missing {
    /// How many there are: each block of lines, and each property of the file, counts as one.
    pub fn count(&self) -> usize {
        self.changes.len()
            + usize::from(!self.endings.is_empty())
            + usize::from(self.encoding.is_some() || self.bom.is_some())
            + usize::from(self.final_newline.is_some())
    }

    /// One number for each of them, the same as long as the change is the same, wherever the
    /// result has it by now.
    pub fn keys(&self, left: &TextDoc, right: &TextDoc) -> Vec<u64> {
        use std::hash::{Hash, Hasher};
        fn key(of: impl Hash) -> u64 {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            of.hash(&mut h);
            h.finish()
        }
        let mut keys: Vec<u64> = self
            .changes
            .iter()
            .map(|c| {
                let side = if c.from == 0 { left } else { right };
                key((c.from, &c.base, &side.lines[c.source.clone()]))
            })
            .collect();
        if !self.endings.is_empty() {
            keys.push(key("endings"));
        }
        if self.encoding.is_some() || self.bom.is_some() {
            keys.push(key("encoding"));
        }
        if self.final_newline.is_some() {
            keys.push(key("final newline"));
        }
        keys
    }
}

/// What `base` becomes from its two sides: the change of the only side that made one, or of
/// both; otherwise `base`.
fn merged<T: PartialEq + Clone>(left: &T, base: &T, right: &T) -> T {
    if left == base {
        right.clone()
    } else if right == base || left == right {
        left.clone()
    } else {
        base.clone()
    }
}

/// `merged`, when that is a change the result does not have: it is still as the base.
fn lacks<T: PartialEq + Clone>(left: &T, base: &T, right: &T, result: &T) -> Option<T> {
    let to = merged(left, base, right);
    (to != *base && result == base).then_some(to)
}

/// A place where the result is no longer as the base: the lines of each.
#[derive(Debug)]
struct Edit {
    base: Range<usize>,
    result: Range<usize>,
}

/// The result as edits of the base.
struct Edits<'a> {
    base: &'a [String],
    result: &'a [String],
    /// In order.
    edits: Vec<Edit>,
}

impl<'a> Edits<'a> {
    fn new(base: &'a [String], result: &'a [String]) -> Edits<'a> {
        let edits = if base == result {
            Vec::new()
        } else {
            // Every difference counts, whatever the compare shown ignores.
            let every = DiffOptions {
                detect_moved: false,
                ..Default::default()
            };
            diff::compute(&[base, result], &every)
                .blocks
                .into_iter()
                .map(|b| {
                    let [base, result, _] = b.ranges;
                    Edit { base, result }
                })
                .collect()
        };
        Edits {
            base,
            result,
            edits,
        }
    }

    /// The edits that touch the base lines `at`, or its place when it is empty, those next to
    /// it included.
    fn near(&self, at: &Range<usize>) -> &[Edit] {
        let first = self.edits.partition_point(|e| e.base.end < at.start);
        let n = self.edits[first..].partition_point(|e| e.base.start <= at.end);
        &self.edits[first..first + n]
    }

    /// Where base line `line` is in the result when no edit before it touches it: moved by what
    /// the edits before it added and took away.
    fn moved(&self, line: usize) -> usize {
        let n = self.edits.partition_point(|e| e.base.end <= line);
        n.checked_sub(1).map_or(line, |i| {
            let e = &self.edits[i];
            e.result.end + (line - e.base.end)
        })
    }

    /// The result's line for base line `line`, when it is kept.
    fn kept(&self, line: usize) -> Option<usize> {
        let n = self.edits.partition_point(|e| e.base.end <= line);
        (self.edits.get(n).is_none_or(|e| line < e.base.start)).then(|| self.moved(line))
    }

    /// The base line for line `line` of the result, when it is kept.
    fn original(&self, line: usize) -> Option<usize> {
        let n = self.edits.partition_point(|e| e.result.end <= line);
        if self.edits.get(n).is_some_and(|e| line >= e.result.start) {
            return None;
        }
        Some(n.checked_sub(1).map_or(line, |i| {
            let e = &self.edits[i];
            e.base.end + (line - e.result.end)
        }))
    }

    /// Whether the result keeps the lines `at`, of which there are some, together with the line
    /// before and after them and nothing between.
    fn has_all(&self, at: &Range<usize>) -> bool {
        if at.is_empty() {
            return false;
        }
        let Some(first) = self.kept(at.start) else {
            return false;
        };
        // The start and the end of the file are the same as such a line.
        let before = match at.start.checked_sub(1) {
            Some(line) => self.kept(line).map(|to| to + 1) == Some(first),
            None => first == 0,
        };
        let after = if at.end < self.base.len() {
            self.kept(at.end)
        } else {
            Some(self.result.len())
        };
        before
            && after == Some(first + at.len())
            && at
                .clone()
                .zip(first..)
                .all(|(line, to)| self.kept(line) == Some(to))
    }

    /// Where the result has the base lines `base` that `source` replaces, or `None` when it was
    /// edited there.
    fn untouched(&self, base: &Range<usize>, source: &[String]) -> Option<Range<usize>> {
        if self.same_elsewhere(base, source) {
            return None;
        }
        let near = self.near(base);
        if !base.is_empty() {
            let touched = near.iter().any(|e| {
                if e.base.is_empty() {
                    base.start < e.base.start && e.base.start < base.end
                } else {
                    e.base.start < base.end && base.start < e.base.end
                }
            });
            let start = self.moved(base.start);
            return (!touched).then(|| start..start + base.len());
        }
        // Lines to insert. An edit that ends or starts there leaves the place as it was, unless
        // it added lines itself, or already has some of these.
        let p = base.start;
        let touched = near.iter().any(|e| {
            let inside = e.base.start < p && p < e.base.end;
            let grown = e.result.len() > e.base.len();
            let has = || {
                self.result[e.result.clone()]
                    .iter()
                    .any(|l| !l.trim().is_empty() && source.contains(l))
            };
            inside || grown || has()
        });
        if touched {
            return None;
        }
        let at = match near.iter().find(|e| e.base.end == p) {
            Some(e) => e.result.end,
            None => match near.iter().find(|e| e.base.start == p) {
                Some(e) => e.result.start,
                None => self.moved(p),
            },
        };
        Some(at..at)
    }

    /// Whether the result has this insertion or deletion already, shown at another line: among
    /// repeated lines, such as closing brackets, one compare can place it higher than another.
    fn same_elsewhere(&self, base: &Range<usize>, source: &[String]) -> bool {
        if !base.is_empty() && !source.is_empty() {
            return false;
        }
        let n = base.len().max(source.len());
        // The nearest edits on both sides are enough: between two others lies text that is kept.
        let first = self.edits.partition_point(|e| e.base.end < base.start);
        self.edits[first.saturating_sub(1)..]
            .iter()
            .take(3)
            .any(|e| {
                if e.base.len() != base.len() || e.result.len() != source.len() {
                    return false;
                }
                let (lo, hi) = (e.base.start.min(base.start), e.base.start.max(base.start));
                // Both give the same text when the lines from the one place to the other repeat
                // with the length of what was inserted or deleted.
                if base.is_empty() {
                    let (upper, lower) = if e.base.start <= base.start {
                        (&self.result[e.result.clone()], source)
                    } else {
                        (source, &self.result[e.result.clone()])
                    };
                    let between = &self.base[lo..hi];
                    upper.iter().chain(between).eq(between.iter().chain(lower))
                } else {
                    let whole = &self.base[lo..hi + n];
                    whole[..hi - lo].iter().eq(whole[n..].iter())
                }
            })
    }
}

/// The changes `result` lacks: those that one side made to `base`, or both made alike, where
/// the result is still as `base`. `sync` names lines of the left, the result and the right.
pub fn missing(
    [left, base, right]: [&TextDoc; 3],
    result: &TextDoc,
    opts: &DiffOptions,
    comments: Option<&super::comments::CommentSyntax>,
    sync: &[SyncPoint],
) -> Missing {
    let edits = Edits::new(&base.lines, &result.lines);
    let sync: Vec<SyncPoint> = sync
        .iter()
        .filter_map(|&[l, m, r]| Some([l, edits.original(m)?, r]))
        .collect();
    let docs = [left, base, right];
    let sides = docs.map(|d| d.lines.as_slice());
    // Moved lines are only marks.
    let plain = DiffOptions {
        detect_moved: false,
        ..opts.clone()
    };
    let d = diff::compute_synced(&sides, &plain, comments, &sync);
    // The result as edits of each side, once a change of that side looks missing.
    let mut of_side: [Option<Edits>; 3] = [None, None, None];
    let mut out = Missing::default();
    for b in d.blocks.iter().filter(|b| !b.ignored) {
        let from = match b.kind {
            BlockKind::LeftOnly | BlockKind::BothSame => 0,
            BlockKind::RightOnly => 2,
            _ => continue,
        };
        let source = b.ranges[from].clone();
        let Some(at) = edits.untouched(&b.ranges[1], &sides[from][source.clone()]) else {
            continue;
        };
        // Among lines that repeat, the edits of the base can pair other lines than the change
        // does. The side itself then tells: the result has these lines of it.
        if !edits.edits.is_empty()
            && of_side[from]
                .get_or_insert_with(|| Edits::new(sides[from], &result.lines))
                .has_all(&source)
        {
            continue;
        }
        out.changes.push(Change {
            from,
            endings: source
                .clone()
                .map(|i| docs[from].line_eol(i).unwrap_or(docs[from].eol))
                .collect(),
            source,
            base: b.ranges[1].clone(),
            at,
        });
    }
    if !opts.ignore_eol {
        // The alignment of the text also places changes of only the line endings. A side
        // without the line has made none.
        for row in &d.rows {
            let Some(line) = row.line(1) else { continue };
            let was = base.line_eol(line).unwrap_or(base.eol);
            let of = |p: usize| row.line(p).and_then(|i| docs[p].line_eol(i)).unwrap_or(was);
            let to = merged(&of(0), &was, &of(2));
            if to != was {
                if let Some(at) = edits.kept(line) {
                    if result.line_eol(at).unwrap_or(result.eol) == was {
                        out.endings.push((at, to));
                    }
                }
            }
            // The text of one side can come with the ending of the other.
            let i = out.changes.partition_point(|c| c.base.end <= line);
            if let Some(c) = out.changes.get_mut(i).filter(|c| c.base.start <= line) {
                if let Some(s) = row.line(c.from).filter(|s| c.source.contains(s)) {
                    c.endings[s - c.source.start] = to;
                }
            }
        }
        // Lines to be replaced take their endings from the change.
        let changes = &out.changes;
        out.endings.retain(|&(at, _)| {
            let i = changes.partition_point(|c| c.at.end <= at);
            changes.get(i).is_none_or(|c| at < c.at.start)
        });
    }
    if !opts.ignore_codepage {
        out.encoding = lacks(
            &left.encoding,
            &base.encoding,
            &right.encoding,
            &result.encoding,
        );
        out.bom = lacks(&left.bom, &base.bom, &right.bom, &result.bom);
    }
    out.final_newline = lacks(
        &left.final_newline,
        &base.final_newline,
        &right.final_newline,
        &result.final_newline,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> TextDoc {
        TextDoc::from_text(None, text)
    }

    /// `of` with the default options: each change as its side, the result's lines it replaces
    /// and its own lines.
    fn lacking(of: [&str; 4]) -> Vec<(usize, Range<usize>, String)> {
        let [left, base, right, result] = of.map(doc);
        missing(
            [&left, &base, &right],
            &result,
            &DiffOptions::default(),
            None,
            &[],
        )
        .changes
        .into_iter()
        .map(|c| {
            let side = if c.from == 0 { &left } else { &right };
            (c.from, c.at, side.lines[c.source].join(" "))
        })
        .collect()
    }

    #[test]
    fn a_change_is_missing_while_the_result_is_as_the_base_there() {
        let (left, base, right) = ("a\nL\nc\nd\n", "a\nb\nc\nd\n", "a\nb\nc\nR\n");
        assert_eq!(
            lacking([left, base, right, base]),
            [(0, 1..2, "L".into()), (2, 3..4, "R".into())]
        );
        assert_eq!(lacking([left, base, right, left]), [(2, 3..4, "R".into())]);
        assert_eq!(lacking([left, base, right, "a\nL\nc\nR\n"]), []);
        // Written by hand instead: decided.
        assert_eq!(lacking([left, base, right, "a\nmine\nc\nR\n"]), []);
        // Lines added above move the place.
        assert_eq!(
            lacking([left, base, right, "x\ny\na\nb\nc\nR\n"]),
            [(0, 3..4, "L".into())]
        );
        // The same change on both sides is one.
        assert_eq!(lacking([left, base, left, base]), [(0, 1..2, "L".into())]);
    }

    #[test]
    fn a_settled_conflict_is_not_missing_the_other_side() {
        let (left, base, right) = ("a\nleft\nc\n", "a\nb\nc\n", "a\nright\nc\n");
        for result in [left, base, right, "a\nleft\nright\nc\n", "a\nc\n"] {
            assert_eq!(lacking([left, base, right, result]), [], "{result}");
        }
        // Part of the side taken is as the base was: it belongs to the conflict all the same.
        let (left, base, right) = ("p\nk\nn\n", "m\nn\n", "q\nk\nr\n");
        assert_eq!(lacking([left, base, right, left]), []);
    }

    #[test]
    fn inserted_and_deleted_lines_are_found_and_not_twice() {
        let base = "a\nb\nc\nd\n";
        let inserted = "a\nb\nnew\nc\nd\n";
        assert_eq!(
            lacking([inserted, base, base, base]),
            [(0, 2..2, "new".into())]
        );
        assert_eq!(lacking([inserted, base, base, inserted]), []);
        // The line above was edited: the place is still free.
        assert_eq!(
            lacking([inserted, base, base, "a\nB\nc\nd\n"]),
            [(0, 2..2, "new".into())]
        );
        // Taken over and edited, together with the line above.
        assert_eq!(lacking([inserted, base, base, "a\nB\nnewer\nc\nd\n"]), []);
        let deleted = "a\nd\n";
        assert_eq!(
            lacking([deleted, base, base, base]),
            [(0, 1..3, String::new())]
        );
        assert_eq!(lacking([deleted, base, base, deleted]), []);
        // Among lines that repeat, each compare may choose another of them.
        let (base, more, less) = ("}\n}\n}\nx\n", "}\n}\n}\n}\nx\n", "}\n}\nx\n");
        assert_eq!(lacking([more, base, base, more]), []);
        assert_eq!(lacking([less, base, base, less]), []);
    }

    #[test]
    fn an_edit_shown_at_another_repeated_line_is_the_same() {
        let lines = |s: &str| doc(s).lines;
        let (base, result) = (lines("}\n}\nx\n"), lines("}\n}\n}\nx\n"));
        let at = |base: Range<usize>, result: Range<usize>| vec![Edit { base, result }];
        let mut edits = Edits::new(&base, &result);
        for (place, found) in [(0, 0..1), (1, 1..2), (2, 2..3)] {
            edits.edits = at(place..place, found);
            for p in 0..=2 {
                assert!(edits.same_elsewhere(&(p..p), &lines("}\n")), "{place} {p}");
            }
            assert!(!edits.same_elsewhere(&(3..3), &lines("}\n")));
            assert!(!edits.same_elsewhere(&(1..1), &lines("y\n")));
        }
        let mut edits = Edits::new(&result, &base);
        for place in 0..3 {
            edits.edits = at(place..place + 1, place..place);
            for p in 0..3 {
                assert!(edits.same_elsewhere(&(p..p + 1), &[]), "{place} {p}");
            }
            assert!(!edits.same_elsewhere(&(3..4), &[]));
        }
    }

    #[test]
    fn line_endings_and_other_properties_count_when_they_are_compared() {
        let strict = DiffOptions {
            ignore_eol: false,
            ignore_codepage: false,
            ..Default::default()
        };
        let (left, base) = (doc("A\nb\nc\n"), doc("a\nb\nc\n"));
        let mut right = doc("a\r\nb\r\nc");
        right.bom = true;
        let of = |result: &TextDoc, opts: &DiffOptions| {
            missing([&left, &base, &right], result, opts, None, &[])
        };
        let all = of(&base, &strict);
        assert_eq!(all.changes.len(), 1);
        assert_eq!(all.changes[0].endings, [Eol::CrLf]);
        assert_eq!(all.endings, [(1, Eol::CrLf)]);
        assert_eq!((all.bom, all.final_newline), (Some(true), Some(false)));
        assert_eq!(all.count(), 4);
        assert_eq!(all.keys(&left, &right).len(), 4);
        // Ignored, line endings and the byte order mark are no difference; the end of the file is.
        assert_eq!(of(&base, &DiffOptions::default()).count(), 2);
        let mut done = doc("A\r\nb\r\nc");
        done.bom = true;
        assert_eq!(of(&done, &strict), Missing::default());
    }

    #[test]
    fn a_synchronization_point_follows_the_result() {
        let [left, base, right] = ["x\na\nb\n", "a\nb\n", "a\nb\n"].map(doc);
        let result = doc("own\na\nb\n");
        let of = |sync: &[SyncPoint]| {
            missing(
                [&left, &base, &right],
                &result,
                &DiffOptions::default(),
                None,
                sync,
            )
        };
        // The point names lines of the result, and is one of the base here.
        assert_eq!(of(&[[2, 2, 1]]), of(&[]));
    }

    /// Merges random texts: a part of what is missing is added, then a conflict is settled for
    /// one side. What is missing then is the other part. Returns how many texts there were, how
    /// often a change that was added or decided still counted as missing, and how often one that
    /// was not added did not.
    fn merge_at_random(rounds: usize, repeating: bool) -> [usize; 3] {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as usize % n
        };
        let mut wrong = [rounds, 0, 0];
        for _ in 0..rounds {
            let len = 1 + next(12);
            let mut line = |own: &str, i: usize| match next(6) {
                _ if !repeating => format!("{own}{i}"),
                0 => own.to_string(),
                n => ["a", "b", "c", "}", ""][n - 1].to_string(),
            };
            let base: Vec<String> = (0..len).map(|i| line("base", i)).collect();
            let news: Vec<String> = (0..12)
                .map(|i| line(if i < 6 { "left" } else { "right" }, i))
                .collect();
            let mut side = |own: &[String]| {
                let mut lines = base.clone();
                for put in own.chunks(2).take(next(4)) {
                    let at = next(lines.len() + 1);
                    let end = (at + next(3)).min(lines.len());
                    lines.splice(at..end, put[..next(3)].iter().cloned());
                }
                lines
            };
            let (left, right) = (side(&news[..6]), side(&news[6..]));
            let docs = [&left, &base, &right].map(|lines| TextDoc {
                lines: lines.clone(),
                ..doc("a\n")
            });
            let opts = DiffOptions::default();
            let of = |result: &TextDoc| {
                let found = missing([&docs[0], &docs[1], &docs[2]], result, &opts, None, &[]);
                let keys = found.keys(&docs[0], &docs[2]);
                (found.changes, keys)
            };
            let mut result = docs[1].clone();
            let (changes, keys) = of(&result);
            let mut rest = Vec::new();
            for (c, key) in changes.iter().zip(keys).rev() {
                if next(3) == 0 {
                    rest.push(key);
                    continue;
                }
                let lines = docs[c.from].lines[c.source.clone()].to_vec();
                result.lines.splice(c.at.clone(), lines);
            }
            let sides = [&docs[0].lines[..], &docs[1].lines, &docs[2].lines];
            let merged = Edits::new(&docs[1].lines, &result.lines);
            let conflicts = diff::compute(&sides, &opts).blocks;
            if let Some(b) = conflicts.iter().find(|b| b.kind == BlockKind::Conflict) {
                let from = 2 * next(2);
                let lines = &docs[from].lines[b.ranges[from].clone()];
                if let Some(at) = merged.untouched(&b.ranges[1], lines) {
                    result.lines.splice(at, lines.iter().cloned());
                }
            }
            let (_, keys) = of(&result);
            wrong[1] += usize::from(keys.iter().any(|k| !rest.contains(k)));
            wrong[2] += usize::from(rest.iter().any(|k| !keys.contains(k)));
        }
        wrong
    }

    #[test]
    fn exactly_what_was_not_added_or_decided_is_missing() {
        assert_eq!(merge_at_random(10_000, false), [10_000, 0, 0]);
        // Texts of hardly more than the same five lines, where nothing can tell for certain
        // which of them a change was about.
        let [_, again, lost] = merge_at_random(10_000, true);
        assert!(again <= 100 && lost <= 30, "{again} {lost}");
    }
}
