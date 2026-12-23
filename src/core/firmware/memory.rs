//! What a firmware image puts in memory, whatever file it comes from: bytes at absolute
//! addresses, with the gaps between them kept apart from bytes that are `0x00` or `0xFF`.

use anyhow::{bail, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// The most bytes one image holds. A larger raw binary is left to the binary compare.
pub const MAX_IMAGE: u64 = 256 << 20;
/// The most records one image is built from.
const MAX_RECORDS: usize = 32_000_000;
/// Address ranges listed at most in a report; the totals count all of them.
pub const MAX_RANGES: usize = 10_000;
/// Overlaps listed at most for one image.
const MAX_OVERLAPS: usize = 100;
/// Bytes shown at the start of a range.
const PREVIEW: usize = 16;

/// Bytes at consecutive addresses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub address: u64,
    pub bytes: Vec<u8>,
}

impl Segment {
    /// The address after the last byte. Building an image checks that it fits 64 bits.
    pub fn end(&self) -> u64 {
        self.address + self.bytes.len() as u64
    }
}

/// Two records of one file that write to the same addresses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Overlap {
    #[serde(serialize_with = "super::hex_address")]
    pub address: u64,
    pub length: u64,
    /// The line of the later record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The records give those addresses different bytes, so the image has two readings.
    pub conflicting: bool,
}

/// The bytes a file puts in memory: segments in address order that neither touch nor overlap.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryImage {
    segments: Vec<Segment>,
    /// The line each record starts at, in address order, for finding a byte in the file.
    lines: Vec<(u64, u32)>,
    pub overlaps: Vec<Overlap>,
}

/// A record as read: where it goes, and which bytes of the builder's data it is.
struct Piece {
    address: u64,
    start: usize,
    len: usize,
    line: Option<u32>,
}

/// Collects the records of a file in the order they are written, which need not be the order
/// of their addresses.
#[derive(Default)]
pub struct Builder {
    data: Vec<u8>,
    pieces: Vec<Piece>,
}

impl Builder {
    pub fn add(&mut self, address: u64, bytes: &[u8], line: Option<u32>) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if address.checked_add(bytes.len() as u64).is_none() {
            bail!("data at 0x{address:X} runs past the end of the 64-bit address space");
        }
        if (self.data.len() + bytes.len()) as u64 > MAX_IMAGE {
            bail!(
                "the image holds more than {} MiB; use the binary compare",
                MAX_IMAGE >> 20
            );
        }
        if self.pieces.len() == MAX_RECORDS {
            bail!("the file has more than {MAX_RECORDS} records");
        }
        // A record that goes on where the last one ended is the usual case.
        let start = self.data.len();
        self.data.extend_from_slice(bytes);
        self.pieces.push(Piece {
            address,
            start,
            len: bytes.len(),
            line,
        });
        Ok(())
    }

    /// The image of what was added, in address order and joined where records touch. Where some
    /// overlap, the one written first in the file is kept and what the others lose is reported.
    pub fn finish(self) -> MemoryImage {
        let end_of = |i: usize| self.pieces[i].address + self.pieces[i].len as u64;
        let mut starts: Vec<usize> = (0..self.pieces.len()).collect();
        starts.sort_by_key(|&i| self.pieces[i].address);
        let mut starts = starts.into_iter().peekable();
        let mut image = MemoryImage::default();
        let mut lost = Lost::default();
        // The records that hold the address reached, by their place in the file, and which of
        // them the bytes before it are from.
        let mut active: BTreeSet<usize> = BTreeSet::new();
        let mut kept = None;
        let (mut at, mut steps) = (0, 0);
        loop {
            super::super::cancel::check_every(steps, 1 << 14);
            steps += 1;
            if active.is_empty() {
                let Some(&next) = starts.peek() else { break };
                at = self.pieces[next].address;
                kept = None;
            }
            while let Some(next) = starts.next_if(|&i| self.pieces[i].address == at) {
                active.insert(next);
            }
            // As far as the same records go on.
            let ends = active.iter().map(|&i| end_of(i));
            let next = starts.peek().map(|&i| self.pieces[i].address);
            let Some(end) = ends.chain(next).min() else {
                break;
            };
            let bytes = |i: usize| {
                let piece = &self.pieces[i];
                let from = piece.start + (at - piece.address) as usize;
                &self.data[from..from + (end - at) as usize]
            };
            let Some(&first) = active.first() else { break };
            if kept != Some(first) {
                let line = self.pieces[first].line;
                image.lines.extend(line.map(|line| (at, line)));
                kept = Some(first);
            }
            match image.segments.last_mut().filter(|s| s.end() == at) {
                Some(last) => last.bytes.extend_from_slice(bytes(first)),
                None => image.segments.push(Segment {
                    address: at,
                    bytes: bytes(first).to_vec(),
                }),
            }
            for &other in active.iter().skip(1) {
                let conflicting = bytes(other) != bytes(first);
                lost.add(other, at..end, self.pieces[other].line, conflicting);
            }
            active.retain(|&i| end_of(i) > end);
            lost.close(|i| active.contains(&i));
            at = end;
        }
        image.overlaps = lost.finish();
        image
    }
}

/// What records lose to ones before them in the file.
#[derive(Default)]
struct Lost {
    /// What may still go on, by record.
    open: BTreeMap<usize, Overlap>,
    harmless: Vec<Overlap>,
    conflicts: Vec<Overlap>,
}

impl Lost {
    fn add(&mut self, record: usize, at: Range<u64>, line: Option<u32>, conflicting: bool) {
        if let Some(open) = self.open.get_mut(&record) {
            if open.address + open.length == at.start {
                open.length += at.end - at.start;
                open.conflicting |= conflicting;
                return;
            }
        }
        let new = Overlap {
            address: at.start,
            length: at.end - at.start,
            line,
            conflicting,
        };
        let done = self.open.insert(record, new);
        done.into_iter().for_each(|done| self.list(done));
    }

    fn list(&mut self, overlap: Overlap) {
        let list = match overlap.conflicting {
            true => &mut self.conflicts,
            false => &mut self.harmless,
        };
        if list.len() < MAX_OVERLAPS {
            list.push(overlap);
        }
    }

    /// Lists what is lost of the records that have ended.
    fn close(&mut self, goes_on: impl Fn(usize) -> bool) {
        let ended: Vec<usize> = self.open.keys().copied().filter(|&i| !goes_on(i)).collect();
        for record in ended {
            let done = self.open.remove(&record);
            done.into_iter().for_each(|done| self.list(done));
        }
    }

    /// All of it by address. Conflicts are what matters: they are listed before harmless repeats
    /// when there are too many.
    fn finish(mut self) -> Vec<Overlap> {
        self.close(|_| false);
        let mut out = self.conflicts;
        out.extend(self.harmless);
        out.truncate(MAX_OVERLAPS);
        out.sort_by_key(|o| o.address);
        out
    }
}

impl MemoryImage {
    #[cfg(test)]
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// Bytes that have an address, gaps not counted.
    pub fn len(&self) -> u64 {
        self.segments.iter().map(|s| s.bytes.len() as u64).sum()
    }

    /// Whether two records gave one address different bytes.
    pub fn ambiguous(&self) -> bool {
        self.overlaps.iter().any(|o| o.conflicting)
    }

    /// The line of the record that holds `address`.
    pub fn line_of(&self, address: u64) -> Option<u32> {
        let after = self.lines.partition_point(|&(start, _)| start <= address);
        self.lines[..after].last().map(|&(_, line)| line)
    }

    /// The bytes from `address` on, up to the end of the segment that holds it.
    fn from(&self, address: u64) -> &[u8] {
        let after = self.segments.partition_point(|s| s.address <= address);
        let Some(segment) = after.checked_sub(1).map(|i| &self.segments[i]) else {
            return &[];
        };
        usize::try_from(address - segment.address)
            .ok()
            .and_then(|at| segment.bytes.get(at..))
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RangeKind {
    /// Only the second image has bytes there.
    Added,
    /// Only the first image has bytes there.
    Removed,
    /// Both have bytes there, and every one of them differs.
    Modified,
}

impl RangeKind {
    /// Its name in the JSON report.
    pub fn word(self) -> &'static str {
        match self {
            RangeKind::Added => "added",
            RangeKind::Removed => "removed",
            RangeKind::Modified => "modified",
        }
    }
}

/// Consecutive addresses that differ in one way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RangeChange {
    pub kind: RangeKind,
    #[serde(serialize_with = "super::hex_address")]
    pub address: u64,
    pub length: u64,
    /// The first bytes on each side, in hexadecimal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// The line of the record holding the first byte, on each side of a text format.
    pub lines: [Option<u32>; 2],
}

/// How images are compared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Options {
    /// The value of erased memory, such as `0xFF`: where only one image has bytes, those of
    /// this value count as no bytes. Off unless asked for, since a gap and a written `0xFF`
    /// are different files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub erased: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct MemoryDiff {
    /// In address order, at most [`MAX_RANGES`].
    pub ranges: Vec<RangeChange>,
    /// Ranges not listed for want of room.
    #[serde(skip_serializing_if = "super::is_zero")]
    pub ranges_omitted: usize,
    pub same_bytes: u64,
    pub modified_bytes: u64,
    pub added_bytes: u64,
    pub removed_bytes: u64,
    /// Bytes only one image has that count as erased memory.
    #[serde(skip_serializing_if = "super::is_zero_u64")]
    pub erased_bytes: u64,
}

impl MemoryDiff {
    pub fn identical(&self) -> bool {
        self.modified_bytes == 0 && self.added_bytes == 0 && self.removed_bytes == 0
    }
}

fn preview(bytes: &[u8]) -> String {
    let mut out: String = bytes
        .iter()
        .take(PREVIEW)
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ");
    if bytes.len() > PREVIEW {
        out.push('…');
    }
    out
}

/// Joins ranges as they are found, in address order.
struct Ranges<'a> {
    images: [&'a MemoryImage; 2],
    open: Option<(RangeKind, u64, u64)>,
    out: MemoryDiff,
}

impl Ranges<'_> {
    fn push(&mut self, kind: RangeKind, address: u64, length: u64) {
        let total = match kind {
            RangeKind::Added => &mut self.out.added_bytes,
            RangeKind::Removed => &mut self.out.removed_bytes,
            RangeKind::Modified => &mut self.out.modified_bytes,
        };
        *total += length;
        match &mut self.open {
            Some((k, start, len)) if *k == kind && *start + *len == address => *len += length,
            _ => {
                self.close();
                self.open = Some((kind, address, length));
            }
        }
    }

    fn close(&mut self) {
        let Some((kind, address, length)) = self.open.take() else {
            return;
        };
        if self.out.ranges.len() == MAX_RANGES {
            self.out.ranges_omitted += 1;
            return;
        }
        let shown = |side: usize| {
            let bytes = self.images[side].from(address);
            let take = usize::try_from(length)
                .unwrap_or(usize::MAX)
                .min(bytes.len());
            preview(&bytes[..take])
        };
        let on = |side: usize, absent: RangeKind| (kind != absent).then(|| shown(side));
        let line = |side: usize, absent: RangeKind| {
            (kind != absent)
                .then(|| self.images[side].line_of(address))
                .flatten()
        };
        self.out.ranges.push(RangeChange {
            kind,
            address,
            length,
            before: on(0, RangeKind::Added),
            after: on(1, RangeKind::Removed),
            lines: [line(0, RangeKind::Added), line(1, RangeKind::Removed)],
        });
    }
}

/// Compares two images address by address. How their files split the bytes into records, and in
/// what order they write them, does not count.
pub fn compare(a: &MemoryImage, b: &MemoryImage, options: Options) -> MemoryDiff {
    let mut found = Ranges {
        images: [a, b],
        open: None,
        out: MemoryDiff::default(),
    };
    let (mut i, mut j) = (0, 0);
    // How far both images were compared.
    let mut at = 0u64;
    loop {
        super::super::cancel::check();
        while a.segments.get(i).is_some_and(|s| s.end() <= at) {
            i += 1;
        }
        while b.segments.get(j).is_some_and(|s| s.end() <= at) {
            j += 1;
        }
        let (x, y) = (a.segments.get(i), b.segments.get(j));
        // The next address either image has a byte at.
        let starts = [x, y].map(|s| s.map(|s| s.address.max(at)));
        let Some(from) = starts.iter().flatten().min().copied() else {
            break;
        };
        let has = starts.map(|s| s == Some(from));
        // Up to where neither image starts or ends.
        let to = [x, y]
            .into_iter()
            .flatten()
            .map(|s| if s.address > from { s.address } else { s.end() })
            .min()
            .expect("an image has a segment here");
        let slice = |s: Option<&Segment>| -> Vec<u8> {
            let s = s.expect("the image has a byte here");
            let start = (from - s.address) as usize;
            s.bytes[start..start + (to - from) as usize].to_vec()
        };
        match has {
            [true, true] => {
                let (x, y) = (x.expect("checked"), y.expect("checked"));
                let len = (to - from) as usize;
                let (p, q) = ((from - x.address) as usize, (from - y.address) as usize);
                let (p, q) = (&x.bytes[p..p + len], &y.bytes[q..q + len]);
                both(&mut found, from, p, q);
            }
            [first, _] => {
                let kind = if first {
                    RangeKind::Removed
                } else {
                    RangeKind::Added
                };
                match options.erased {
                    None => found.push(kind, from, to - from),
                    Some(erased) => {
                        let bytes = slice(if first { x } else { y });
                        let mut at = from;
                        for run in bytes.chunk_by(|p, q| (*p == erased) == (*q == erased)) {
                            if run[0] == erased {
                                found.out.erased_bytes += run.len() as u64;
                            } else {
                                found.push(kind, at, run.len() as u64);
                            }
                            at += run.len() as u64;
                        }
                    }
                }
            }
        }
        at = to;
    }
    found.close();
    found.out
}

/// Compares bytes both images have, from address `from` on.
fn both(found: &mut Ranges, from: u64, a: &[u8], b: &[u8]) {
    const CHUNK: usize = 4096;
    for (n, (p, q)) in a.chunks(CHUNK).zip(b.chunks(CHUNK)).enumerate() {
        if p == q {
            found.out.same_bytes += p.len() as u64;
            continue;
        }
        let start = from + (n * CHUNK) as u64;
        let mut k = 0;
        while k < p.len() {
            let differs = p[k] != q[k];
            let len = p[k..]
                .iter()
                .zip(&q[k..])
                .take_while(|(x, y)| (x != y) == differs)
                .count();
            if differs {
                found.push(RangeKind::Modified, start + k as u64, len as u64);
            } else {
                found.out.same_bytes += len as u64;
            }
            k += len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(parts: &[(u64, &[u8])]) -> MemoryImage {
        let mut b = Builder::default();
        for (n, (address, bytes)) in parts.iter().enumerate() {
            b.add(*address, bytes, Some(n as u32 + 1)).unwrap();
        }
        b.finish()
    }

    #[test]
    fn record_boundaries_and_order_do_not_count() {
        let whole = image(&[(0x100, &[1, 2, 3, 4, 5, 6])]);
        let split = image(&[(0x104, &[5, 6]), (0x100, &[1]), (0x101, &[2, 3, 4])]);
        assert_eq!(whole.segments(), split.segments());
        assert!(compare(&whole, &split, Options::default()).identical());
        assert_eq!(split.line_of(0x105), Some(1));
        assert_eq!(split.line_of(0x100), Some(2));
        assert_eq!(split.line_of(0xff), None);
    }

    #[test]
    fn a_gap_is_not_erased_memory_unless_asked() {
        let hole = image(&[(0, &[1, 2]), (6, &[7])]);
        let filled = image(&[(0, &[1, 2, 0xff, 0xff, 9, 0xff, 7])]);
        let strict = compare(&hole, &filled, Options::default());
        assert_eq!(strict.added_bytes, 4);
        assert_eq!(strict.ranges.len(), 1);
        assert_eq!((strict.ranges[0].address, strict.ranges[0].length), (2, 4));
        let erased = compare(&hole, &filled, Options { erased: Some(0xff) });
        assert_eq!((erased.added_bytes, erased.erased_bytes), (1, 3));
        assert_eq!((erased.ranges[0].address, erased.ranges[0].length), (4, 1));
        // Zero is not the erased value here, so a hole beside zeros still differs.
        let zeros = image(&[(0, &[1, 2, 0, 0, 0, 0, 7])]);
        assert!(!compare(&hole, &zeros, Options { erased: Some(0xff) }).identical());
        // Bytes both images have are compared as they are, erased value or not.
        let a = image(&[(0, &[0xff])]);
        let b = image(&[(0, &[0])]);
        assert_eq!(
            compare(&a, &b, Options { erased: Some(0xff) }).modified_bytes,
            1
        );
    }

    #[test]
    fn overlapping_records_are_told_from_conflicting_ones() {
        let same = image(&[(0x10, &[1, 2, 3]), (0x11, &[2, 3, 4])]);
        assert_eq!(same.len(), 4);
        assert!(!same.ambiguous());
        assert_eq!(same.overlaps[0].length, 2);
        let conflict = image(&[(0x10, &[1, 2, 3]), (0x12, &[9])]);
        assert!(conflict.ambiguous());
        assert_eq!(conflict.overlaps[0].address, 0x12);
        assert_eq!(conflict.overlaps[0].line, Some(2));
        // The record written first is the one kept.
        assert_eq!(conflict.segments()[0].bytes, [1, 2, 3]);
        // A record inside an earlier one does not cut it short.
        let inside = image(&[(0, &[1, 2, 3, 4]), (1, &[2])]);
        assert_eq!(inside.segments()[0].bytes, [1, 2, 3, 4]);
    }

    /// Whatever the order and lengths of records that overlap, the first in the file is kept.
    #[test]
    fn of_overlapping_records_the_first_in_the_file_is_kept() {
        let conflict = image(&[(0x12, &[9, 9]), (0x10, &[1, 2, 3])]);
        assert_eq!(conflict.segments()[0].bytes, [1, 2, 9, 9]);
        let told = &conflict.overlaps[0];
        assert_eq!((told.address, told.length, told.line), (0x12, 1, Some(2)));
        assert_eq!(
            [0x11, 0x12].map(|at| conflict.line_of(at)),
            [Some(2), Some(1)]
        );

        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..3000 {
            let parts: Vec<(u64, Vec<u8>)> = (0..next(7))
                .map(|_| (next(20), (0..next(9)).map(|_| next(2) as u8).collect()))
                .collect();
            let mut first: BTreeMap<u64, (u8, u32)> = BTreeMap::new();
            let mut lost: BTreeMap<u32, (u64, bool)> = BTreeMap::new();
            for (n, (address, bytes)) in parts.iter().enumerate() {
                let line = n as u32 + 1;
                for (at, &byte) in (*address..).zip(bytes) {
                    let kept = first.entry(at).or_insert((byte, line));
                    if kept.1 != line {
                        let told = lost.entry(line).or_default();
                        *told = (told.0 + 1, told.1 || kept.0 != byte);
                    }
                }
            }
            let parts: Vec<_> = parts.iter().map(|(at, bytes)| (*at, &bytes[..])).collect();
            let got = image(&parts);
            let bytes = got
                .segments()
                .iter()
                .flat_map(|s| (s.address..).zip(&s.bytes));
            let bytes: Vec<_> = bytes
                .map(|(at, &b)| (at, b, got.line_of(at).unwrap()))
                .collect();
            let wanted = first.iter().map(|(&at, &(byte, line))| (at, byte, line));
            assert_eq!(bytes, wanted.collect::<Vec<_>>(), "{parts:?}");
            assert!(got.segments().windows(2).all(|s| s[0].end() < s[1].address));
            let mut told: BTreeMap<u32, (u64, bool)> = BTreeMap::new();
            for o in &got.overlaps {
                let sum = told.entry(o.line.unwrap()).or_default();
                *sum = (sum.0 + o.length, sum.1 || o.conflicting);
            }
            assert_eq!(told, lost, "{parts:?}");
        }
    }

    #[test]
    fn addresses_up_to_the_end_of_memory_are_compared() {
        let top = u64::MAX - 1;
        let a = image(&[(top, &[1])]);
        let b = image(&[(top, &[2])]);
        let d = compare(&a, &b, Options::default());
        assert_eq!((d.ranges[0].address, d.modified_bytes), (top, 1));
        assert!(Builder::default().add(u64::MAX, &[1, 2], None).is_err());
        assert!(Builder::default().add(u64::MAX, &[1], None).is_err());
    }

    /// Compares every pair of small random images with a byte-by-byte reading of them.
    #[test]
    fn random_images_agree_with_a_map_of_bytes() {
        use std::collections::BTreeMap;
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..2000 {
            let mut maps = [BTreeMap::new(), BTreeMap::new()];
            let mut images = Vec::new();
            for map in &mut maps {
                let mut b = Builder::default();
                for _ in 0..next(6) {
                    let at = next(40);
                    let bytes: Vec<u8> = (0..next(9))
                        .map(|_| [0u8, 0xff, 1][next(3) as usize])
                        .collect();
                    // Only what no earlier record wrote, so both readings agree.
                    for (k, &v) in bytes.iter().enumerate() {
                        let address = at + k as u64;
                        if let std::collections::btree_map::Entry::Vacant(e) = map.entry(address) {
                            e.insert(v);
                            b.add(address, &[v], None).unwrap();
                        }
                    }
                }
                images.push(b.finish());
            }
            let erased = (next(2) == 0).then_some(0xff);
            let got = compare(&images[0], &images[1], Options { erased });
            let mut want = MemoryDiff::default();
            for address in 0..60u64 {
                match (maps[0].get(&address), maps[1].get(&address)) {
                    (Some(x), Some(y)) if x == y => want.same_bytes += 1,
                    (Some(_), Some(_)) => want.modified_bytes += 1,
                    (Some(x), None) | (None, Some(x)) if Some(*x) == erased => {
                        want.erased_bytes += 1
                    }
                    (Some(_), None) => want.removed_bytes += 1,
                    (None, Some(_)) => want.added_bytes += 1,
                    (None, None) => {}
                }
            }
            let listed: u64 = got.ranges.iter().map(|r| r.length).sum();
            assert_eq!(
                listed,
                got.modified_bytes + got.added_bytes + got.removed_bytes
            );
            assert!(got
                .ranges
                .windows(2)
                .all(|w| w[0].address + w[0].length <= w[1].address));
            want.ranges = got.ranges.clone();
            assert_eq!(got, want);
        }
    }
}
