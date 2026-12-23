//! The comparison of two large text files. Each line is hashed under the compare options, the
//! hashes are lined up, and every line that is then called equal is compared itself.
use super::align::{self, Match};
use super::lines::{self, Index, Line, Walk};
use super::source::Source;
use super::spill::Spill;
use super::{Phase, Progress};
use crate::core::diff::{DiffOptions, Normalizer};
use crate::core::text::{Eol, EolCounts, TextEncoding};
use crate::core::{cancel, diff};
use anyhow::Result;
use std::ops::Range;

/// Differences kept apart; more are joined with their neighbours.
const MOST_HUNKS: usize = 1 << 21;

/// Lines that are not on the other side, or are other ones there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub left: Range<u64>,
    pub right: Range<u64>,
    /// Of blank lines or lines that a filter leaves out, so that it does not count.
    pub ignored: bool,
}

impl Hunk {
    fn rows(&self) -> u64 {
        (self.left.end - self.left.start).max(self.right.end - self.right.start)
    }
}

/// What two files have besides their lines, compared as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Encoding,
    EndOfLines,
}

/// Compare options that need more than a line at a time and are left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skipped {
    Comments,
    NumericTolerance,
    BlockFilters,
    MovedLines,
    Prettify,
}

#[derive(Debug)]
pub struct TextDiff {
    pub index: [Index; 2],
    pub hunks: Vec<Hunk>,
    /// For each hunk, how many rows the hunks before it take more than their left lines.
    extra: Vec<u64>,
    pub rows: u64,
    pub formats: Vec<Format>,
    pub skipped: Vec<Skipped>,
    /// Every difference is listed on its own, by a way with the fewest changes in each part.
    /// Without this, lines may count as different that have their like nearby. Lines shown as
    /// equal are equal either way.
    pub exact: bool,
    /// Lines shown as equal have the same bytes, with the ends of the lines.
    pub same_bytes: bool,
    /// Whether some lines end with CR alone.
    pub lone_cr: bool,
    /// Lines too long to be read under the options, compared byte by byte.
    pub long_lines: u64,
}

/// The options that a comparison in parts cannot follow.
pub fn skipped(options: &DiffOptions) -> Vec<Skipped> {
    let blocks = options.block_filters_enabled
        && options
            .block_filters
            .iter()
            .any(|(a, b)| !a.is_empty() && !b.is_empty());
    [
        (options.ignore_comments, Skipped::Comments),
        (options.numeric_tolerance_enabled, Skipped::NumericTolerance),
        (blocks, Skipped::BlockFilters),
        (options.detect_moved, Skipped::MovedLines),
        (options.prettify, Skipped::Prettify),
    ]
    .into_iter()
    .filter_map(|(on, skipped)| on.then_some(skipped))
    .collect()
}

/// A number from bytes, other ones for other bytes but for rare chances.
fn hash(bytes: &[u8], seed: u64) -> u64 {
    let mix = |a: u64, b: u64| {
        let wide = u128::from(a) * u128::from(b);
        wide as u64 ^ (wide >> 64) as u64
    };
    const KEYS: [u64; 3] = [
        0x9e37_79b9_7f4a_7c15,
        0xe703_7ed1_a0b4_28db,
        0x8ebc_6af0_9c88_c6e3,
    ];
    let mut state = seed ^ KEYS[0];
    let word = |part: &[u8]| {
        let mut word = [0; 8];
        word[..part.len()].copy_from_slice(part);
        u64::from_le_bytes(word)
    };
    let (parts, rest) = bytes.as_chunks::<16>();
    for part in parts {
        state = mix(word(&part[..8]) ^ KEYS[1], word(&part[8..]) ^ state);
    }
    let (a, b) = rest.split_at(rest.len().min(8));
    mix(
        mix(word(a) ^ KEYS[1], word(b) ^ state),
        bytes.len() as u64 ^ KEYS[2],
    )
}

/// How the lines of one side are read under the options.
struct Reading {
    normalizer: Normalizer,
    /// Lines are the same when their bytes are.
    plain: bool,
    ignores: bool,
    ends_count: bool,
}

impl Reading {
    fn new(options: &DiffOptions, encodings: [TextEncoding; 2]) -> Reading {
        let normalizer = Normalizer::new(options);
        Reading {
            plain: encodings[0] == encodings[1] && normalizer.borrows_keys(),
            ignores: normalizer.ignores_lines(),
            ends_count: !options.ignore_eol,
            normalizer,
        }
    }

    /// Which end of a line it is, where that counts. None at all always does.
    fn end(&self, eol: Option<Eol>) -> u64 {
        match eol {
            None => 1,
            _ if !self.ends_count => 0,
            Some(Eol::Lf) => 2,
            Some(Eol::CrLf) => 3,
            Some(Eol::Cr) => 4,
        }
    }

    /// The hash of a line, whose lowest bit tells that it does not count.
    fn token(&self, index: &Index, source: &Source, line: &Line) -> Result<u64> {
        let end = self.end(line.eol);
        let Some(bytes) = line.bytes else {
            let mut state = end;
            let mut buf = vec![0; 1 << 20];
            let mut at = line.at.start;
            while at < line.at.end {
                cancel::check();
                let most = buf.len().min((line.at.end - at) as usize);
                let got = source.read_at(at, &mut buf[..most])?;
                state = hash(&buf[..got], state);
                at += got as u64;
            }
            return Ok(state & !1);
        };
        if self.plain && !self.ignores {
            return Ok(hash(bytes, end) & !1);
        }
        let text = index.decode(bytes, false);
        let key = self.normalizer.key(&text);
        let ignorable = self.ignores && self.normalizer.is_ignorable(&text);
        Ok(hash(key.as_bytes(), end) & !1 | u64::from(ignorable))
    }

    /// How much alike two lines are.
    fn alike(
        &self,
        index: [&Index; 2],
        sources: [&Source; 2],
        a: &Line,
        b: &Line,
    ) -> Result<Alike> {
        if self.end(a.eol) != self.end(b.eol) {
            return Ok(Alike::No);
        }
        let one_encoding = index[0].encoding == index[1].encoding;
        let of_bytes = |same: bool| match same {
            true if a.eol == b.eol && one_encoding => Alike::Bytes,
            true => Alike::Counts,
            false => Alike::No,
        };
        let (Some(x), Some(y)) = (a.bytes, b.bytes) else {
            let same = a.bytes.is_none()
                && b.bytes.is_none()
                && super::binary::same_bytes(sources, [a.at.clone(), b.at.clone()])?;
            return Ok(of_bytes(same));
        };
        if x == y && one_encoding || self.plain {
            return Ok(of_bytes(x == y));
        }
        let texts = [index[0].decode(x, false), index[1].decode(y, false)];
        let same = self.normalizer.key(&texts[0]) == self.normalizer.key(&texts[1]);
        Ok(if same { Alike::Counts } else { Alike::No })
    }
}

enum Alike {
    No,
    /// The options have them count as equal, though their bytes are others.
    Counts,
    Bytes,
}

struct Side {
    index: Index,
    tokens: Spill,
    ends: EolCounts,
    long: u64,
}

fn read_side(
    source: &Source,
    found: (TextEncoding, u64),
    reading: &Reading,
    progress: &Progress,
) -> Result<Side> {
    let (mut tokens, mut ends, mut long) = (Spill::new(), EolCounts::default(), 0);
    let mut told = 0;
    // The index is only complete when all lines are read, but its encoding is known.
    let decoder = Index::empty(found);
    let index = Index::build(source, found, |line| {
        long += u64::from(line.bytes.is_none());
        ends.add(line.eol);
        if line.at.end - told > 1 << 22 {
            progress.add(line.at.end - told);
            told = line.at.end;
        }
        tokens.push(reading.token(&decoder, source, &line)?)
    })?;
    Ok(Side {
        index,
        tokens,
        ends,
        long,
    })
}

/// Compares two files line by line under the options that a line at a time allows.
pub fn compare(
    sources: [&Source; 2],
    options: &DiffOptions,
    encodings: [Option<TextEncoding>; 2],
    progress: &Progress,
) -> Result<TextDiff> {
    progress.begin(Phase::Reading, sources.iter().map(|s| s.len()).sum());
    let job = cancel::current();
    let both = |work: &(dyn Fn(usize) -> Result<Side> + Sync)| -> Result<[Side; 2]> {
        let (a, b) = std::thread::scope(|scope| {
            let other = scope.spawn(|| cancel::share(&job, || work(1)));
            (work(0), other.join())
        });
        let b = b.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        cancel::check();
        // Without a result it was stopped, and the check above has left.
        Ok([a?, b.expect("not stopped")?])
    };
    let found = [
        lines::encoding(sources[0], encodings[0])?,
        lines::encoding(sources[1], encodings[1])?,
    ];
    let kinds = found.map(|(encoding, _)| encoding);
    let [a, b] = both(&|side| {
        let reading = Reading::new(options, kinds);
        read_side(sources[side], found[side], &reading, progress)
    })?;
    let (mut left, mut right) = (a.tokens, b.tokens);
    let index = [a.index, b.index];
    progress.begin(Phase::Comparing, index[0].lines + index[1].lines);
    let mut tokens = Tokens::new([&mut left, &mut right]);
    let aligned = align::align(tokens.sides(), progress)?;
    let reading = Reading::new(options, kinds);
    let (matches, same_bytes) = verify(sources, &index, &reading, aligned.matches, progress)?;
    let mut out = TextDiff {
        hunks: Vec::new(),
        extra: Vec::new(),
        rows: 0,
        formats: formats([&a.ends, &b.ends], &index, options),
        skipped: skipped(options),
        exact: aligned.shortest,
        same_bytes: same_bytes && index[0].bom == index[1].bom,
        lone_cr: a.ends.lone_cr() || b.ends.lone_cr(),
        long_lines: a.long.max(b.long),
        index,
    };
    out.fill(&matches, &mut tokens, reading.ignores)?;
    for source in sources {
        source.check_fresh()?;
    }
    Ok(out)
}

fn formats(ends: [&EolCounts; 2], index: &[Index; 2], options: &DiffOptions) -> Vec<Format> {
    let mut out = Vec::new();
    let of = |i: &Index| (i.encoding, i.bom);
    if !options.ignore_codepage && of(&index[0]) != of(&index[1]) {
        out.push(Format::Encoding);
    }
    let kinds = |e: &EolCounts| (e.dominant(), e.mixed());
    if !options.ignore_eol && kinds(ends[0]) != kinds(ends[1]) {
        out.push(Format::EndOfLines);
    }
    out
}

/// The hashes of both sides, with the bit for lines that do not count taken off while they are
/// lined up.
struct Tokens<'a> {
    sides: [&'a mut Spill; 2],
}

impl<'a> Tokens<'a> {
    fn new(sides: [&'a mut Spill; 2]) -> Tokens<'a> {
        Tokens { sides }
    }

    fn sides(&mut self) -> [&mut Spill; 2] {
        let [a, b] = &mut self.sides;
        [a, b]
    }

    /// Whether no line in these ranges counts.
    fn ignorable(&mut self, hunk: &Hunk) -> Result<bool> {
        for (side, range) in [&hunk.left, &hunk.right].into_iter().enumerate() {
            let mut at = range.start;
            while at < range.end {
                let part = self.sides[side].read(at..range.end.min(at + (1 << 12)))?;
                if part.iter().any(|token| token & 1 == 0) {
                    return Ok(false);
                }
                at += part.len() as u64;
            }
        }
        Ok(true)
    }
}

/// Compares the lines that were matched, and takes apart the matches that are none. Also says
/// whether all that are left have the same bytes.
fn verify(
    sources: [&Source; 2],
    index: &[Index; 2],
    reading: &Reading,
    matches: Vec<Match>,
    progress: &Progress,
) -> Result<(Vec<Match>, bool)> {
    let mut same_bytes = true;
    progress.begin(Phase::Checking, index[0].lines);
    let mut walks: Option<([Walk; 2], [u64; 2])> = None;
    let mut out = Vec::with_capacity(matches.len());
    for m in matches {
        let at = [m.left, m.right];
        // On from where the last match ended, or from a position kept, whichever is nearer.
        let near = |now: u64, to: u64| to >= now && to - now < 4096;
        let (walks, now) = match &mut walks {
            Some(held) if near(held.1[0], at[0]) && near(held.1[1], at[1]) => held,
            held => {
                let new = [
                    index[0].walk(sources[0], at[0])?,
                    index[1].walk(sources[1], at[1])?,
                ];
                held.insert((new, at))
            }
        };
        for side in 0..2 {
            while now[side] < at[side] {
                walks[side].next()?;
                now[side] += 1;
            }
        }
        let mut from = 0;
        let [left, right] = walks;
        for n in 0..m.len {
            let (Some(a), Some(b)) = (left.next()?, right.next()?) else {
                anyhow::bail!(super::source::Changed(sources[0].path().to_path_buf()));
            };
            match reading.alike([&index[0], &index[1]], sources, &a, &b)? {
                Alike::Bytes => {}
                Alike::Counts => same_bytes = false,
                Alike::No => {
                    out.push(Match {
                        len: n - from,
                        left: m.left + from,
                        right: m.right + from,
                    });
                    from = n + 1;
                }
            }
            if n & 0xffff == 0xffff {
                progress.add(1 << 16);
            }
        }
        *now = [at[0] + m.len, at[1] + m.len];
        progress.add(m.len & 0xffff);
        out.push(Match {
            len: m.len - from,
            left: m.left + from,
            right: m.right + from,
        });
    }
    out.retain(|m| m.len > 0);
    Ok((out, same_bytes))
}

impl TextDiff {
    /// Makes the hunks of what lies between the matches.
    fn fill(&mut self, matches: &[Match], tokens: &mut Tokens, ignores: bool) -> Result<()> {
        let end = Match {
            left: self.index[0].lines,
            right: self.index[1].lines,
            len: 0,
        };
        let mut at = (0, 0);
        // Equal lines between two hunks that are joined because there are too many.
        let mut join = 0;
        for m in matches.iter().chain([&end]) {
            let hunk = Hunk {
                left: at.0..m.left,
                right: at.1..m.right,
                ignored: false,
            };
            at = (m.left + m.len, m.right + m.len);
            if hunk.rows() == 0 {
                continue;
            }
            let ignored = ignores && tokens.ignorable(&hunk)?;
            match self.hunks.last_mut() {
                Some(last) if join > 0 && hunk.left.start - last.left.end <= join => {
                    last.left.end = hunk.left.end;
                    last.right.end = hunk.right.end;
                    last.ignored &= ignored;
                }
                _ => self.hunks.push(Hunk { ignored, ..hunk }),
            }
            if self.hunks.len() >= MOST_HUNKS {
                self.exact = false;
                join = (join * 4).max(4);
                self.join(join);
            }
        }
        let mut extra = 0;
        for hunk in &self.hunks {
            self.extra.push(extra);
            extra += hunk.rows() - (hunk.left.end - hunk.left.start);
        }
        self.rows = self.index[0].lines + extra;
        Ok(())
    }

    fn join(&mut self, gap: u64) {
        let hunks = std::mem::take(&mut self.hunks);
        for hunk in hunks {
            match self.hunks.last_mut() {
                Some(last) if hunk.left.start - last.left.end <= gap => {
                    last.left.end = hunk.left.end;
                    last.right.end = hunk.right.end;
                    last.ignored &= hunk.ignored;
                }
                _ => self.hunks.push(hunk),
            }
        }
    }

    /// Whether nothing that counts is different.
    pub fn identical(&self) -> bool {
        self.formats.is_empty() && self.hunks.iter().all(|h| h.ignored)
    }

    pub fn significant(&self) -> usize {
        self.hunks.iter().filter(|h| !h.ignored).count()
    }

    /// The row that hunk `at` starts in.
    pub fn row_of(&self, at: usize) -> u64 {
        self.hunks[at].left.start + self.extra[at]
    }

    /// The last hunk that starts in or before a row.
    pub fn hunk_before(&self, row: u64) -> Option<usize> {
        // The rows rise with the hunks.
        let mut range = 0..self.hunks.len();
        while range.start < range.end {
            let middle = range.start + (range.end - range.start) / 2;
            if self.row_of(middle) <= row {
                range.start = middle + 1;
            } else {
                range.end = middle;
            }
        }
        range.start.checked_sub(1)
    }

    /// The lines shown in a row, and the hunk it belongs to.
    pub fn row(&self, row: u64) -> ([Option<u64>; 2], Option<usize>) {
        let Some(at) = self.hunk_before(row) else {
            let line = |side: usize| (row < self.index[side].lines).then_some(row);
            return ([line(0), line(1)], None);
        };
        let hunk = &self.hunks[at];
        let into = row - self.row_of(at);
        if into < hunk.rows() {
            let line = |r: &Range<u64>| (into < r.end - r.start).then_some(r.start + into);
            return ([line(&hunk.left), line(&hunk.right)], Some(at));
        }
        let after = into - hunk.rows();
        let line = |end: u64, side: usize| {
            let line = end + after;
            (line < self.index[side].lines).then_some(line)
        };
        ([line(hunk.left.end, 0), line(hunk.right.end, 1)], None)
    }

    /// The row that shows a line of a side.
    pub fn row_of_line(&self, side: usize, line: u64) -> u64 {
        let start = |h: &Hunk| [h.left.start, h.right.start][side];
        let range = |h: &Hunk| [h.left.clone(), h.right.clone()][side].clone();
        let after = self.hunks.partition_point(|h| start(h) <= line);
        // Several hunks may have none of this side's lines and start at the same one.
        let Some(at) = after.checked_sub(1) else {
            return line;
        };
        let hunk = &self.hunks[at];
        let into = line - range(hunk).start;
        if into < range(hunk).end - range(hunk).start {
            return self.row_of(at) + into;
        }
        self.row_of(at) + hunk.rows() + (line - range(hunk).end)
    }

    /// The spans in which two lines shown side by side differ.
    pub fn inline(&self, a: &str, b: &str, options: &DiffOptions) -> [Vec<Range<usize>>; 2] {
        let (a, b) = diff::inline_diff(a, b, options);
        [a, b]
    }
}

/// The next line from `from` on (or before it) that has the text, and its side's line number.
pub fn find(
    source: &Source,
    index: &Index,
    needle: &regex::Regex,
    from: u64,
    forward: bool,
    progress: &Progress,
) -> Result<Option<u64>> {
    progress.begin(
        Phase::Checking,
        if forward {
            index.lines.saturating_sub(from)
        } else {
            from
        },
    );
    let look = |range: Range<u64>, first: bool| -> Result<Option<u64>> {
        let mut walk = index.walk(source, range.start)?;
        let mut found = None;
        for at in range {
            cancel::check_every(at as usize, 256);
            let Some(line) = walk.next()? else { break };
            let hit = match line.bytes {
                Some(bytes) => needle.is_match(&index.decode(bytes, false)),
                None => find_in_long(source, index, needle, line.at)?,
            };
            if hit {
                found = Some(at);
                if first {
                    break;
                }
            }
        }
        Ok(found)
    };
    const PART: u64 = 1 << 14;
    if forward {
        let mut at = from;
        while at < index.lines {
            let part = at..index.lines.min(at + PART);
            if let Some(found) = look(part.clone(), true)? {
                return Ok(Some(found));
            }
            progress.add(PART);
            at = part.end;
        }
    } else {
        let mut at = from.min(index.lines);
        while at > 0 {
            let part = at.saturating_sub(PART)..at;
            if let Some(found) = look(part.clone(), false)? {
                return Ok(Some(found));
            }
            progress.add(PART);
            at = part.start;
        }
    }
    Ok(None)
}

/// Looks through a line that is not held whole, in parts that overlap by [`OVERLAP`] bytes; text
/// longer than that across two parts is not found.
fn find_in_long(
    source: &Source,
    index: &Index,
    needle: &regex::Regex,
    at: Range<u64>,
) -> Result<bool> {
    const OVERLAP: u64 = 1 << 16;
    let mut from = at.start;
    while from < at.end {
        cancel::check();
        let to = at.end.min(from + (4 << 20));
        let mut bytes = vec![0; (to - from) as usize];
        source.read_at(from, &mut bytes)?;
        if needle.is_match(&index.decode(&bytes, to < at.end)) {
            return Ok(true);
        }
        from = if to == at.end { to } else { to - OVERLAP };
    }
    Ok(false)
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
