//! The comparison of two large binary files: byte by byte at the same positions, and apart from
//! that the blocks that stand at another position on the other side.
use super::source::Source;
use super::{Phase, Progress};
use crate::core::cancel;
use anyhow::{Context, Result};
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

/// Read at a time.
const PART: usize = 4 << 20;
/// Differences kept apart; more are joined with their neighbours.
const MOST_RUNS: usize = 1 << 20;

#[derive(Debug, Default)]
pub struct BinaryDiff {
    /// Where the bytes differ, in order. What only the longer file has is part of the last one.
    pub runs: Vec<Range<u64>>,
    /// Bytes that differ, counted one by one, with those that only one file has.
    pub differing: u64,
    /// Every run is listed on its own. Without this, equal bytes lie in some of them.
    pub exact: bool,
}

impl BinaryDiff {
    pub fn identical(&self) -> bool {
        self.runs.is_empty()
    }

    /// The first run that ends after `at`.
    pub fn run_at(&self, at: u64) -> usize {
        self.runs.partition_point(|r| r.end <= at)
    }

    fn add(&mut self, run: Range<u64>, join: &mut u64, most: usize) {
        self.differing += run.end - run.start;
        match self.runs.last_mut() {
            Some(last) if run.start - last.end <= *join => last.end = run.end,
            _ => self.runs.push(run),
        }
        if self.runs.len() >= most {
            self.exact = false;
            *join = (*join * 4).max(16);
            let mut kept: Vec<Range<u64>> = Vec::new();
            for run in self.runs.drain(..) {
                match kept.last_mut() {
                    Some(last) if run.start - last.end <= *join => last.end = run.end,
                    _ => kept.push(run),
                }
            }
            self.runs = kept;
        }
    }
}

/// Reads the same part of both files at the same time.
fn read_both(
    sources: [&Source; 2],
    at: [u64; 2],
    bufs: &mut [Vec<u8>; 2],
    len: usize,
) -> Result<()> {
    let [a, b] = bufs;
    let read = |side: usize, buf: &mut Vec<u8>| -> Result<()> {
        buf.resize(len, 0);
        let got = sources[side].read_at(at[side], buf)?;
        buf.truncate(got);
        Ok(())
    };
    if len < 1 << 20 {
        read(0, a)?;
        return read(1, b);
    }
    std::thread::scope(|scope| {
        let other = scope.spawn(|| read(1, b));
        read(0, a)?;
        other.join().expect("reading does not panic")
    })
}

/// Compares two files at the same positions.
pub fn compare(sources: [&Source; 2], progress: &Progress) -> Result<BinaryDiff> {
    compare_with(sources, progress, PART, MOST_RUNS)
}

fn compare_with(
    sources: [&Source; 2],
    progress: &Progress,
    part: usize,
    most: usize,
) -> Result<BinaryDiff> {
    let both = sources[0].len().min(sources[1].len());
    let longer = sources[0].len().max(sources[1].len());
    progress.begin(Phase::Comparing, both);
    let mut out = BinaryDiff {
        exact: true,
        ..BinaryDiff::default()
    };
    let (mut at, mut join) = (0, 0);
    let mut bufs = [Vec::new(), Vec::new()];
    while at < both {
        cancel::check();
        let len = part.min(usize::try_from(both - at).unwrap_or(part));
        read_both(sources, [at, at], &mut bufs, len)?;
        for run in crate::core::binary::diff_ranges(&[&bufs[0], &bufs[1]]) {
            out.add(at + run.start as u64..at + run.end as u64, &mut join, most);
        }
        at += len as u64;
        progress.add(len as u64);
    }
    if longer > both {
        out.add(both..longer, &mut join, most);
    }
    for source in sources {
        source.check_fresh()?;
    }
    Ok(out)
}

/// Whether two ranges hold the same bytes.
pub fn same_bytes(sources: [&Source; 2], ranges: [Range<u64>; 2]) -> Result<bool> {
    let len = ranges[0].end - ranges[0].start;
    if len != ranges[1].end - ranges[1].start {
        return Ok(false);
    }
    let same = same_from(sources, [ranges[0].start, ranges[1].start], len)?;
    Ok(same == len)
}

/// How many of the next `most` bytes are the same.
fn same_from(sources: [&Source; 2], at: [u64; 2], most: u64) -> Result<u64> {
    let mut bufs = [Vec::new(), Vec::new()];
    let (mut done, mut part) = (0, 1 << 12);
    while done < most {
        cancel::check();
        let len = usize::try_from(most - done).map_or(part, |left| left.min(part));
        read_both(sources, at.map(|at| at + done), &mut bufs, len)?;
        let [a, b] = &bufs;
        if a != b {
            let same = a.iter().zip(b).take_while(|(x, y)| x == y).count();
            return Ok(done + same as u64);
        }
        if a.is_empty() {
            break;
        }
        done += a.len() as u64;
        part = (part * 4).min(PART);
    }
    Ok(done)
}

/// The same bytes at another position on the right side than on the left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    pub left: Range<u64>,
    pub right: Range<u64>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Moves {
    /// In the order of the right side.
    pub blocks: Vec<Moved>,
    /// Blocks left out because the same bytes are at more than one place.
    pub ambiguous: u64,
}

/// The shortest block looked for; smaller moves are not found.
pub const BLOCK: usize = 4096;
/// Blocks of the left side held at most: in a file so large that there would be more, longer
/// ones are looked for.
const MOST_HELD: u64 = 1 << 21;
/// Blocks found at most.
const MOST_MOVES: usize = 100_000;
const FACTOR: u64 = 0x0000_0100_0000_01b3 * 2 + 1;

/// How long the blocks looked for are when `bytes` of the left side are cut into them.
fn block_for(bytes: u64) -> usize {
    let mut block = BLOCK;
    while block < PART && bytes / block as u64 > MOST_HELD {
        block *= 2;
    }
    block
}

/// Finds blocks that differ at their place and stand at another place on the other side. The
/// left side is cut into blocks of [`BLOCK`] bytes, or longer ones in very large files, which are looked for at every position of the
/// right side by a hash that moves along; each is then compared, and followed as far as it goes on.
pub fn moved(sources: [&Source; 2], diff: &BinaryDiff, progress: &Progress) -> Result<Moves> {
    let runs = diff.runs.first().zip(diff.runs.last());
    let bytes = runs.map_or(0, |(first, last)| {
        sources[0].len().min(last.end).saturating_sub(first.start)
    });
    moved_with(sources, diff, progress, block_for(bytes))
}

fn moved_with(
    sources: [&Source; 2],
    diff: &BinaryDiff,
    progress: &Progress,
    block: usize,
) -> Result<Moves> {
    let mut out = Moves::default();
    let Some(first) = diff.runs.first().map(|r| r.start) else {
        return Ok(out);
    };
    let last = diff.runs.last().map_or(0, |r| r.end);
    let [left, right] = sources;
    progress.begin(
        Phase::Comparing,
        (left.len().min(last) + right.len().min(last)).saturating_sub(2 * first),
    );
    // Blocks of the left side by their hash; `None` for a hash of more than one.
    let mut known: HashMap<u64, Option<u64>> = HashMap::new();
    // A bit for each hash that may be known, looked at before the table.
    let mut likely = vec![0u64; 1 << 16];
    let mut buf = vec![0; PART / block * block];
    let mut at = first / block as u64 * block as u64;
    while at < left.len().min(last) {
        cancel::check();
        let got = left.read_at(at, &mut buf)?;
        for (n, bytes) in buf[..got].chunks_exact(block).enumerate() {
            let place = at + (n * block) as u64;
            // Where nothing differs, nothing has moved away.
            let run = diff.run_at(place);
            if diff
                .runs
                .get(run)
                .is_none_or(|r| r.start >= place + block as u64)
            {
                continue;
            }
            let hash = roll_whole(bytes);
            likely[(hash >> 48) as usize] |= 1 << (hash >> 42 & 63);
            match known.entry(hash) {
                Entry::Vacant(free) => drop(free.insert(Some(place))),
                Entry::Occupied(mut held) => drop(held.insert(None)),
            }
        }
        progress.add(got as u64);
        at += got as u64;
        if got < buf.len() {
            break;
        }
    }
    let out_factor = (0..block - 1).fold(1u64, |f, _| f.wrapping_mul(FACTOR));
    let end = right.len().min(last);
    // `held` starts at position `base`, and the window looked at at `place` in it.
    let (mut held, mut base, mut place): (Vec<u8>, u64, usize) = (Vec::new(), first, 0);
    let mut hash = None;
    // Up to here the run of differences that the window is in was looked up.
    let mut near = 0;
    let mut go = None;
    while out.blocks.len() < MOST_MOVES {
        if let Some(to) = go.take() {
            if to < base + held.len() as u64 {
                place = (to - base) as usize;
            } else {
                progress.add(to - base - held.len() as u64);
                held.clear();
                (base, place) = (to, 0);
            }
            hash = None;
        }
        if place + block >= held.len() && base + (held.len() as u64) < right.len() {
            cancel::check();
            held.drain(..place);
            base += place as u64;
            place = 0;
            let from = held.len();
            held.resize(from + PART, 0);
            let got = right.read_at(base + from as u64, &mut held[from..])?;
            held.truncate(from + got);
            progress.add(got as u64);
        }
        let to = base + place as u64;
        if place + block > held.len() || to >= end {
            break;
        }
        if to >= near {
            // Where nothing differs, nothing has moved to.
            let Some(run) = diff.runs.get(diff.run_at(to)) else {
                break;
            };
            near = run.end;
            if run.start >= to + block as u64 {
                go = Some(run.start - block as u64 + 1);
                continue;
            }
        }
        let window = &held[place..place + block];
        let now = *hash.get_or_insert_with(|| roll_whole(window));
        let maybe = likely[(now >> 48) as usize] >> (now >> 42 & 63) & 1 == 1;
        match maybe.then(|| known.get(&now)).flatten() {
            Some(Some(from)) if *from == to => {
                go = Some(to + block as u64);
                continue;
            }
            Some(None) => {
                out.ambiguous += 1;
                go = Some(to + block as u64);
                continue;
            }
            Some(Some(from)) => {
                let at = [*from, to];
                let most = (left.len() - from).min(right.len() - to);
                let len = same_from(sources, at, most)?;
                if len >= block as u64 {
                    let back = back_from(sources, at, out.blocks.last())?;
                    out.blocks.push(Moved {
                        left: from - back..from + len,
                        right: to - back..to + len,
                    });
                    go = Some(to + len);
                    continue;
                }
            }
            None => {}
        }
        let Some(new) = held.get(place + block) else {
            break;
        };
        let old = u64::from(held[place]) + 1;
        hash = Some(
            now.wrapping_sub(old.wrapping_mul(out_factor))
                .wrapping_mul(FACTOR)
                .wrapping_add(u64::from(*new) + 1),
        );
        place += 1;
    }
    drop_repeated(&mut out);
    for source in sources {
        source.check_fresh()?;
    }
    Ok(out)
}

/// Leaves out blocks of the left side of which half or more is in another block too: which of
/// the places on the right they went to cannot be told.
fn drop_repeated(moves: &mut Moves) {
    let blocks = &moves.blocks;
    let mut order: Vec<usize> = (0..blocks.len()).collect();
    order.sort_by_key(|i| (blocks[*i].left.start, blocks[*i].left.end));
    let mut drop = vec![false; blocks.len()];
    for (n, i) in order.iter().enumerate() {
        for j in &order[n + 1..] {
            let (a, b) = (&blocks[*i].left, &blocks[*j].left);
            if b.start >= a.end || drop[*i] {
                break;
            }
            let shared = a.end.min(b.end) - b.start;
            for (at, range) in [(*i, a), (*j, b)] {
                drop[at] |= shared * 2 >= range.end - range.start;
            }
        }
    }
    moves.ambiguous += drop.iter().filter(|d| **d).count() as u64;
    let mut at = 0;
    moves.blocks.retain(|_| {
        at += 1;
        !drop[at - 1]
    });
}

fn roll_whole(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |hash, byte| {
        hash.wrapping_mul(FACTOR).wrapping_add(u64::from(*byte) + 1)
    })
}

/// How far two places are the same before them, up to a few blocks and not into the last one found.
fn back_from(sources: [&Source; 2], at: [u64; 2], last: Option<&Moved>) -> Result<u64> {
    let free = at[1] - last.map_or(0, |m| m.right.end);
    let most = at[0].min(free).min(4 * BLOCK as u64);
    let mut bufs = [Vec::new(), Vec::new()];
    read_both(sources, at.map(|at| at - most), &mut bufs, most as usize)?;
    let ends = bufs[0].iter().rev().zip(bufs[1].iter().rev());
    Ok(ends.take_while(|(a, b)| a == b).count() as u64)
}

/// Bytes to look for, of which some may be any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    bytes: Vec<Option<u8>>,
    /// The longest part without a gap, which is looked for first.
    solid: Range<usize>,
}

impl Pattern {
    /// Hexadecimal bytes with `??` for any byte, or else what [`parse_pattern`] reads.
    ///
    /// [`parse_pattern`]: crate::core::binary::parse_pattern
    pub fn parse(query: &str) -> Option<Pattern> {
        let digits: String = query
            .split_whitespace()
            .map(|w| w.strip_prefix("0x").or(w.strip_prefix("0X")).unwrap_or(w))
            .collect();
        let masked = digits.contains("??")
            && digits.is_ascii()
            && digits.len().is_multiple_of(2)
            && digits
                .as_bytes()
                .chunks(2)
                .all(|pair| pair == b"??" || pair.iter().all(u8::is_ascii_hexdigit));
        let bytes: Vec<Option<u8>> = if masked {
            let pairs = (0..digits.len()).step_by(2).map(|i| &digits[i..i + 2]);
            pairs.map(|p| u8::from_str_radix(p, 16).ok()).collect()
        } else {
            let bytes = crate::core::binary::parse_pattern(query)?;
            bytes.into_iter().map(Some).collect()
        };
        let mut solid = 0..0;
        let mut start = 0;
        for at in 0..=bytes.len() {
            if bytes.get(at).is_none_or(Option::is_none) {
                if at - start > solid.len() {
                    solid = start..at;
                }
                start = at + 1;
            }
        }
        // Of nothing but gaps, every place would be one.
        (!solid.is_empty()).then_some(Pattern { bytes, solid })
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    fn is_at(&self, bytes: &[u8]) -> bool {
        let pairs = self.bytes.iter().zip(bytes);
        bytes.len() >= self.bytes.len() && pairs.into_iter().all(|(p, b)| p.is_none_or(|p| p == *b))
    }

    /// The first place in `bytes`, or the last one.
    fn find(&self, bytes: &[u8], first: bool) -> Option<usize> {
        let needle: Vec<u8> = self.bytes[self.solid.clone()]
            .iter()
            .flatten()
            .copied()
            .collect();
        let check = |at: usize| {
            let start = at.checked_sub(self.solid.start)?;
            self.is_at(&bytes[start..]).then_some(start)
        };
        if first {
            let finder = memchr::memmem::Finder::new(&needle);
            let mut from = 0;
            loop {
                let at = from + finder.find(&bytes[from..])?;
                if let Some(found) = check(at) {
                    return Some(found);
                }
                // Not after it: the next one may overlap it.
                from = at + 1;
            }
        } else {
            let mut end = bytes.len();
            loop {
                let at = memchr::memmem::rfind(&bytes[..end], &needle)?;
                if let Some(found) = check(at) {
                    return Some(found);
                }
                end = at + needle.len() - 1;
            }
        }
    }
}

/// The next place of a pattern at or after `from`, or the last one that starts before it.
pub fn find(
    source: &Source,
    pattern: &Pattern,
    from: u64,
    forward: bool,
    progress: &Progress,
) -> Result<Option<u64>> {
    find_in_parts(source, pattern, from, forward, progress, PART)
}

fn find_in_parts(
    source: &Source,
    pattern: &Pattern,
    from: u64,
    forward: bool,
    progress: &Progress,
    part: usize,
) -> Result<Option<u64>> {
    let more = pattern.len() as u64 - 1;
    let from = from.min(source.len());
    progress.begin(
        Phase::Checking,
        if forward { source.len() - from } else { from },
    );
    let mut buf = Vec::new();
    // Starts in `starts`, which may go on for the length of the pattern behind it.
    let mut look = |starts: Range<u64>| -> Result<Option<u64>> {
        cancel::check();
        buf.resize((starts.end - starts.start + more) as usize, 0);
        let got = source.read_at(starts.start, &mut buf)?;
        progress.add(starts.end - starts.start);
        Ok(pattern
            .find(&buf[..got], forward)
            .map(|at| starts.start + at as u64))
    };
    let mut at = from;
    if forward {
        while at < source.len() {
            let end = source.len().min(at + part as u64);
            if let Some(found) = look(at..end)? {
                return Ok(Some(found));
            }
            at = end;
        }
    } else {
        while at > 0 {
            let start = at.saturating_sub(part as u64);
            if let Some(found) = look(start..at)? {
                return Ok(Some(found));
            }
            at = start;
        }
    }
    Ok(None)
}

/// Writes the bytes in `range` to `to`, and beside it, as `NAME.json`, where they are from.
pub fn export(source: &Source, range: Range<u64>, to: &Path, progress: &Progress) -> Result<()> {
    use sha2::{Digest, Sha256};
    let range = range.start..range.end.min(source.len());
    let note = {
        let mut name = to.file_name().context("no file name")?.to_owned();
        name.push(".json");
        to.with_file_name(name)
    };
    let inputs = [source.path().to_path_buf()];
    for path in [to, &note] {
        crate::core::analysis::check_output(path, &inputs)?;
    }
    progress.begin(Phase::Reading, source.len());
    let (mut whole, mut part) = (Sha256::new(), Sha256::new());
    crate::core::fsutil::write_atomic_stream(to, |out| {
        let mut buf = vec![0; PART];
        let mut at = 0;
        while at < source.len() {
            cancel::check();
            let got = source.read_at(at, &mut buf)?;
            whole.update(&buf[..got]);
            let here = |place: u64| (place.clamp(at, at + got as u64) - at) as usize;
            let bytes = &buf[here(range.start)..here(range.end)];
            part.update(bytes);
            out.write_all(bytes)?;
            at += got as u64;
            progress.add(got as u64);
        }
        source.check_fresh()
    })?;
    let hex = |hash: Sha256| crate::core::fsutil::hex(&hash.finalize());
    let told = serde_json::json!({
        "version": 1,
        "source": source.path().display().to_string(),
        "source_size": source.len(),
        "source_sha256": hex(whole),
        "offset": range.start,
        "length": range.end.saturating_sub(range.start),
        "sha256": hex(part),
    });
    crate::core::fsutil::write_atomic_with(&note, format!("{told:#}\n").as_bytes(), false)
}

#[cfg(test)]
#[path = "binary_tests.rs"]
mod tests;
