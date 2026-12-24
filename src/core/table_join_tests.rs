use super::*;
use crate::core::table_match::{ColumnPolicy, KeyColumn};
use crate::core::table_report::{TableProfile, MAX_LISTED};
use serde_json::json;
use std::path::PathBuf;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn of<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }
}

/// What the join finds, and what comparing the tables as a whole does.
fn both(paths: [&Path; 2], settings: &TableMatch, sizes: Sizes) -> [serde_json::Value; 2] {
    let options = DiffOptions::default();
    let found = compare_in(paths, settings, &options, sizes).unwrap();
    let (values, warnings, problem) = match found {
        Ok((values, warnings)) => {
            let warnings: Vec<String> = warnings.iter().map(ToString::to_string).collect();
            (Some(values), warnings, None)
        }
        Err(problem) => (None, Vec::new(), Some(problem.to_string())),
    };
    let profile = TableProfile::new(settings.clone());
    let whole = table_report::compare(paths, &profile, &options).unwrap();
    let whole = &whole.sheets[0];
    [
        json!([values, warnings, problem]),
        json!([whole.values, whole.warnings, whole.problem]),
    ]
}

fn field(rng: &mut Rng, value: &str) -> String {
    match rng.below(6) {
        0 => format!("\"{}\"", value.replace('"', "\"\"")),
        _ if value.contains(['"', ',', '\n', '\r']) => {
            format!("\"{}\"", value.replace('"', "\"\""))
        }
        _ => value.to_owned(),
    }
}

/// Two tables whose records mostly have the same keys, with all that can be odd about them.
fn tables(rng: &mut Rng, header: bool) -> [String; 2] {
    let count = [0, 1, 5, 30, 120][rng.below(5)];
    let keys = 1 + rng.below(count * 2 + 1);
    let mut records: Vec<Vec<String>> = (0..count)
        .map(|_| {
            let id = match rng.below(12) {
                0 => String::new(),
                1 => " ".into(),
                2 => format!("k\u{e9}y {}", rng.below(4)),
                3 => format!("{}.0", rng.below(keys)),
                _ => rng.below(keys).to_string(),
            };
            let amount = format!("{}.{}", rng.below(50), rng.below(100));
            let text = rng.of(&[
                "",
                "a",
                "a,b",
                "two\nlines",
                "two\r\nlines",
                "\"q\"",
                "\u{4e2d}",
                "n/a",
            ]);
            let mut record = vec![id, text.into(), amount, rng.below(3).to_string()];
            record.truncate(if rng.one_in(9) {
                rng.below(5).max(1)
            } else {
                4
            });
            if rng.one_in(25) {
                record.push(rng.of(&["", "more"]).into());
            }
            record
        })
        .collect();
    let left = records.clone();
    records.retain(|_| !rng.one_in(10));
    for record in &mut records {
        if rng.one_in(4) {
            let column = rng.below(record.len());
            record[column] = rng.of(&["7", "7.001", "", "x", "12.5", "n/a"]).into();
        }
    }
    for _ in 0..rng.below(4) {
        let new = vec![format!("new {}", rng.below(3)), "b".into(), "1".into()];
        records.insert(rng.below(records.len() + 1), new);
    }
    for _ in 0..rng.below(1 + records.len() / 4) {
        let (a, b) = (rng.below(records.len()), rng.below(records.len()));
        records.swap(a, b);
    }
    let names = [
        ["id", "text", "amount", "group"],
        [
            ["id", "text", "amount", "group"],
            ["id", "text", "sum", "group"],
            ["id", "amount", "text", "other"],
        ][rng.below(3)],
    ];
    let mut sides = [left, records];
    std::array::from_fn(|side| {
        if header && !rng.one_in(30) {
            sides[side].insert(0, names[side].map(str::to_owned).to_vec());
        }
        let eol = rng.of(&["\n", "\r\n", "\r"]);
        let mut out = String::new();
        if rng.one_in(8) {
            out = format!("sep=,{eol}");
        }
        for record in &sides[side] {
            let fields: Vec<String> = record.iter().map(|value| field(rng, value)).collect();
            out += &(fields.join(",") + eol);
        }
        if rng.one_in(4) {
            out.truncate(out.trim_end_matches(['\r', '\n']).len());
        }
        out
    })
}

fn settings(rng: &mut Rng, header: bool) -> TableMatch {
    let rules = [
        json!([]),
        json!([{"column": "*", "absolute": 0.01}]),
        json!([{"column": "#3", "as": "number", "relative": 0.5, "missing": ["n/a", ""]}]),
        json!([{"column": "#2", "as": "ignore"}, {"column": "nowhere"}]),
    ];
    let key = |rng: &mut Rng| match header && rng.one_in(2) {
        true => KeyColumn::Name(rng.of(&["id", "id", "id", "group", "gone"]).into()),
        false => KeyColumn::Index([0, 0, 0, 3, 7][rng.below(5)]),
    };
    let mut keys = vec![key(rng)];
    if rng.one_in(3) {
        keys.push(KeyColumn::Index(3));
    }
    TableMatch {
        header,
        keys,
        columns: match header && rng.one_in(2) {
            true => ColumnPolicy::Name,
            false => ColumnPolicy::Position,
        },
        ignore_order: rng.one_in(3),
        abs_tolerance: [0.0, 0.0, 0.5][rng.below(3)],
        order: [RowOrder::Left, RowOrder::Right, RowOrder::Key][rng.below(3)],
        aliases: match header && rng.one_in(3) {
            true => vec![["amount".into(), "sum".into()]],
            false => Vec::new(),
        },
        rules: serde_json::from_value(rules[rng.below(4)].clone()).unwrap(),
        ..TableMatch::default()
    }
}

fn write(dir: &Path, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn tables_compared_in_parts_give_what_they_give_as_a_whole() {
    use crate::core::text::{encode, TextEncoding};
    let dir = tempfile::tempdir().unwrap();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut rows, mut problems) = (0, 0);
    for round in 0..1500 {
        let header = !rng.one_in(3);
        let texts = tables(&mut rng, header);
        let paths: [PathBuf; 2] = std::array::from_fn(|side| {
            let encoding = match rng.below(8) {
                0 => TextEncoding::Utf16Le,
                1 => TextEncoding::Utf16Be,
                _ => TextEncoding::Utf8,
            };
            let bom = encoding != TextEncoding::Utf8 || rng.one_in(4);
            let bytes = encode(&texts[side], encoding, bom);
            write(dir.path(), ["a.csv", "b.csv"][side], bytes)
        });
        let settings = settings(&mut rng, header);
        let sizes = Sizes {
            read: 1 + rng.below(200),
            part: [40, 400, 1 << 20][rng.below(3)],
            block: [1, 100, 1 << 16][rng.below(3)],
        };
        let [parts, whole] = both([&paths[0], &paths[1]], &settings, sizes);
        assert_eq!(parts, whole, "round {round}: {settings:?}\n{texts:#?}");
        problems += usize::from(!whole[2].is_null());
        rows += whole[0]["records"].as_array().map_or(0, Vec::len);
    }
    // What is compared is worth it.
    assert!(
        rows > 10_000 && problems > 50,
        "{rows} rows, {problems} problems"
    );
}

#[test]
fn only_the_first_rows_of_a_long_list_are_told_and_the_others_counted() {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = Rng(7);
    let mut texts = [String::from("id,value\n"), String::from("id,value\n")];
    for id in 0..MAX_LISTED + 2_000 {
        let left = rng.below(1_000);
        texts[0] += &format!("{id},{left}\n");
        let id = (id * 7_919) % (MAX_LISTED + 2_500);
        texts[1] += &format!("{id},{}\n", left + 1);
    }
    let a = write(dir.path(), "a.csv", &texts[0]);
    let b = write(dir.path(), "b.csv", &texts[1]);
    for order in [RowOrder::Left, RowOrder::Right, RowOrder::Key] {
        let settings = TableMatch {
            header: true,
            keys: vec![KeyColumn::Name("id".into())],
            order,
            ..TableMatch::default()
        };
        let sizes = Sizes {
            read: 5_000,
            part: 30_000,
            block: 512,
        };
        let [parts, whole] = both([&a, &b], &settings, sizes);
        assert!(parts == whole, "{order:?}");
        assert!(whole[0]["omitted_records"].as_u64().unwrap() > 1_000);
    }
}

#[test]
fn a_broken_table_is_told_with_the_file_and_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let a = write(dir.path(), "a.csv", "id,x\n1,2\n2,\"open\n3,4\n");
    let b = write(dir.path(), "b.csv", "id,x\n1,2\n2,\"shut\" 3\n");
    let settings = TableMatch {
        header: true,
        keys: vec![KeyColumn::Name("id".into())],
        ..TableMatch::default()
    };
    let sizes = Sizes {
        read: 3,
        part: 10,
        block: 4,
    };
    let options = DiffOptions::default();
    for (paths, want) in [
        ([&a, &a], "a.csv: Unclosed quoted field in record 3"),
        (
            [&b, &b],
            "b.csv: Unexpected character after quoted field in record 3",
        ),
    ] {
        let paths = paths.map(PathBuf::as_path);
        let error = compare_in(paths, &settings, &options, sizes).err().unwrap();
        assert!(format!("{error:#}").ends_with(want), "{error:#}");
        let profile = TableProfile::new(settings.clone());
        let whole = table_report::compare(paths, &profile, &options).unwrap_err();
        assert_eq!(format!("{error:#}"), format!("{whole:#}"));
    }
}

#[test]
fn a_join_that_is_stopped_ends() {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let a = write(dir.path(), "a.csv", "id,x\n1,2\n");
    let settings = TableMatch {
        keys: vec![KeyColumn::Index(0)],
        ..TableMatch::default()
    };
    let stopped = cancel::run(Arc::new(AtomicBool::new(true)), || {
        compare([&a, &a], &settings, &DiffOptions::default()).is_ok()
    });
    assert_eq!(stopped, None);
}
