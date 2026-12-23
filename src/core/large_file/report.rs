//! What a comparison of large files leaves behind: a summary with the places of the differences,
//! and a patch, written line by line as the files are read again.
use super::binary::{BinaryDiff, Moves};
use super::lines::{Line, Walk};
use super::source::Source;
use super::text::{Format, Skipped, TextDiff};
use crate::core::analysis;
use crate::core::cancel;
use crate::core::html_page::Page;
use crate::core::text::{extension, TextEncoding};
use anyhow::{bail, ensure, Result};
use serde::Serialize;
use std::io::Write;
use std::ops::Range;
use std::path::Path;

/// Differences listed; more are counted.
const LISTED: usize = 10_000;

#[derive(Debug, Serialize)]
struct File {
    path: String,
    bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    lines: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    encoding: Option<String>,
}

/// The first and the last one, both counted from 1 for lines and from 0 for bytes; `None` for
/// nothing on that side.
type Span = Option<[u64; 2]>;

#[derive(Debug, Serialize)]
struct Difference {
    left: Span,
    right: Span,
}

#[derive(Debug, Serialize)]
pub struct Report {
    version: u32,
    kind: &'static str,
    outcome: &'static str,
    files: [File; 2],
    /// Counted without those of ignored lines.
    differences: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    differing_bytes: Option<u64>,
    /// Each difference is listed on its own.
    exact: bool,
    listed: Vec<Difference>,
    omitted: usize,
    /// Blocks that stand at another place on the other side.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    moved: Vec<Difference>,
    /// What else differs, and what the comparison does not say.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
}

fn lines(range: &Range<u64>) -> Span {
    (!range.is_empty()).then(|| [range.start + 1, range.end])
}

fn bytes(range: &Range<u64>, len: u64) -> Span {
    let end = range.end.min(len);
    (range.start < end).then(|| [range.start, end - 1])
}

impl Skipped {
    pub fn name(self) -> &'static str {
        match self {
            Skipped::Comments => "ignoring comments",
            Skipped::NumericTolerance => "the numeric tolerance",
            Skipped::BlockFilters => "filters of blocks",
            Skipped::MovedLines => "finding moved lines",
            Skipped::Prettify => "comparing formatted text",
        }
    }
}

impl Report {
    pub fn text(sources: [&Source; 2], diff: &TextDiff) -> Report {
        let mut notes = Vec::new();
        for format in &diff.formats {
            notes.push(match format {
                Format::Encoding => "The files have different encodings or byte order marks".into(),
                Format::EndOfLines => "The ends of the lines are different".into(),
            });
        }
        for skipped in &diff.skipped {
            notes.push(format!("Not done for large files: {}", skipped.name()));
        }
        if diff.long_lines > 0 {
            notes.push(format!(
                "{} lines are too long for the compare options and are compared byte by byte",
                diff.long_lines
            ));
        }
        if !diff.exact {
            notes.push(
                "The files differ too much to look for the fewest changes: some lines listed as different may have their like nearby"
                    .into(),
            );
        }
        let counted: Vec<_> = diff.hunks.iter().filter(|h| !h.ignored).collect();
        let listed = counted.iter().take(LISTED).map(|h| Difference {
            left: lines(&h.left),
            right: lines(&h.right),
        });
        let file = |side: usize| File {
            path: sources[side].path().display().to_string(),
            bytes: sources[side].len(),
            lines: Some(diff.index[side].lines),
            encoding: Some(diff.index[side].encoding.name()),
        };
        Report {
            version: 1,
            kind: "text",
            outcome: outcome(diff.identical()),
            files: [file(0), file(1)],
            differences: counted.len(),
            differing_bytes: None,
            exact: diff.exact,
            listed: listed.collect(),
            omitted: counted.len().saturating_sub(LISTED),
            moved: Vec::new(),
            notes,
        }
    }

    pub fn binary(sources: [&Source; 2], diff: &BinaryDiff, moves: Option<&Moves>) -> Report {
        let mut notes = Vec::new();
        if !diff.exact {
            notes.push("There are too many differences to list each: some are joined with equal bytes between them".into());
        }
        if let Some(n) = moves.map(|m| m.ambiguous).filter(|n| *n > 0) {
            notes.push(format!(
                "{n} blocks are at more than one place and are not listed as moved"
            ));
        }
        let both = |left: &Range<u64>, right: &Range<u64>| Difference {
            left: bytes(left, sources[0].len()),
            right: bytes(right, sources[1].len()),
        };
        let moved = moves.map_or(&[][..], |m| &m.blocks).iter().take(LISTED);
        let file = |side: usize| File {
            path: sources[side].path().display().to_string(),
            bytes: sources[side].len(),
            lines: None,
            encoding: None,
        };
        Report {
            version: 1,
            kind: "binary",
            outcome: outcome(diff.identical()),
            files: [file(0), file(1)],
            differences: diff.runs.len(),
            differing_bytes: Some(diff.differing),
            exact: diff.exact,
            listed: diff.runs.iter().take(LISTED).map(|r| both(r, r)).collect(),
            omitted: diff.runs.len().saturating_sub(LISTED),
            moved: moved.map(|m| both(&m.left, &m.right)).collect(),
            notes,
        }
    }

    /// A page or JSON, as the name of the file it is for has it.
    pub fn render(&self, path: &Path) -> Result<String> {
        match extension(path).as_str() {
            "json" => analysis::json(self),
            _ => Ok(self.html()),
        }
    }

    /// Writes it, but not over one of the files it is about.
    pub fn write(&self, path: &Path) -> Result<()> {
        let inputs = [0, 1].map(|side| self.files[side].path.clone().into());
        analysis::write_report_text(path, &self.render(path)?, &inputs)
    }

    fn html(&self) -> String {
        let mut page = Page::new("Large file comparison");
        page.outcome(self.outcome);
        let unit = if self.kind == "text" {
            "lines"
        } else {
            "bytes"
        };
        let mut told: Vec<String> = Vec::new();
        for file in &self.files {
            let lines = file
                .lines
                .map(|n| format!(", {n} lines"))
                .unwrap_or_default();
            told.push(format!("{}: {} bytes{lines}", file.path, file.bytes));
        }
        told.push(format!("Differences: {}", self.differences));
        told.extend(
            self.differing_bytes
                .map(|n| format!("Bytes that differ: {n}")),
        );
        told.extend(self.notes.iter().cloned());
        page.list(&told);
        let span = |span: &Span| match span {
            None => "—".to_owned(),
            Some([a, b]) if self.kind == "binary" => format!("0x{a:08X}–0x{b:08X}"),
            Some([a, b]) if a == b => a.to_string(),
            Some([a, b]) => format!("{a}–{b}"),
        };
        let rows = |list: &[Difference]| -> Vec<Vec<String>> {
            list.iter()
                .map(|d| vec![span(&d.left), span(&d.right)])
                .collect()
        };
        let heads = [format!("Left {unit}"), format!("Right {unit}")];
        let heads = [heads[0].as_str(), heads[1].as_str()];
        page.table("Differences", &heads, rows(&self.listed), self.omitted);
        page.table("Moved blocks", &heads, rows(&self.moved), 0);
        page.finish()
    }
}

fn outcome(identical: bool) -> &'static str {
    if identical {
        "identical"
    } else {
        "different"
    }
}

/// What keeps a patch from giving the right file for the left one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPatch {
    Utf16,
    /// One file holds a byte order mark and no line to put it on.
    OnlyMark,
    LoneCr,
    /// The options let lines with other bytes count as equal.
    Ignored,
}

impl NoPatch {
    pub fn reason(self) -> &'static str {
        match self {
            NoPatch::Utf16 => "a patch cannot hold UTF-16 text",
            NoPatch::OnlyMark => "a patch cannot hold a file of nothing but a byte order mark",
            NoPatch::LoneCr => "a patch cannot hold lines that end with CR alone",
            NoPatch::Ignored => {
                "lines count as equal that have other bytes; compare without ignoring anything"
            }
        }
    }
}

/// Why no patch can be written that gives the right file for the left one, byte for byte.
pub fn no_patch(diff: &TextDiff) -> Option<NoPatch> {
    let wide = |encoding| matches!(encoding, TextEncoding::Utf16Le | TextEncoding::Utf16Be);
    if diff.index.iter().any(|index| wide(index.encoding)) {
        return Some(NoPatch::Utf16);
    }
    if diff.index.iter().any(|index| index.bom && index.lines == 0) {
        return Some(NoPatch::OnlyMark);
    }
    if diff.lone_cr {
        return Some(NoPatch::LoneCr);
    }
    (!diff.same_bytes).then_some(NoPatch::Ignored)
}

/// Writes a unified patch of all differences, also of the ignored ones, with `context` lines
/// around each.
pub fn patch(
    sources: [&Source; 2],
    names: [&str; 2],
    diff: &TextDiff,
    context: u64,
    out: &mut dyn Write,
) -> Result<()> {
    if let Some(why) = no_patch(diff) {
        bail!("{}", why.reason());
    }
    if diff.hunks.is_empty() {
        return Ok(());
    }
    for (mark, name) in ["---", "+++"].into_iter().zip(names) {
        ensure!(!name.contains(['\n', '\r']), "a name has a line break");
        writeln!(out, "{mark} {name}")?;
    }
    let mut walks = [
        diff.index[0].walk(sources[0], 0)?,
        diff.index[1].walk(sources[1], 0)?,
    ];
    // The mark at the start of a file is a part of its first line.
    let marks = [0, 1].map(|side| match diff.index[side].bom {
        true => "\u{feff}",
        false => "",
    });
    let mut at = [0, 0];
    // Where the first line is a new one, or one is gone from before the first, the mark goes over
    // to another line, which is then not the same in both files.
    let mut shifted = Vec::new();
    if let [first, rest @ ..] = &diff.hunks[..] {
        let at_top = first.left.start == 0 && first.right.start == 0;
        let one_side = first.left.is_empty() != first.right.is_empty();
        if diff.index[0].bom && at_top && one_side {
            let first = super::text::Hunk {
                left: 0..first.left.end + 1,
                right: 0..first.right.end + 1,
                ..first.clone()
            };
            shifted = [&[first], rest].concat();
        }
    }
    let mut hunks = match shifted.is_empty() {
        true => &diff.hunks[..],
        false => &shifted[..],
    };
    while let Some(first) = hunks.first() {
        let near = |pair: &[super::text::Hunk]| {
            pair[1].left.start - pair[0].left.end <= context.saturating_mul(2)
        };
        let more = hunks.windows(2).take_while(|pair| near(pair)).count();
        let (group, rest) = hunks.split_at(more + 1);
        hunks = rest;
        let last = &group[more];
        let before = context.min(first.left.start);
        let after = context.min(diff.index[0].lines - last.left.end);
        let left = first.left.start - before..last.left.end + after;
        let right = first.right.start - before..last.right.end + after;
        // Of nothing, the line before it is named.
        let start = |r: &Range<u64>| if r.is_empty() { r.start } else { r.start + 1 };
        writeln!(
            out,
            "@@ -{},{} +{},{} @@",
            start(&left),
            left.end - left.start,
            start(&right),
            right.end - right.start
        )?;
        for (side, start) in [left.start, right.start].into_iter().enumerate() {
            skip(&mut walks[side], &mut at[side], start)?;
        }
        let mut from = left.start;
        for hunk in group {
            let equal = hunk.left.start - from;
            write_lines(
                sources[0],
                &mut walks[0],
                &mut at[0],
                hunk.left.start,
                [" ", marks[0]],
                out,
            )?;
            let to = at[1] + equal;
            skip(&mut walks[1], &mut at[1], to)?;
            write_lines(
                sources[0],
                &mut walks[0],
                &mut at[0],
                hunk.left.end,
                ["-", marks[0]],
                out,
            )?;
            write_lines(
                sources[1],
                &mut walks[1],
                &mut at[1],
                hunk.right.end,
                ["+", marks[1]],
                out,
            )?;
            from = hunk.left.end;
        }
        write_lines(
            sources[0],
            &mut walks[0],
            &mut at[0],
            left.end,
            [" ", marks[0]],
            out,
        )?;
        skip(&mut walks[1], &mut at[1], right.end)?;
    }
    for source in sources {
        source.check_fresh()?;
    }
    Ok(())
}

fn skip(walk: &mut Walk, at: &mut u64, to: u64) -> Result<()> {
    while *at < to {
        walk.next()?;
        *at += 1;
    }
    Ok(())
}

fn write_lines(
    source: &Source,
    walk: &mut Walk,
    at: &mut u64,
    to: u64,
    [sign, mark]: [&str; 2],
    out: &mut dyn Write,
) -> Result<()> {
    while *at < to {
        cancel::check_every(*at as usize, 1 << 10);
        let Some(line) = walk.next()? else {
            bail!(super::source::Changed(source.path().to_path_buf()));
        };
        out.write_all(sign.as_bytes())?;
        if *at == 0 {
            out.write_all(mark.as_bytes())?;
        }
        write_line(source, &line, out)?;
        *at += 1;
    }
    Ok(())
}

fn write_line(source: &Source, line: &Line, out: &mut dyn Write) -> Result<()> {
    match line.bytes {
        Some(bytes) => out.write_all(bytes)?,
        None => {
            let mut buf = vec![0; 1 << 20];
            let mut at = line.at.start;
            while at < line.at.end {
                cancel::check();
                let most = buf.len().min((line.at.end - at) as usize);
                let got = source.read_at(at, &mut buf[..most])?;
                out.write_all(&buf[..got])?;
                at += got as u64;
            }
        }
    }
    match line.eol {
        Some(eol) => out.write_all(eol.as_str().as_bytes())?,
        None => out.write_all(b"\n\\ No newline at end of file\n")?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{binary, text, Progress};
    use super::*;
    use crate::core::diff::DiffOptions;

    fn compared(paths: &[std::path::PathBuf], options: &DiffOptions) -> ([Source; 2], TextDiff) {
        let sources = [0, 1].map(|n| Source::open(&paths[n]).unwrap());
        let both = [&sources[0], &sources[1]];
        let diff = text::compare(both, options, [None, None], &Progress::default()).unwrap();
        (sources, diff)
    }

    #[test]
    fn a_patch_makes_the_right_file_of_the_left_one() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a", "b"].map(|n| dir.path().join(n));
        let mut seed = 5u64;
        let mut next = |most: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % most
        };
        let has_patch = std::process::Command::new("patch")
            .arg("--version")
            .output()
            .is_ok();
        for round in 0..60 {
            let mut lines: Vec<String> = (0..next(60))
                .map(|_| format!("line {}\n", next(9)))
                .collect();
            // Some files begin with a mark, which is in the way of a change of the first line.
            let mark = if next(3) == 0 { "\u{feff}" } else { "" };
            let left = format!("{mark}{}", lines.concat());
            for _ in 0..1 + next(5) {
                let at = next(lines.len() as u64 + 1) as usize;
                match next(2) {
                    0 => lines.insert(at, format!("new {}\n", next(3))),
                    _ if at < lines.len() => drop(lines.remove(at)),
                    _ => {}
                }
            }
            let mut right = format!("{mark}{}", lines.concat());
            if next(3) == 0 && right.ends_with('\n') {
                right.pop();
            }
            std::fs::write(&paths[0], &left).unwrap();
            std::fs::write(&paths[1], &right).unwrap();
            let (sources, diff) = compared(
                &paths,
                &DiffOptions {
                    ignore_eol: false,
                    ..DiffOptions::default()
                },
            );
            if [&left, &right].iter().any(|text| *text == "\u{feff}") {
                assert!(no_patch(&diff).is_some());
                continue;
            }
            let mut out = Vec::new();
            patch(
                [&sources[0], &sources[1]],
                ["a", "b"],
                &diff,
                next(5),
                &mut out,
            )
            .unwrap();
            assert_eq!(out.is_empty(), left == right);
            if out.is_empty() || !has_patch || left.is_empty() || right.is_empty() {
                continue;
            }
            let file = dir.path().join("p.diff");
            std::fs::write(&file, &out).unwrap();
            let ran = std::process::Command::new("patch")
                .args(["-s", "--binary", "-i"])
                .args([&file, &paths[0]])
                .output()
                .unwrap();
            assert!(
                ran.status.success(),
                "{round}: {ran:?}\n{}",
                String::from_utf8_lossy(&out)
            );
            assert_eq!(
                std::fs::read_to_string(&paths[0]).unwrap(),
                right,
                "{round}"
            );
        }
    }

    /// The mark of a file is a part of its first line, which is another one when a line is put
    /// before it or taken away there.
    #[test]
    fn a_line_put_before_the_first_takes_over_the_mark() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a", "b"].map(|n| dir.path().join(n));
        let texts = ["\u{feff}@@\nx\n", "\u{feff}b\n@@\nx\n"];
        let told = |left: &str, right: &str| {
            std::fs::write(&paths[0], left).unwrap();
            std::fs::write(&paths[1], right).unwrap();
            let (sources, diff) = compared(&paths, &DiffOptions::default());
            let mut out = Vec::new();
            patch([&sources[0], &sources[1]], ["a", "b"], &diff, 1, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let expected = "@@ -1,2 +1,3 @@\n-\u{feff}@@\n+\u{feff}b\n+@@\n x\n";
        assert!(told(texts[0], texts[1]).ends_with(expected));
        let expected = "@@ -1,3 +1,2 @@\n-\u{feff}b\n-@@\n+\u{feff}@@\n x\n";
        assert!(told(texts[1], texts[0]).ends_with(expected));
    }

    /// Whether a patch can be written is a matter of the lines that count as equal, not of the
    /// options: without one that has other bytes, it makes the right file.
    #[test]
    fn a_patch_is_written_under_options_that_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a", "b"].map(|n| dir.path().join(n));
        let options = DiffOptions {
            ignore_case: true,
            ignore_eol: true,
            ..DiffOptions::default()
        };
        for (left, right, expected) in [
            ("a\nb\n", "a\nb\n", ""),
            ("a\r\nb\n", "a\r\nb\n", ""),
            (
                "a\nb\n",
                "a\nb",
                " a\n-b\n+b\n\\ No newline at end of file\n",
            ),
            ("a\nb\r\n", "a\nc\r\n", " a\n-b\r\n+c\r\n"),
        ] {
            std::fs::write(&paths[0], left).unwrap();
            std::fs::write(&paths[1], right).unwrap();
            let (sources, diff) = compared(&paths, &options);
            let mut out = Vec::new();
            patch([&sources[0], &sources[1]], ["a", "b"], &diff, 3, &mut out).unwrap();
            let out = String::from_utf8(out).unwrap();
            assert!(
                out.ends_with(expected) && out.is_empty() == (left == right),
                "{out}"
            );
        }
    }

    #[test]
    fn no_patch_is_written_when_equal_lines_have_other_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a", "b"].map(|n| dir.path().join(n));
        std::fs::write(&paths[0], "A\nb\n").unwrap();
        std::fs::write(&paths[1], "a\nc\n").unwrap();
        let options = DiffOptions {
            ignore_case: true,
            ..DiffOptions::default()
        };
        let (sources, diff) = compared(&paths, &options);
        let both = [&sources[0], &sources[1]];
        assert!(patch(both, ["a", "b"], &diff, 3, &mut Vec::new()).is_err());
        std::fs::write(&paths[1], "A\r\nc\r\n").unwrap();
        let ignore = DiffOptions {
            ignore_eol: true,
            ..DiffOptions::default()
        };
        assert!(no_patch(&compared(&paths, &ignore).1).is_some());
        // The programs that read patches know of no lines that end with CR.
        std::fs::write(&paths[1], "A\rb\nc\n").unwrap();
        let exact = DiffOptions {
            ignore_eol: false,
            ..DiffOptions::default()
        };
        assert!(no_patch(&compared(&paths, &exact).1).is_some());
    }

    /// Whichever side has it, with or without a mark at the start of the other.
    #[test]
    fn no_patch_is_written_of_a_file_in_utf16() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a", "b"].map(|n| dir.path().join(n));
        let wide = |mark: &[u8], bytes: fn(u16) -> [u8; 2]| {
            let text = "one\nzwei\n".encode_utf16().flat_map(bytes);
            mark.iter().copied().chain(text).collect::<Vec<u8>>()
        };
        let little = wide(b"\xff\xfe", u16::to_le_bytes);
        let big = wide(b"\xfe\xff", u16::to_be_bytes);
        for plain in ["one\ntwo\n", "\u{feff}one\ntwo\n"] {
            for file in [&little, &big] {
                for (left, right) in [(plain.as_bytes(), &file[..]), (&file[..], plain.as_bytes())]
                {
                    std::fs::write(&paths[0], left).unwrap();
                    std::fs::write(&paths[1], right).unwrap();
                    let (sources, diff) = compared(&paths, &DiffOptions::default());
                    assert_eq!(no_patch(&diff), Some(NoPatch::Utf16));
                    let mut out = Vec::new();
                    let both = [&sources[0], &sources[1]];
                    assert!(patch(both, ["a", "b"], &diff, 3, &mut out).is_err());
                    assert!(out.is_empty());
                }
            }
        }
    }

    #[test]
    fn reports_list_the_places_of_the_differences() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a", "b"].map(|n| dir.path().join(n));
        std::fs::write(&paths[0], "one\ntwo\nthree\n").unwrap();
        std::fs::write(&paths[1], "one\n2\n<b>\nthree\n").unwrap();
        let (sources, diff) = compared(&paths, &DiffOptions::default());
        let both = [&sources[0], &sources[1]];
        let to = dir.path().join("r.json");
        Report::text(both, &diff).write(&to).unwrap();
        let told: serde_json::Value = serde_json::from_slice(&std::fs::read(&to).unwrap()).unwrap();
        assert_eq!(told["outcome"], "different");
        assert_eq!(
            told["listed"],
            serde_json::json!([{ "left": [2, 2], "right": [2, 3] }])
        );
        assert_eq!(told["files"][1]["lines"], 4);
        let progress = Progress::default();
        let found = binary::compare(both, &progress).unwrap();
        let moves = binary::moved(both, &found, &progress).unwrap();
        let to = dir.path().join("r.html");
        Report::binary(both, &found, Some(&moves))
            .write(&to)
            .unwrap();
        let page = std::fs::read_to_string(&to).unwrap();
        assert!(
            page.contains("0x00000004") && page.contains("Bytes that differ"),
            "{page}"
        );
        assert!(Report::text(both, &diff).write(&paths[0]).is_err());
    }
}
