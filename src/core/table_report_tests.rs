use super::*;
use crate::core::diff::DiffOptions;
use std::io::Write;

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// A workbook of `sheets`, each a name with its rows and what follows them. Cell style 1 shows
/// dates, 2 two decimals; `calc` is the settings of the calculation.
fn workbook(dir: &Path, name: &str, sheets: &[(&str, &str, &str)], calc: &str) -> PathBuf {
    let path = dir.join(name);
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let mut add = |entry: &str, body: String| {
        let options: zip::write::FileOptions<()> = zip::write::FileOptions::default();
        zip.start_file(entry, options).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    };
    let (mut list, mut rels) = (String::new(), String::new());
    for (i, (sheet, rows, after)) in sheets.iter().enumerate() {
        list += &format!(
            r#"<sheet name="{sheet}" sheetId="{0}" r:id="r{0}"/>"#,
            i + 1
        );
        rels += &format!(
            r#"<Relationship Id="r{0}" Target="worksheets/s{0}.xml"/>"#,
            i + 1
        );
        add(
            &format!("xl/worksheets/s{}.xml", i + 1),
            format!(r#"<worksheet xmlns="{NS}"><sheetData>{rows}</sheetData>{after}</worksheet>"#),
        );
    }
    add(
        "xl/workbook.xml",
        format!(
            r#"<workbook xmlns="{NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{list}</sheets>{calc}</workbook>"#
        ),
    );
    add(
        "xl/_rels/workbook.xml.rels",
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#
        ),
    );
    add(
        "xl/styles.xml",
        format!(
            r#"<styleSheet xmlns="{NS}"><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="2"/></cellXfs></styleSheet>"#
        ),
    );
    zip.finish().unwrap();
    path
}

fn text(at: &str, text: &str) -> String {
    format!(r#"<c r="{at}" t="inlineStr"><is><t>{text}</t></is></c>"#)
}

fn row(cells: &[String]) -> String {
    format!("<row>{}</row>", cells.concat())
}

fn formula(at: &str, formula: &str, value: &str) -> String {
    let value = match value {
        "" => String::new(),
        v => format!("<v>{v}</v>"),
    };
    format!(r#"<c r="{at}">{formula}{value}</c>"#)
}

fn number(at: &str, style: usize, value: &str) -> String {
    format!(r#"<c r="{at}" s="{style}"><v>{value}</v></c>"#)
}

fn run(a: &Path, b: &Path, profile: &TableProfile) -> Report {
    compare([a, b], profile, &DiffOptions::default()).unwrap()
}

fn profile(json: &str) -> TableProfile {
    TableProfile::parse(json).unwrap_or_else(|e| panic!("{json}: {e:#}"))
}

#[test]
fn formulas_are_compared_apart_from_their_results() {
    let dir = tempfile::tempdir().unwrap();
    let head = row(&[text("A1", "id"), text("B1", "x"), text("C1", "y")]);
    let left = head.clone()
        + &row(&[
            text("A2", "a"),
            number("B2", 0, "1"),
            formula("C2", "<f>B2*2</f>", "2"),
        ])
        + &row(&[
            text("A3", "b"),
            number("B3", 0, "2"),
            formula("C3", "<f>B3+B3</f>", "4"),
        ])
        + &row(&[
            text("A4", "c"),
            number("B4", 0, "3"),
            formula("C4", "<f>NOW()</f>", "45000"),
        ])
        + &row(&[
            text("A5", "d"),
            number("B5", 0, "4"),
            formula("C5", "<f>B5</f>", "4"),
        ])
        + &row(&[
            text("A6", "e"),
            number("B6", 0, "5"),
            formula("C6", "<f>B6</f>", "5"),
        ]);
    // The same records after one that is new, so that every formula is a row further down.
    let shared = |at: &str, more: &str, value: &str| {
        let f = format!(r#"<f t="shared" si="0"{more}"#);
        formula(at, &f, value)
    };
    let right =
        head + &row(&[
            text("A2", "new"),
            number("B2", 0, "9"),
            shared("C2", r#" ref="C2:C3">B2*2</f>"#, "18"),
        ]) + &row(&[
            text("A3", "a"),
            number("B3", 0, "1"),
            shared("C3", "/>", "2"),
        ]) + &row(&[
            text("A4", "b"),
            number("B4", 0, "2"),
            formula("C4", "<f>B4*2</f>", "4"),
        ]) + &row(&[
            text("A5", "c"),
            number("B5", 0, "3"),
            formula("C5", "<f>NOW()</f>", "46000"),
        ]) + &row(&[
            text("A6", "d"),
            number("B6", 0, "4"),
            formula("C6", "<f>B6</f>", ""),
        ]) + &row(&[text("A7", "e"), number("B7", 0, "5"), number("C7", 0, "5")]);
    let a = workbook(dir.path(), "a.xlsx", &[("Data", &left, "")], "");
    let b = workbook(
        dir.path(),
        "b.xlsx",
        &[("Data", &right, "")],
        r#"<calcPr calcMode="manual"/>"#,
    );
    let report = run(&a, &b, &keyed(&["id".into()]));
    assert_eq!(report.outcome, Outcome::Different);
    assert!(report.notes[0].contains("right workbook is calculated only when asked"));
    let formulas = report.sheets[0].formulas.as_ref().unwrap();
    assert_eq!(
        (formulas.count, formulas.same, formulas.without_result),
        ([5, 5], 1, [0, 1])
    );
    let found: Vec<_> = formulas
        .changed
        .iter()
        .map(|c| (c.kind, c.cells[0].as_deref().unwrap(), c.uncertain.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (FormulaKind::FormulaOnly, "C3", vec![]),
            (FormulaKind::ValueOnly, "C4", vec![Uncertain::Volatile]),
            (FormulaKind::ValueOnly, "C5", vec![Uncertain::NoResult]),
            (FormulaKind::Removed, "C6", vec![]),
        ]
    );
    assert_eq!(formulas.changed[2].values, [Some("4".into()), None]);
    let values = report.sheets[0].values.as_ref().unwrap();
    assert_eq!((values.added, values.modified, values.identical), (1, 2, 3));

    // With the values left out, a changed result is still one of its formula.
    let parts = r#"{"version":1,"table":{"header":true,"keys":[{"name":"id"}]},"workbook":{"values":false,"formulas":false}}"#;
    let report = run(&a, &b, &profile(parts));
    assert_eq!(report.outcome, Outcome::Identical);
    assert!(report.sheets[0].values.is_none());
    let page = html(&run(&a, &b, &keyed(&["id".into()])));
    assert!(page.contains("B3+B3") && page.contains("no stored result"));
}

#[test]
fn sheets_have_their_own_keys_rules_and_names() {
    let dir = tempfile::tempdir().unwrap();
    let results = |temp: &str, day: &str| {
        row(&[text("A1", "id"), text("B1", "temp"), text("C1", "day")])
            + &row(&[
                text("A2", "s1"),
                number("B2", 0, temp),
                number("C2", 1, day),
            ])
    };
    let limits = |a: &str, b: &str| {
        row(&[text("A1", "name"), text("B1", "max")])
            + &row(&[text("A2", a), number("B2", 0, "1")])
            + &row(&[text("A3", b), number("B3", 0, "1")])
    };
    let left = [
        ("Results", results("20.0", "45000"), ""),
        ("Limits", limits("p", "q"), ""),
        ("Old", String::new(), ""),
    ];
    let right = [
        ("New", String::new(), ""),
        ("Results 2", results("20.4", "45001"), ""),
        ("Limits", limits("q", "p"), ""),
    ];
    let borrow = |s: &[(&'static str, String, &'static str); 3]| -> Vec<(&'static str, String, &'static str)> { s.to_vec() };
    let write = |name: &str, sheets: Vec<(&'static str, String, &'static str)>| {
        let sheets: Vec<_> = sheets
            .iter()
            .map(|(n, r, a)| (*n, r.as_str(), *a))
            .collect();
        workbook(dir.path(), name, &sheets, "")
    };
    let (a, b) = (
        write("a.xlsx", borrow(&left)),
        write("b.xlsx", borrow(&right)),
    );
    let rules = profile(
        r#"{"version":1,
            "sheets":{
              "Results":{"header":true,"keys":[{"name":"id"}],"rules":[
                {"column":"temp","absolute":0.5,"unit":"°C"},
                {"column":"day","as":"date","absolute":86400,"dates":[{"format":"YYYY-MM-DD"},{"format":"YYYY-MM-DD"}]}]},
              "Limits":{"header":true,"keys":[{"name":"name"}],"ignore_order":true},
              "Gone":{}},
            "sheet_aliases":[["Results","Results 2"]]}"#,
    );
    let report = run(&a, &b, &rules);
    let found: Vec<_> = report
        .sheets
        .iter()
        .map(|s| (s.name.as_str(), s.presence, s.differs()))
        .collect();
    assert_eq!(
        found,
        [
            ("Results", Presence::Both, false),
            ("Limits", Presence::Both, false),
            ("Old", Presence::Removed, true),
            ("New", Presence::Added, true),
        ]
    );
    assert_eq!(report.sheets[0].right_name.as_deref(), Some("Results 2"));
    let columns = &report.sheets[0].values.as_ref().unwrap().columns;
    assert_eq!(
        (columns[1].unit.as_str(), columns[1].stats.within),
        ("°C", 1)
    );
    assert_eq!(
        columns[2].stats.absolute.as_ref().unwrap().max.to_string(),
        "86400"
    );
    assert_eq!(report.sheets[1].values.as_ref().unwrap().moved, 1);
    assert!(report.notes[0].contains("Gone"));
    // Without the profile, the days and the temperatures differ.
    let plain = run(&a, &a, &TableProfile::new(TableMatch::default()));
    assert_eq!(plain.outcome, Outcome::Identical);
}

#[test]
fn merged_ranges_and_number_formats_are_told_on_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let rows =
        |style| row(&[text("A1", "t"), number("B1", style, "1.5")]) + &row(&[text("A2", "u")]);
    let merge = |range: &str| format!(r#"<mergeCells><mergeCell ref="{range}"/></mergeCells>"#);
    let a = workbook(dir.path(), "a.xlsx", &[("S", &rows(0), "")], "");
    let b = workbook(
        dir.path(),
        "b.xlsx",
        &[("S", &rows(2), &merge("C1:D2"))],
        "",
    );
    let parts = |parts: &str| profile(&format!(r#"{{"version":1,"workbook":{{{parts}}}}}"#));
    let all = run(&a, &b, &parts(r#""formats":true"#));
    let sheet = &all.sheets[0];
    assert!(!sheet
        .values
        .as_ref()
        .unwrap()
        .records
        .iter()
        .any(|r| r.state == "modified"));
    let merges = sheet.merges.as_ref().unwrap();
    assert_eq!(
        (merges.same, &merges.added[..], merges.removed.len()),
        (0, &["C1:D2".to_owned()][..], 0)
    );
    let formats = &sheet.formats.as_ref().unwrap().changed;
    assert_eq!(formats.len(), 1);
    assert_eq!(
        (formats[0].cells[0].as_str(), formats[0].right.as_str()),
        ("B1", "0.00")
    );
    assert_eq!(all.outcome, Outcome::Different);
    assert_eq!(
        run(&a, &b, &parts(r#""merges":false"#)).outcome,
        Outcome::Identical
    );
}

/// A merged range moves with its records and columns, as a formula does, and a sheet with empty
/// rows is the same as its copy when its records are matched by a key.
#[test]
fn merged_ranges_go_with_their_records() {
    let dir = tempfile::tempdir().unwrap();
    let merge = |ranges: &[&str]| {
        let ranges = ranges.iter().map(|r| format!(r#"<mergeCell ref="{r}"/>"#));
        format!("<mergeCells>{}</mergeCells>", ranges.collect::<String>())
    };
    // Rows of an `id` and a value, by their number; the others are empty.
    let sheet = |rows: &[(usize, &str)]| -> String {
        let cells = rows.iter().map(|(n, id)| {
            let cell = |column: &str, value: &str| {
                format!(r#"<c r="{column}{n}" t="inlineStr"><is><t>{value}</t></is></c>"#)
            };
            format!(r#"<row r="{n}">{}{}</row>"#, cell("A", id), cell("B", "v"))
        });
        cells.collect()
    };
    let rules = profile(r#"{"version":1,"table":{"header":true,"keys":[{"name":"id"}]}}"#);
    let book = |name: &str, rows: &[(usize, &str)], merged: &[&str]| {
        workbook(dir.path(), name, &[("S", &sheet(rows), &merge(merged))], "")
    };
    let rows = [(1, "id"), (2, "a"), (3, "b"), (5, "c"), (6, "d")];
    let a = book("a.xlsx", &rows, &["C1:D1", "C3:D3", "C5:D6"]);
    let same = run(&a, &a, &rules);
    assert_eq!(same.outcome, Outcome::Identical);
    assert!(same.sheets[0].warnings.is_empty(), "{:?}", same.sheets[0]);

    let told = |b: &Path| {
        let report = run(&a, b, &rules);
        let merges = report.sheets[0].merges.clone().unwrap();
        (merges.same, merges.added, merges.removed)
    };
    let list = |ranges: &[&str]| ranges.iter().map(|r| r.to_string()).collect::<Vec<_>>();
    // One record more above them.
    let more = [
        (1, "id"),
        (2, "new"),
        (3, "a"),
        (4, "b"),
        (6, "c"),
        (7, "d"),
    ];
    let b = book("b.xlsx", &more, &["C1:D1", "C4:D4", "C6:D7"]);
    assert_eq!(told(&b), (3, list(&[]), list(&[])));
    // They stay where they were, which is now at other records.
    let b = book("c.xlsx", &more, &["C1:D1", "C3:D3", "C5:D6"]);
    let (same, added, removed) = told(&b);
    assert_eq!((same, removed), (1, list(&["C3:D3", "C5:D6"])));
    assert_eq!(added, list(&["C3:D3", "C5:D6"]));
    // The records of one are no longer beside each other.
    let apart = [(1, "id"), (2, "a"), (3, "b"), (5, "c"), (6, "x"), (7, "d")];
    let b = book("d.xlsx", &apart, &["C1:D1", "C3:D3", "C5:D7"]);
    assert_eq!(told(&b), (2, list(&["C5:D7"]), list(&["C5:D6"])));
}

#[test]
fn text_tables_of_other_forms_compare_by_value() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    // Another delimiter, order and line end, quoted and multiline cells, and a cell that looks
    // like a formula, which is text here.
    let a = write(
        "a.csv",
        "id,v,note\r\n1,0,\"a\r\nb\"\r\n2,-5,=1+1\r\n3,1e-20,x\r\n",
    );
    let b = write(
        "b.tsv",
        "id\tv\tnote\n2\t-5\t=1+1\n1\t0.4\t\"a\nb\"\n4\t2\ty\n",
    );
    let options = DiffOptions {
        ignore_eol: true,
        ..DiffOptions::default()
    };
    let rules = profile(
        r#"{"version":1,"table":{"header":true,"keys":[{"name":"id"}],"rules":[{"column":"v","as":"number","relative":0.5}]}}"#,
    );
    let report = compare([&a, &b], &rules, &options).unwrap();
    let values = report.sheets[0].values.as_ref().unwrap();
    assert_eq!(
        (
            values.identical,
            values.modified,
            values.added,
            values.removed,
            values.moved
        ),
        (1, 1, 1, 1, 1)
    );
    assert!(report.sheets[0].formulas.is_none());
    let changed = values
        .records
        .iter()
        .find(|r| r.state == "modified")
        .unwrap();
    // The record after one of two lines starts at line 3 on the right.
    assert_eq!(
        (changed.records, changed.lines),
        ([Some(2), Some(3)], Some([Some(2), Some(3)]))
    );
    // Next to zero no fraction of the larger number is enough.
    assert_eq!(changed.cells[0].verdict, Verdict::Outside);
    assert_eq!(
        (changed.cells[0].delta.as_deref(), changed.cells[0].percent),
        (Some("0.4"), Some(100.0))
    );

    let gone = compare([&a, &b], &keyed(&["nr".into()]), &options).unwrap();
    assert_eq!(gone.outcome, Outcome::Incomplete);
    assert!(gone.sheets[0].problem.as_ref().unwrap().contains("nr"));
    let json = analysis::json(&report).unwrap();
    assert!(
        json.contains("\"excluded\"") && json.contains("\"relative\": 0.5"),
        "{json}"
    );
}

#[test]
fn profiles_with_mistakes_are_refused() {
    for (json, says) in [
        ("{}", "version"),
        (r#"{"version":2}"#, "version"),
        (r#"{"version":1,"tabel":{}}"#, "tabel"),
        (
            r#"{"version":1,"table":{"ignore_ordr":true}}"#,
            "ignore_ordr",
        ),
        (r#"{"version":1,"sheets":{"A":{"key":[]}}}"#, "key"),
        (r#"{"version":1,"table":{"abs_tolerance":-1}}"#, "negative"),
        (
            r#"{"version":1,"table":{"rules":[{"column":"a","round":999}]}}"#,
            "round",
        ),
        (r#"{"version":1,"workbook":{"macros":true}}"#, "macros"),
    ] {
        let error = format!("{:#}", TableProfile::parse(json).unwrap_err());
        assert!(error.contains(says), "{json}: {error}");
    }
    // Every setting there is can be written.
    let full = TableMatch {
        aliases: vec![["a".into(), "b".into()]],
        rules: serde_json::from_str(r#"[{"column":"a"}]"#).unwrap(),
        ..TableMatch::default()
    };
    let value = serde_json::to_value(&full).unwrap();
    let mut names: Vec<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut known = SETTINGS.to_vec();
    names.sort_unstable();
    known.sort_unstable();
    assert_eq!(names, known);
}

/// Without a key, a record put in between is one difference, and the formulas below it are the
/// same ones a row further down.
/// Records are lined up by the columns that are compared, and not lined up wrongly by values
/// that are the same only when the tolerance is applied.
#[test]
fn what_the_rules_call_equal_needs_no_key() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        std::fs::write(dir.path().join(name), text).unwrap();
        dir.path().join(name)
    };
    let counts = |left: &str, right: &str, table: &str| {
        let [a, b] = [write("a.csv", left), write("b.csv", right)];
        let profile = profile(&format!(r#"{{"version":1,"table":{table}}}"#));
        let report = run(&a, &b, &profile);
        let v = report.sheets[0].values.as_ref().unwrap();
        (v.identical, v.modified, v.added, v.removed)
    };
    let ignored = r#"{"header":true,"rules":[{"column":"t","as":"ignore"}]}"#;
    let rows = |from: u32, skip: u32| -> String {
        let rows = (0..9).filter(|n| *n != skip);
        let rows = rows.map(|n| format!("{},v{n}\n", n + from));
        format!("t,v\n{}", rows.collect::<String>())
    };
    assert_eq!(counts(&rows(0, 99), &rows(1, 99), ignored), (9, 0, 0, 0));
    assert_eq!(counts(&rows(0, 4), &rows(1, 99), ignored), (8, 0, 1, 0));
    // A record more does not make the values after it differ from those of their neighbours.
    let times = r#"{"header":true,"rules":[{"column":"v","as":"number","absolute":0.01}]}"#;
    let left = "t,v\n1,1.001\n2,2.001\n3,3.001\n";
    let right = "t,v\n0,0.5\n1,1.002\n2,2.002\n3,3.002\n";
    assert_eq!(counts(left, right, times), (3, 0, 1, 0));
    let near = r#"{"header":true,"rules":[{"column":"c","as":"number","absolute":0.5}]}"#;
    let temperatures = |of: fn(u32) -> u32| -> String {
        let rows = (0..30).map(|n| format!("20.{}\n", of(n)));
        format!("c\n{}", rows.collect::<String>())
    };
    let [a, b] = [temperatures(|n| n % 3), temperatures(|n| (n + 1) % 3)];
    assert_eq!(counts(&a, &b, near), (30, 0, 0, 0));
}

/// A record that ends early has nothing in the columns after, as those of a workbook do.
#[test]
fn a_record_that_ends_early_has_empty_cells() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        std::fs::write(dir.path().join(name), text).unwrap();
        dir.path().join(name)
    };
    let counts = |left: &str, right: &str, table: &str| {
        let [a, b] = [write("a.csv", left), write("b.csv", right)];
        let report = run(
            &a,
            &b,
            &profile(&format!(r#"{{"version":1,"table":{table}}}"#)),
        );
        let v = report.sheets[0].values.as_ref().unwrap();
        (v.identical, v.modified, v.ambiguous)
    };
    let left = "id,note\n1,x\n2,\n3,y\n";
    let id = r#"{"header":true,"keys":[{"name":"id"}]}"#;
    let missing = r#"{"header":true,"keys":[{"name":"id"}],"rules":[{"column":"note","missing":["","n/a"]}]}"#;
    assert_eq!(counts(left, "id,note\n1,x\n2\n3,y\n", id), (3, 0, 0));
    assert_eq!(counts(left, "id,note\n1,x\n2\n3\n", id), (2, 1, 0));
    let written = "id,note\n1,x\n2,n/a\n3,y\n";
    assert_eq!(
        counts(written, "id,note\n1,x\n2\n3,y\n", missing),
        (3, 0, 0)
    );
    let both = r#"{"header":true,"keys":[{"name":"id"},{"name":"note"}]}"#;
    assert_eq!(counts(left, "id,note\n1,x\n2\n3,y\n", both), (3, 0, 0));
}

/// The names of columns are compared as they are written, but for those given another name.
#[test]
fn a_space_in_the_name_of_a_column_is_a_difference() {
    let dir = tempfile::tempdir().unwrap();
    let [a, b] = [("a.csv", "sum ,v\n1,2\n"), ("b.csv", "sum,v\n1,2\n")].map(|(n, t)| {
        std::fs::write(dir.path().join(n), t).unwrap();
        dir.path().join(n)
    });
    let changed = |table: &str| {
        let profile = profile(&format!(r#"{{"version":1,"table":{table}}}"#));
        let report = run(&a, &b, &profile);
        report.sheets[0].values.as_ref().unwrap().header_changed
    };
    assert!(changed(r#"{"header":true}"#));
    assert!(!changed(r#"{"header":true,"aliases":[["sum","sum"]]}"#));
}

#[test]
fn records_without_a_key_are_lined_up() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/measurements");
    let [a, b] = ["lab-left.xlsx", "lab-right.xlsx"].map(|f| samples.join(f));
    let report = run(&a, &b, &TableProfile::default());
    let readings = &report.sheets[0];
    let values = readings.values.as_ref().unwrap();
    assert_eq!((values.added, values.removed), (1, 0));
    let changed = &readings.formulas.as_ref().unwrap().changed;
    let left: Vec<_> = changed.iter().map(|c| c.place()).collect();
    // D3 has another formula, D4 another result and D5 none any more.
    assert_eq!(left, [2, 3, 4].map(|row| Some((0, (row, 3)))));

    let dir = tempfile::tempdir().unwrap();
    let [a, b] = [
        ("a.csv", "x,1\ny,2\nz,3\n"),
        ("b.csv", "x,1\nnew,9\ny,2\nz,4\n"),
    ]
    .map(|(n, t)| {
        std::fs::write(dir.path().join(n), t).unwrap();
        dir.path().join(n)
    });
    let report = run(&a, &b, &TableProfile::default());
    let counts = report.sheets[0].values.as_ref().unwrap();
    assert_eq!((counts.identical, counts.modified, counts.added), (2, 1, 1));
}

/// Formulas that nothing has calculated hold no value, so the table ends before them.
#[test]
fn formulas_without_any_result_are_compared() {
    let dir = tempfile::tempdir().unwrap();
    let book = |name: &str, first: &str, formulas: [&str; 2]| {
        let head = match first {
            "" => row(&[text("A1", "x")]),
            _ => row(&[text("A1", first), text("B1", "x")]),
        };
        let rows = (0..2).map(|i| {
            let r = i + 2;
            let at = if first.is_empty() {
                ["A", "B"]
            } else {
                ["B", "C"]
            };
            let mut cells = Vec::new();
            if !first.is_empty() {
                cells.push(text(&format!("A{r}"), first));
            }
            cells.push(number(&format!("{}{r}", at[0]), 0, "7"));
            let place = format!("{}{r}", at[1]);
            cells.push(formula(&place, &format!("<f>{}</f>", formulas[i]), ""));
            row(&cells)
        });
        let rows = head + &rows.collect::<String>();
        workbook(dir.path(), name, &[("S", &rows, "")], "")
    };
    let a = book("a.xlsx", "", ["A2*2", "A3*2"]);
    let b = book("b.xlsx", "", ["A2*3", "A3*2"]);
    let plain = profile(r#"{"version":1,"table":{"header":true}}"#);
    let found = run(&a, &b, &plain);
    assert_eq!(found.outcome, Outcome::Different);
    let formulas = found.sheets[0].formulas.as_ref().unwrap();
    assert_eq!((formulas.same, formulas.changed.len()), (1, 1));
    assert_eq!(formulas.changed[0].kind, FormulaKind::FormulaOnly);
    assert_eq!(formulas.changed[0].uncertain, [Uncertain::NoResult]);
    assert_eq!(run(&a, &a, &plain).outcome, Outcome::Identical);
    // Where one side has a column more, by name the last ones still belong together.
    let c = book("c.xlsx", "new", ["B2*2", "B3*2"]);
    let named = profile(r#"{"version":1,"table":{"header":true,"columns":"name"}}"#);
    let found = run(&a, &c, &named);
    let formulas = found.sheets[0].formulas.as_ref().unwrap();
    assert_eq!(formulas.changed.len(), 0, "{:?}", formulas.changed);
    // By place, the formula stands where the other side has a number.
    let found = run(&a, &c, &plain);
    let formulas = found.sheets[0].formulas.as_ref().unwrap();
    assert_eq!(formulas.count, [2, 2]);
    assert!(formulas.changed.len() >= 2, "{:?}", formulas.changed);
}

/// A result that is there and empty is none, unless the formula makes text.
#[test]
fn an_empty_result_is_told_from_an_empty_text() {
    let dir = tempfile::tempdir().unwrap();
    let book = |name: &str, kind: &str, value: &str| {
        let cell = format!(r#"<c r="B1"{kind}><f>A1</f>{value}</c>"#);
        let rows = row(&[number("A1", 0, "1"), cell]);
        workbook(dir.path(), name, &[("S", &rows, "")], "")
    };
    let empty = book("a.xlsx", "", "<v/>");
    let words = book("b.xlsx", r#" t="str""#, "<v></v>");
    let plain = profile(r#"{"version":1,"table":{"header":false}}"#);
    let count = |path: &Path| {
        let found = run(path, path, &plain);
        found.sheets[0].formulas.as_ref().unwrap().without_result
    };
    assert_eq!(count(&empty), [1, 1]);
    assert_eq!(count(&words), [0, 0]);
}

/// A column that one side alone has cannot be compared, so the files are not the same, unless
/// the profile leaves it out.
#[test]
fn columns_of_one_side_are_a_difference() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let a = file("a.csv", "id,v,,\n1,2,,x\n");
    let b = file("b.csv", "id,v,,,w\n1,2,,x,3\n");
    let renamed = file("c.csv", "id,volt,,\n1,2,,x\n");
    let by_name = |rules: &str| {
        let more = format!(
            r#"{{"version":1,"table":{{"header":true,"keys":[{{"name":"id"}}],"columns":"name"{rules}}}}}"#
        );
        profile(&more)
    };
    let unpaired = |a: &Path, b: &Path, rules: &str| {
        let found = run(a, b, &by_name(rules));
        let values = found.sheets[0].values.as_ref().unwrap();
        (found.outcome, values.unpaired_columns.clone())
    };
    let none = || [vec![], vec![]];
    assert_eq!(unpaired(&a, &a, ""), (Outcome::Identical, none()));
    let w = [vec![], vec!["w".to_owned()]];
    assert_eq!(unpaired(&a, &b, ""), (Outcome::Different, w));
    let ignored = r#","rules":[{"column":"w","as":"ignore"}]"#;
    assert_eq!(unpaired(&a, &b, ignored).1, none());
    let both = [vec!["v".to_owned()], vec!["volt".to_owned()]];
    assert_eq!(unpaired(&a, &renamed, ""), (Outcome::Different, both));
}

/// What a rule says of a column is said of the results and formats in it too.
#[test]
fn formulas_and_formats_follow_the_rule_of_their_column() {
    let dir = tempfile::tempdir().unwrap();
    let book = |name: &str, style: usize, f: &str, value: &str| {
        let formula = format!(r#"<c r="B2" s="{style}"><f>{f}</f><v>{value}</v></c>"#);
        let rows = row(&[text("A1", "id"), text("B1", "v")]) + &row(&[text("A2", "a"), formula]);
        workbook(dir.path(), name, &[("S", &rows, "")], "")
    };
    let a = book("a.xlsx", 0, "1+1", "2.00");
    let found = |b: &Path, rule: &str| {
        let profile = profile(&format!(
            r#"{{"version":1,"table":{{"header":true,"keys":[{{"name":"id"}}],"rules":[{rule}]}},
                "workbook":{{"formats":true}}}}"#
        ));
        let report = run(&a, b, &profile);
        let sheet = &report.sheets[0];
        let formulas = sheet.formulas.as_ref().unwrap().changed.iter();
        let kinds: Vec<FormulaKind> = formulas.map(|f| f.kind).collect();
        (
            report.outcome,
            kinds,
            sheet.formats.as_ref().unwrap().changed.len(),
        )
    };
    let near = r#"{"column":"v","as":"number","absolute":0.1}"#;
    let b = book("b.xlsx", 0, "1+1", "2.05");
    assert_eq!(found(&b, near), (Outcome::Identical, vec![], 0));
    let value = (Outcome::Different, vec![FormulaKind::ValueOnly], 0);
    assert_eq!(
        found(&b, r#"{"column":"v","as":"number","absolute":0.01}"#),
        value
    );
    let c = book("c.xlsx", 2, "2*1", "2.05");
    let formula = (Outcome::Different, vec![FormulaKind::FormulaOnly], 1);
    assert_eq!(found(&c, near), formula);
    // Nothing of a column that is ignored is a difference.
    let ignored = r#"{"column":"v","as":"ignore"}"#;
    assert_eq!(found(&c, ignored), (Outcome::Identical, vec![], 0));
}

/// A sheet that is listed but not in the file was not compared.
#[test]
fn a_sheet_that_is_not_in_the_file_leaves_the_outcome_open() {
    let dir = tempfile::tempdir().unwrap();
    let rows = row(&[text("A1", "t")]);
    let whole = workbook(
        dir.path(),
        "a.xlsx",
        &[("S", &rows, ""), ("T", &rows, "")],
        "",
    );
    // The same workbook without its second sheet.
    let cut = dir.path().join("b.xlsx");
    let mut from = zip::ZipArchive::new(std::fs::File::open(&whole).unwrap()).unwrap();
    let mut to = zip::ZipWriter::new(std::fs::File::create(&cut).unwrap());
    for i in 0..from.len() {
        let entry = from.by_index(i).unwrap();
        if entry.name().unwrap() != "xl/worksheets/s2.xml" {
            to.raw_copy_file(entry).unwrap();
        }
    }
    to.finish().unwrap();
    let report = run(&cut, &cut, &profile(r#"{"version":1}"#));
    assert_eq!(report.outcome, Outcome::Incomplete);
    assert!(
        report.notes[0].contains("left workbook lists a sheet \"T\""),
        "{:?}",
        report.notes
    );
}

/// The tolerance for text is not one for tables, whose rules say it for each column.
#[test]
fn the_tolerance_of_the_text_options_is_not_used() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [("a.csv", "id,v\n1,2.0\n"), ("b.csv", "id,v\n1,2.4\n")].map(|(name, text)| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    });
    let options = DiffOptions {
        numeric_tolerance_enabled: true,
        numeric_tolerance: 1.0,
        ..DiffOptions::default()
    };
    let rule = r#"{"version":1,"table":{"header":true,"keys":[{"name":"id"}],"rules":[{"column":"v","as":"number","absolute":0.1}]}}"#;
    let found = compare([&paths[0], &paths[1]], &profile(rule), &options).unwrap();
    assert_eq!(found.outcome, Outcome::Different);
}

/// What the format of a cell does not show, where an array formula or a data table goes, and
/// merged cells far from all others are parts of a sheet too.
#[test]
fn what_a_sheet_does_not_show_is_compared() {
    let dir = tempfile::tempdir().unwrap();
    let outcome = |sheets: [(&str, &str); 2]| {
        let paths = [0, 1].map(|i| {
            let (rows, after) = sheets[i];
            workbook(dir.path(), &format!("{i}.xlsx"), &[("S", rows, after)], "")
        });
        run(&paths[0], &paths[1], &TableProfile::default()).outcome
    };
    let rows = |cell: String| row(&[number("A1", 0, "1"), cell]);
    let array = |range: &str| {
        let f = format!(r#"<f t="array" ref="{range}">A1*2</f>"#);
        rows(formula("B1", &f, "2"))
    };
    let table = |inputs: &str| {
        let f = format!(r#"<f t="dataTable" ref="B1:B3" {inputs}/>"#);
        rows(formula("B1", &f, "2"))
    };
    let date = |value: &str| rows(number("B1", 1, value));
    let plain = rows(number("B1", 0, "2"));
    for (a, b) in [
        (date("45000.25"), date("45000.75")),
        (date("45000"), date("45000.000001")),
        (array("B1:B3"), array("B1:B1")),
        (table(r#"r1="D1""#), table(r#"r1="E9""#)),
        (table(r#"r1="D1""#), table(r#"r1="D1" dtr="1""#)),
        (
            table(r#"r1="D1" dt2D="1" r2="E1""#),
            table(r#"r1="D1" dt2D="1" r2="E2""#),
        ),
    ] {
        assert_eq!(outcome([(&a, ""), (&b, "")]), Outcome::Different, "{a} {b}");
        assert_eq!(outcome([(&a, ""), (&a, "")]), Outcome::Identical, "{a}");
    }
    for far in ["A20000:B20001", "ZZ1:AAB2"] {
        let merged = format!(r#"<mergeCells><mergeCell ref="{far}"/></mergeCells>"#);
        assert_eq!(
            outcome([(&plain, ""), (&plain, &merged)]),
            Outcome::Different,
            "{far}"
        );
        assert_eq!(
            outcome([(&plain, &merged), (&plain, &merged)]),
            Outcome::Identical
        );
    }
}

/// Tables compared in parts are told the same of settings that have no effect.
#[test]
fn settings_for_a_sheet_that_is_not_there_are_told_however_a_table_is_compared() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("a.csv");
    std::fs::write(&csv, "id,n\n1,2\n").unwrap();
    let profile = profile(
        r##"{"version":1,"table":{"header":true,"keys":[{"name":"id"}]},"sheets":{"Data":{},"":{"keys":[{"index":0}]}}}"##,
    );
    let whole = run(&csv, &csv, &profile);
    assert_eq!(whole.notes.len(), 1, "{:?}", whole.notes);
    assert!(whole.notes[0].contains("no sheet \"Data\""));
    let parts = compare_in_parts([&csv, &csv], &profile, &DiffOptions::default()).unwrap();
    assert_eq!(parts.notes, whole.notes);
    assert_eq!(parts.outcome, whole.outcome);
}

/// Files of which the profile leaves out all that there is are not called the same.
#[test]
fn a_file_of_values_is_not_compared_without_them() {
    let dir = tempfile::tempdir().unwrap();
    let book = workbook(
        dir.path(),
        "a.xlsx",
        &[("S", &row(&[number("A1", 0, "1")]), "")],
        "",
    );
    let csv = dir.path().join("a.csv");
    std::fs::write(&csv, "1,99\n").unwrap();
    let profile: TableProfile =
        serde_json::from_str(r#"{"version":1,"workbook":{"values":false}}"#).unwrap();
    let report = run(&csv, &book, &profile);
    assert_eq!(report.outcome, Outcome::Incomplete);
    assert!(
        report.notes[0].contains("only values"),
        "{:?}",
        report.notes
    );
    assert_eq!(run(&book, &book, &profile).outcome, Outcome::Identical);
}
