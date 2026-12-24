//! The lines of a large text file: walked from any line on, numbered by the positions of every
//! [`STEP`]th line, and read a screen at a time. Ends of lines are found in the bytes, in the
//! encoding of the file, so that no more than a line has to be decoded at once.
use super::cache;
use super::source::Source;
use crate::core::cancel;
use crate::core::text::{Eol, TextEncoding};
use anyhow::Result;
use std::ops::Range;

/// Lines between two of the positions kept.
const STEP: u64 = 256;
/// The longest line held whole. The content of a longer one is only read in parts.
pub const LONGEST: usize = 16 << 20;
/// Read at a time.
const PART: usize = 4 << 20;

/// How the end of a line is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Units {
    /// As one byte, that no other character has a part of.
    Bytes,
    Utf16Le,
    Utf16Be,
}

impl Units {
    fn of(encoding: TextEncoding) -> Units {
        match encoding {
            TextEncoding::Utf16Le => Units::Utf16Le,
            TextEncoding::Utf16Be => Units::Utf16Be,
            _ => Units::Bytes,
        }
    }

    fn width(self) -> usize {
        match self {
            Units::Bytes => 1,
            _ => 2,
        }
    }

    /// The first CR or LF in `bytes`, whose first byte is the first of a character.
    fn find_break(self, bytes: &[u8]) -> Option<(usize, bool)> {
        let mut from = 0;
        loop {
            let at = from + memchr::memchr2(b'\r', b'\n', &bytes[from..])?;
            let cr = bytes[at] == b'\r';
            match self {
                Units::Bytes => return Some((at, cr)),
                Units::Utf16Le if at % 2 == 0 && bytes.get(at + 1) == Some(&0) => {
                    return Some((at, cr))
                }
                Units::Utf16Be if at % 2 == 1 && bytes[at - 1] == 0 => return Some((at - 1, cr)),
                _ => from = at + 1,
            }
        }
    }

    fn is_lf(self, bytes: &[u8]) -> bool {
        match self {
            Units::Bytes => bytes.first() == Some(&b'\n'),
            Units::Utf16Le => bytes.starts_with(&[b'\n', 0]),
            Units::Utf16Be => bytes.starts_with(&[0, b'\n']),
        }
    }
}

/// A line where it stands in the file.
pub struct Line<'a> {
    /// Its content, without the end of the line.
    pub at: Range<u64>,
    pub eol: Option<Eol>,
    /// `None` for one longer than [`LONGEST`].
    pub bytes: Option<&'a [u8]>,
}

impl Line<'_> {
    /// The line as a whole, of which this is what was still held at its end, if it began at
    /// `start` already.
    fn from(mut self, start: Option<u64>) -> Self {
        if let Some(start) = start {
            self.at.start = start;
            self.bytes = None;
        }
        self
    }
}

/// The lines of a file from some position on, in order.
pub struct Walk<'a> {
    source: &'a Source,
    units: Units,
    buf: Vec<u8>,
    /// The position of the first byte of `buf`.
    base: u64,
    at: usize,
    part: usize,
    longest: usize,
}

impl<'a> Walk<'a> {
    fn new(source: &'a Source, units: Units, start: u64) -> Walk<'a> {
        Walk {
            source,
            units,
            buf: Vec::new(),
            base: start,
            at: 0,
            part: PART,
            longest: LONGEST,
        }
    }

    #[cfg(test)]
    fn in_parts_of(mut self, part: usize, longest: usize) -> Walk<'a> {
        (self.part, self.longest) = (part, longest);
        self
    }

    /// Where the next line starts.
    pub fn position(&self) -> u64 {
        self.base + self.at as u64
    }

    fn at_end(&self) -> bool {
        self.base + self.buf.len() as u64 >= self.source.len()
    }

    /// Reads one more part behind what is left of the last ones.
    fn fill(&mut self) -> Result<()> {
        cancel::check();
        self.buf.drain(..self.at);
        self.base += self.at as u64;
        self.at = 0;
        let held = self.buf.len();
        let from = self.base + held as u64;
        let left = self.source.len().saturating_sub(from);
        let part = usize::try_from(left).map_or(self.part, |left| left.min(self.part));
        self.buf.resize(held + part, 0);
        let got = self.source.read_at(from, &mut self.buf[held..])?;
        self.buf.truncate(held + got);
        Ok(())
    }

    /// The next line, or `None` after the last.
    pub fn next(&mut self) -> Result<Option<Line<'_>>> {
        let mut searched = 0;
        // Where a line began that is too long to be held.
        let mut long = None;
        loop {
            let found = self.units.find_break(&self.buf[self.at + searched..]);
            let width = self.units.width();
            if let Some((end, cr)) = found.map(|(end, cr)| (self.at + searched + end, cr)) {
                let after = end + width;
                // An LF may follow in the part not read yet.
                if cr && after + width > self.buf.len() && !self.at_end() {
                    searched = end - self.at;
                    self.fill()?;
                    continue;
                }
                let pair = cr && self.units.is_lf(&self.buf[after.min(self.buf.len())..]);
                let next = after + if pair { width } else { 0 };
                let eol = match (cr, pair) {
                    (true, true) => Eol::CrLf,
                    (true, false) => Eol::Cr,
                    (false, _) => Eol::Lf,
                };
                return Ok(Some(self.take(end, next, Some(eol)).from(long)));
            }
            if self.at_end() {
                let end = self.buf.len();
                if self.at == end && long.is_none() {
                    return Ok(None);
                }
                return Ok(Some(self.take(end, end, None).from(long)));
            }
            // The last bytes may be the first half of a character.
            searched = (self.buf.len() - self.at) / width * width;
            if searched > self.longest || long.is_some() {
                long.get_or_insert(self.position());
                self.at += searched;
                searched = 0;
            }
            self.fill()?;
        }
    }

    fn take(&mut self, end: usize, next: usize, eol: Option<Eol>) -> Line<'_> {
        let from = std::mem::replace(&mut self.at, next);
        Line {
            at: self.base + from as u64..self.base + end as u64,
            eol,
            bytes: Some(&self.buf[from..end]).filter(|bytes| bytes.len() <= self.longest),
        }
    }
}

/// Where the lines of a file are.
#[derive(Debug)]
pub struct Index {
    pub encoding: TextEncoding,
    pub bom: bool,
    pub lines: u64,
    /// Positions of the lines 0, [`STEP`], 2·[`STEP`] and so on.
    starts: Vec<u64>,
}

/// The encoding of a file and the length of its byte order mark. Without a mark, a file that is
/// valid UTF-8 as a whole is UTF-8; the encoding of any other is guessed from its first
/// [`GUESSED`] bytes, not counting what is plain ASCII before them.
pub fn encoding(source: &Source, forced: Option<TextEncoding>) -> Result<(TextEncoding, u64)> {
    let mut first = vec![0; part_of(source)];
    let got = source.read_at(0, &mut first)?;
    first.truncate(got);
    let (marked, mark) = match first.as_slice() {
        [0xef, 0xbb, 0xbf, ..] => (Some(TextEncoding::Utf8), 3),
        [0xff, 0xfe, ..] => (Some(TextEncoding::Utf16Le), 2),
        [0xfe, 0xff, ..] => (Some(TextEncoding::Utf16Be), 2),
        _ => (None, 0),
    };
    match (forced, marked) {
        (Some(forced), marked) => {
            return Ok((forced, if marked == Some(forced) { mark } else { 0 }))
        }
        (None, Some(marked)) => return Ok((marked, mark)),
        (None, None) => {}
    }
    if is_utf8(source)? {
        return Ok((TextEncoding::Utf8, 0));
    }
    let guessed = guess(source, first)?;
    Ok((
        TextEncoding::from_label(guessed.name()).unwrap_or(TextEncoding::Other(guessed)),
        0,
    ))
}

/// How much of a file tells its encoding.
const GUESSED: u64 = 64 << 20;

/// The likeliest encoding of a file that is not UTF-8; `buf` is as large as the parts it is read
/// in.
fn guess(source: &Source, mut buf: Vec<u8>) -> Result<&'static encoding_rs::Encoding> {
    let mut detector = chardetng::EncodingDetector::new();
    let (mut at, mut fed) = (0, 0);
    while at < source.len() && fed < GUESSED {
        cancel::check();
        let got = source.read_at(at, &mut buf)?;
        at += got as u64;
        let part = &buf[..got];
        if fed > 0 || !part.is_ascii() || at >= source.len() {
            detector.feed(part, at >= source.len());
            fed += got as u64;
        }
    }
    Ok(detector.guess(None, false))
}

/// The size of a part of the file, or of all of it.
fn part_of(source: &Source) -> usize {
    usize::try_from(source.len()).map_or(PART, |len| len.min(PART))
}

fn is_utf8(source: &Source) -> Result<bool> {
    // With room for a character that was cut in two.
    let mut buf = vec![0; part_of(source) + 4];
    let (mut at, mut kept) = (0, 0);
    loop {
        cancel::check();
        let got = source.read_at(at, &mut buf[kept..])?;
        at += got as u64;
        let bytes = &buf[..kept + got];
        let cut = match std::str::from_utf8(bytes) {
            Ok(_) => bytes.len(),
            // Cut off by the end of the part, as long as more follows.
            Err(e) if e.error_len().is_none() && at < source.len() => e.valid_up_to(),
            Err(_) => return Ok(false),
        };
        if at >= source.len() {
            return Ok(true);
        }
        kept = bytes.len() - cut;
        buf.copy_within(cut..cut + kept, 0);
    }
}

/// Reads a file in `encoding` from after its byte order mark on, a piece at a time.
pub fn decoder(encoding: TextEncoding) -> encoding_rs::Decoder {
    let encoding = match encoding {
        TextEncoding::Utf8 => encoding_rs::UTF_8,
        TextEncoding::Utf16Le => encoding_rs::UTF_16LE,
        TextEncoding::Utf16Be => encoding_rs::UTF_16BE,
        TextEncoding::Other(encoding) => encoding,
    };
    encoding.new_decoder_without_bom_handling()
}

impl Index {
    /// One without lines, to decode with.
    pub fn empty((encoding, mark): (TextEncoding, u64)) -> Index {
        Index {
            encoding,
            bom: mark > 0,
            lines: 0,
            starts: Vec::new(),
        }
    }

    /// Numbers the lines of a file, handing each to `each`.
    pub fn build(
        source: &Source,
        (encoding, mark): (TextEncoding, u64),
        mut each: impl FnMut(Line) -> Result<()>,
    ) -> Result<Index> {
        let mut walk = Walk::new(source, Units::of(encoding), mark);
        let (mut lines, mut starts) = (0, Vec::new());
        loop {
            let start = walk.position();
            let Some(line) = walk.next()? else { break };
            if lines % STEP == 0 {
                starts.push(start);
            }
            lines += 1;
            each(line)?;
        }
        Ok(Index {
            encoding,
            bom: mark > 0,
            lines,
            starts,
        })
    }

    /// The lines from number `line` on.
    pub fn walk<'a>(&self, source: &'a Source, line: u64) -> Result<Walk<'a>> {
        let step = (line / STEP).min(self.starts.len().saturating_sub(1) as u64);
        let start = self.starts.get(step as usize).copied();
        let mut walk = Walk::new(
            source,
            Units::of(self.encoding),
            start.unwrap_or(source.len()),
        );
        walk.part = 1 << 16;
        for _ in step * STEP..line {
            if walk.next()?.is_none() {
                break;
            }
        }
        walk.part = PART;
        Ok(walk)
    }

    /// The text of the lines in `range`, each cut after `most` bytes; whether it was cut is told
    /// beside it. For what is on the screen.
    pub fn read(
        &self,
        source: &Source,
        range: Range<u64>,
        most: usize,
    ) -> Result<Vec<(String, bool)>> {
        let mut out = Vec::new();
        let mut walk = self.walk(source, range.start)?;
        walk.part = 1 << 16;
        for _ in range {
            let Some(line) = walk.next()? else { break };
            let cut = line.at.end - line.at.start > most as u64;
            let bytes = match line.bytes {
                Some(bytes) => bytes[..bytes.len().min(most)].to_vec(),
                None => cache::read(source, line.at.start..line.at.start + most as u64)?,
            };
            out.push((self.decode(&bytes, cut), cut));
        }
        Ok(out)
    }

    pub fn decode(&self, bytes: &[u8], cut: bool) -> String {
        let bytes = match (self.encoding, std::str::from_utf8(bytes)) {
            (TextEncoding::Utf8, Ok(text)) => return text.to_owned(),
            // A character cut in two is no character.
            (TextEncoding::Utf8, Err(e)) if cut && e.error_len().is_none() => {
                &bytes[..e.valid_up_to()]
            }
            _ => bytes,
        };
        let encoding = match self.encoding {
            TextEncoding::Utf8 => return String::from_utf8_lossy(bytes).into_owned(),
            TextEncoding::Utf16Le => encoding_rs::UTF_16LE,
            TextEncoding::Utf16Be => encoding_rs::UTF_16BE,
            TextEncoding::Other(encoding) => encoding,
        };
        encoding.decode_without_bom_handling(bytes).0.into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text;

    fn walked(bytes: &[u8], encoding: TextEncoding, mark: u64, part: usize) -> Vec<(String, bool)> {
        let source = Source::memory(bytes);
        let mut walk = Walk::new(&source, Units::of(encoding), mark).in_parts_of(part, 9);
        let index = Index::empty((encoding, 0));
        let mut out = Vec::new();
        while let Some(line) = walk.next().unwrap() {
            let at = line.at.start as usize..line.at.end as usize;
            assert_eq!(line.bytes.is_none(), at.len() > 9, "{at:?}");
            if let Some(held) = line.bytes {
                assert_eq!(held, &bytes[at.clone()]);
            }
            out.push((index.decode(&bytes[at], false), line.eol.is_some()));
        }
        out
    }

    #[test]
    fn lines_are_those_of_the_normal_loader_wherever_parts_end() {
        let texts = [
            "",
            "\n",
            "\r",
            "\r\n",
            "a\r\n\r\n\rb\n",
            "a\rb\r\nc",
            "no end",
            "a much longer line than nine bytes\r\nand another one of them\nx",
            "繁體中文\r\nemoji 🦀🦀🦀\n\u{0a0d}\u{0d0a}ਊ\rend",
        ];
        for text in texts {
            let doc = text::doc_from_bytes(None, text.as_bytes(), None);
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let le: Vec<u8> = utf16.iter().flat_map(|u| u.to_le_bytes()).collect();
            let be: Vec<u8> = utf16.iter().flat_map(|u| u.to_be_bytes()).collect();
            for part in [2, 4, 6, 8, 64] {
                for (bytes, encoding) in [
                    (text.as_bytes(), TextEncoding::Utf8),
                    (&le, TextEncoding::Utf16Le),
                    (&be, TextEncoding::Utf16Be),
                ] {
                    let got = walked(bytes, encoding, 0, part);
                    let lines: Vec<&String> = got.iter().map(|(line, _)| line).collect();
                    assert_eq!(
                        lines,
                        doc.lines.iter().collect::<Vec<_>>(),
                        "{part} {encoding:?}"
                    );
                    let ends = got.last().is_none_or(|(_, ended)| *ended);
                    assert_eq!(ends, doc.final_newline, "{text:?}");
                }
            }
        }
    }

    /// However many lines too long to hold follow each other, and however long one is.
    #[test]
    fn many_long_lines_in_a_row_are_walked() {
        let text = "0123456789abcdef\n".repeat(100_000);
        let lines = walked(text.as_bytes(), TextEncoding::Utf8, 0, 16);
        assert_eq!(lines.len(), 100_000);
        assert!(lines
            .iter()
            .all(|line| *line == ("0123456789abcdef".into(), true)));
        let one = "x".repeat(1 << 20);
        assert_eq!(
            walked(one.as_bytes(), TextEncoding::Utf8, 0, 16),
            [(one.clone(), false)]
        );
    }

    #[test]
    fn any_line_is_found_from_the_nearest_position_kept() {
        let text: String = (0..2000).map(|i| format!("line {i}\r\n")).collect();
        let source = Source::memory(text.as_bytes());
        let found = encoding(&source, None).unwrap();
        let index = Index::build(&source, found, |_| Ok(())).unwrap();
        assert_eq!((index.lines, index.starts.len()), (2000, 8));
        for at in [0, 1, 255, 256, 257, 1999] {
            let lines = index.read(&source, at..at + 2, 100).unwrap();
            assert_eq!(lines[0], (format!("line {at}"), false));
            assert_eq!(lines.len() as u64, 2.min(2000 - at));
        }
        assert!(index.read(&source, 2000..2010, 100).unwrap().is_empty());
        assert_eq!(
            index.read(&source, 7..8, 4).unwrap(),
            [("line".into(), true)]
        );
        let none = Source::memory("");
        let index = Index::build(&none, (TextEncoding::Utf8, 0), |_| Ok(())).unwrap();
        assert!(index.read(&none, 0..5, 10).unwrap().is_empty());
    }

    #[test]
    fn encodings_are_told_from_the_whole_file() {
        let of = |bytes: &[u8]| encoding(&Source::memory(bytes), None).unwrap();
        assert_eq!(of(b"plain"), (TextEncoding::Utf8, 0));
        assert_eq!(of("\u{feff}marked".as_bytes()), (TextEncoding::Utf8, 3));
        assert_eq!(of(&[0xff, 0xfe, b'a', 0]), (TextEncoding::Utf16Le, 2));
        assert_eq!(of(&[0xfe, 0xff, 0, b'a']), (TextEncoding::Utf16Be, 2));
        // A character across the end of a part, and a byte that is none far behind it.
        let mut bytes = vec![b'a'; PART - 1];
        bytes.extend("é and more".as_bytes());
        assert_eq!(of(&bytes), (TextEncoding::Utf8, 0));
        bytes.push(0xe9);
        assert_ne!(of(&bytes).0, TextEncoding::Utf8);
        // The first character that tells anything is far behind the start.
        let mut bytes = vec![b'a'; PART + 5];
        let (words, ..) = encoding_rs::BIG5.encode("繁體中文的文件，比較兩個很大的檔案。");
        for _ in 0..20 {
            bytes.push(b'\n');
            bytes.extend_from_slice(&words);
        }
        let whole = text::decode(&bytes, None).1;
        assert_eq!(whole, TextEncoding::from_label("big5").unwrap());
        assert_eq!(of(&bytes), (whole, 0));
        let source = Source::memory(&b"\xe9t\xe9"[..]);
        let forced = TextEncoding::from_label("windows-1252");
        let index = Index::build(&source, encoding(&source, forced).unwrap(), |_| Ok(()));
        assert_eq!(index.unwrap().read(&source, 0..1, 9).unwrap()[0].0, "été");
    }
}
