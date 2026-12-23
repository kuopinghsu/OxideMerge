use super::*;
use crate::core::diff::WhitespaceMode;

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn plain() -> DiffOptions {
    DiffOptions {
        detect_moved: false,
        ..DiffOptions::default()
    }
}

fn run(a: &[u8], b: &[u8], options: &DiffOptions) -> (TextDiff, [Source; 2]) {
    let sources = [Source::memory(a), Source::memory(b)];
    let found = compare(
        [&sources[0], &sources[1]],
        options,
        [None, None],
        &Progress::default(),
    );
    (found.unwrap(), sources)
}

/// Checks the rows against the lines themselves, and returns the numbers of differing lines.
fn check(a: &str, b: &str, options: &DiffOptions) -> (u64, u64, bool) {
    let (diff, sources) = run(a.as_bytes(), b.as_bytes(), options);
    let docs = [a, b].map(|t| crate::core::text::doc_from_bytes(None, t.as_bytes(), None));
    let normalizer = Normalizer::new(options);
    let mut next = [0, 0];
    for row in 0..diff.rows {
        let (lines, hunk) = diff.row(row);
        for side in 0..2 {
            if let Some(line) = lines[side] {
                assert_eq!(line, next[side], "row {row} of {a:?} {b:?}");
                next[side] += 1;
                assert_eq!(diff.row_of_line(side, line), row);
                let read = diff.index[side]
                    .read(&sources[side], line..line + 1, 999)
                    .unwrap();
                assert_eq!(read[0].0, docs[side].lines[line as usize]);
            }
        }
        match (lines, hunk) {
            ([Some(l), Some(r)], None) => {
                let text = |side: usize, line: u64| &docs[side].lines[line as usize];
                assert_eq!(normalizer.key(text(0, l)), normalizer.key(text(1, r)));
            }
            (_, None) => panic!("row {row} has one side and is in no difference"),
            (lines, Some(_)) => assert!(lines.iter().any(Option::is_some)),
        }
    }
    assert_eq!(next, [diff.index[0].lines, diff.index[1].lines]);
    assert_eq!(diff.row(diff.rows).0, [None, None]);
    let lines = |f: fn(&Hunk) -> &Range<u64>| -> u64 {
        let counted = diff.hunks.iter().filter(|h| !h.ignored).map(f);
        counted.map(|r| r.end - r.start).sum()
    };
    (lines(|h| &h.left), lines(|h| &h.right), diff.identical())
}

#[test]
fn small_files_have_the_differences_of_the_normal_comparison() {
    let mut seed = 77;
    for round in 0..400 {
        let words = ["a", "b", "c", "", "long line", "x  y"];
        let mut text = |most: u64| -> String {
            (0..next(&mut seed) % most)
                .map(|_| format!("{}\n", words[next(&mut seed) as usize % words.len()]))
                .collect()
        };
        let a = text(20);
        let b = if round % 3 == 0 { a.clone() } else { text(20) };
        for options in [
            plain(),
            DiffOptions {
                whitespace: WhitespaceMode::IgnoreAll,
                ignore_case: true,
                ..plain()
            },
            DiffOptions {
                ignore_blank_lines: true,
                ..plain()
            },
        ] {
            let (removed, added, identical) = check(&a, &b, &options);
            let docs =
                [&a, &b].map(|t| crate::core::text::doc_from_bytes(None, t.as_bytes(), None));
            let whole = diff::compute(&[&docs[0].lines, &docs[1].lines], &options);
            let ignoring = options.ignore_blank_lines;
            if ignoring {
                assert!(!identical || whole.significant_blocks() == 0 || removed + added == 0);
            } else {
                assert_eq!(identical, whole.significant_blocks() == 0, "{a:?} {b:?}");
                let lines: usize = whole
                    .blocks
                    .iter()
                    .map(|b| b.ranges[0].len() + b.ranges[1].len())
                    .sum();
                // Lines held in place by being the only ones may cost a few matches.
                assert!(
                    removed + added <= 2 * lines as u64 + 4,
                    "{round}: {a:?} {b:?}"
                );
            }
        }
    }
}

#[test]
fn ends_of_lines_encodings_and_last_lines_count_as_the_options_say() {
    let eol = |on| DiffOptions {
        ignore_eol: on,
        ..plain()
    };
    let (diff, _) = run(b"a\nb\n", b"a\r\nb\r\n", &eol(false));
    assert!(!diff.identical() && diff.formats == [Format::EndOfLines]);
    assert_eq!(diff.significant(), 1);
    assert!(run(b"a\nb\n", b"a\r\nb\r\n", &eol(true)).0.identical());
    assert!(!run(b"a\nb\n", b"a\nb", &eol(false)).0.identical());
    // Which end a line has may not count; that it has none does, as in the other views.
    assert!(!run(b"a\nb\n", b"a\nb", &eol(true)).0.identical());
    assert!(run(b"a\r\nb", b"a\nb", &eol(true)).0.identical());

    let codepage = |on| DiffOptions {
        ignore_codepage: on,
        ..plain()
    };
    let wide: Vec<u8> = "\u{feff}é\nb\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let (diff, _) = run("é\nb\n".as_bytes(), &wide, &codepage(false));
    assert!(diff.hunks.is_empty() && diff.formats == [Format::Encoding]);
    let any = codepage(true);
    assert!(run("é\nb\n".as_bytes(), &wide, &any).0.identical());
    assert!(!run("e\nb\n".as_bytes(), &wide, &any).0.identical());
}

#[test]
fn options_that_need_more_than_a_line_are_named() {
    let options = DiffOptions {
        ignore_comments: true,
        numeric_tolerance_enabled: true,
        detect_moved: true,
        prettify: true,
        ..plain()
    };
    use Skipped::*;
    let (diff, _) = run(b"1\n", b"1.0\n", &options);
    assert_eq!(
        diff.skipped,
        [Comments, NumericTolerance, MovedLines, Prettify]
    );
    assert!(!diff.identical());
    assert!(run(b"", b"", &plain()).0.skipped.is_empty());
}

#[test]
fn a_line_longer_than_is_held_is_compared_in_parts() {
    let mut a = vec![b'x'; lines::LONGEST + 100];
    a.extend(b"\nnext\n");
    let mut b = a.clone();
    let (diff, _) = run(&a, &b, &plain());
    assert!(diff.identical() && diff.long_lines == 1 && diff.index[0].lines == 2);
    b[lines::LONGEST + 50] = b'y';
    let options = DiffOptions {
        ignore_case: true,
        ..plain()
    };
    let (diff, sources) = run(&a, &b, &options);
    assert_eq!(diff.hunks.len(), 1);
    assert_eq!(diff.hunks[0].left, 0..1);
    let look = |text: &str| {
        let needle = regex::Regex::new(text).unwrap();
        find(
            &sources[1],
            &diff.index[1],
            &needle,
            0,
            true,
            &Progress::default(),
        )
        .unwrap()
    };
    assert_eq!(
        (look("y"), look("next"), look("z")),
        (Some(0), Some(1), None)
    );
}

#[test]
fn text_is_found_in_both_directions() {
    let text: String = (0..40_000)
        .map(|i| format!("line {}\n", i % 20_000))
        .collect();
    let (diff, sources) = run(text.as_bytes(), b"", &plain());
    let needle = regex::Regex::new("^line 7$").unwrap();
    let look = |from, forward| {
        find(
            &sources[0],
            &diff.index[0],
            &needle,
            from,
            forward,
            &Progress::default(),
        )
        .unwrap()
    };
    assert_eq!(look(0, true), Some(7));
    assert_eq!(look(8, true), Some(20_007));
    assert_eq!(look(20_008, true), None);
    assert_eq!(look(40_000, false), Some(20_007));
    assert_eq!(look(20_007, false), Some(7));
    assert_eq!(look(7, false), None);
}

#[test]
fn a_file_that_changes_under_the_comparison_gives_no_result() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ["a", "b"].map(|n| dir.path().join(n));
    for path in &paths {
        std::fs::write(path, "one\ntwo\n".repeat(100)).unwrap();
    }
    let sources = [
        Source::open(&paths[0]).unwrap(),
        Source::open(&paths[1]).unwrap(),
    ];
    std::fs::OpenOptions::new()
        .write(true)
        .open(&paths[1])
        .unwrap()
        .set_len(10)
        .unwrap();
    let got = compare(
        [&sources[0], &sources[1]],
        &plain(),
        [None, None],
        &Progress::default(),
    );
    assert!(got.unwrap_err().is::<super::super::source::Changed>());
}
