//! Tests of the JSON Schema checker.
use super::profile::SchemaRule;
use super::schema::{check, Schema, Status, Validation};
use super::Format;

fn on(schema: &str, text: &str) -> Validation {
    let schema = Schema::parse(schema).unwrap_or_else(|e| panic!("{schema}: {e:#}"));
    schema.validate(text, Format::Json).unwrap()
}

#[track_caller]
fn holds(schema: &str, valid: &[&str], invalid: &[&str]) {
    for (texts, status) in [(valid, Status::Valid), (invalid, Status::Invalid)] {
        for text in texts {
            let v = on(schema, text);
            assert_eq!(v.status, status, "{schema} on {text}: {v:?}");
        }
    }
}

#[test]
fn types_and_values() {
    holds(
        r#"{"type":"integer"}"#,
        &["1", "1.0", "-0", "1e3", "12345678901234567890"],
        &["1.5", "\"1\"", "null", "true"],
    );
    holds(
        r#"{"type":["string","null"]}"#,
        &["\"\"", "null"],
        &["0", "[]"],
    );
    holds(
        r#"{"enum":[1,"a",null,{"k":[1,2]}]}"#,
        &["1.0", "\"a\"", "null", r#"{"k":[1,2]}"#],
        &["2", r#"{"k":[2,1]}"#, "false"],
    );
    holds(
        r#"{"const":{"a":1,"b":2}}"#,
        &[r#"{"b":2,"a":1}"#],
        &[r#"{"a":1}"#],
    );
    holds("true", &["1", "{}"], &[]);
    holds("false", &[], &["1", "{}"]);
}

#[test]
fn numbers_are_compared_exactly() {
    holds(
        r#"{"minimum":0.1,"exclusiveMaximum":0.3}"#,
        &["0.1", "0.29999999999999999999"],
        &["0.09999999999999999999", "0.3"],
    );
    holds(
        r#"{"multipleOf":0.01}"#,
        &["0.07", "1.1", "-3", "0", "1e3"],
        &["0.075"],
    );
    holds(
        r#"{"maximum":9007199254740992}"#,
        &["9007199254740992"],
        &["9007199254740993"],
    );
    // What does not look at a value of another type is met by it.
    holds(
        r#"{"minimum":5,"minLength":5,"minItems":5,"required":["a"]}"#,
        &["null", "true", "5"],
        &["4", "\"a\"", "[]", "{}"],
    );
}

#[test]
fn texts() {
    // By characters, not by bytes or UTF-16 units.
    holds(
        r#"{"minLength":2,"maxLength":2}"#,
        &["\"ab\"", "\"\u{1f600}é\"", "\"\\ud83d\\ude00a\""],
        &["\"a\"", "\"abc\""],
    );
    // Found anywhere, as in JavaScript.
    holds(
        r#"{"pattern":"^v\\d+"}"#,
        &["\"v1\"", "\"v12-x\"", "7"],
        &["\"av1\"", "\"v\u{0663}\""],
    );
    holds(
        r#"{"pattern":"[[\\w&&-]$"}"#,
        &["\"[\"", "\"&\"", "\"-\"", "\"_\""],
        &["\"]\"", "\"é\""],
    );
}

#[test]
fn objects() {
    let schema = r##"{
        "properties": {"id": {"type": "integer"}, "a/b~": {"type": "string"}},
        "patternProperties": {"^x-": {"type": "string"}},
        "additionalProperties": false,
        "required": ["id"],
        "maxProperties": 3
    }"##;
    holds(
        schema,
        &[r#"{"id":1}"#, r#"{"id":1,"x-a":"","a/b~":""}"#],
        &[
            "{}",
            r#"{"id":1,"b":2}"#,
            r#"{"id":1,"x-a":2}"#,
            r#"{"id":1,"x-a":"","x-b":"","x-c":""}"#,
        ],
    );
    let v = on(schema, "{\n\"id\": 1,\n\"a/b~\": 7,\n\"other\": null}");
    let found: Vec<_> = v
        .findings
        .iter()
        .map(|f| (f.path.as_str(), f.line, f.schema_path.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            (r#"$["a/b~"]"#, 3, "#/properties/a~1b~0/type"),
            (r#"$["other"]"#, 4, "#/additionalProperties"),
        ]
    );
    assert_eq!(v.findings[0].message, "expected string, found number");
    holds(
        r#"{"propertyNames":{"maxLength":2}}"#,
        &["{}", r#"{"ab":1}"#],
        &[r#"{"abc":1}"#],
    );
    holds(
        r#"{"dependentRequired":{"a":["b"]}}"#,
        &["{}", r#"{"b":1}"#, r#"{"a":1,"b":1}"#],
        &[r#"{"a":1}"#],
    );
    holds(
        r#"{"dependencies":{"a":["b"],"c":{"minProperties":2}}}"#,
        &["{}", r#"{"a":1,"b":1}"#],
        &[r#"{"a":1}"#, r#"{"c":1}"#],
    );
    holds(
        r#"{"dependentSchemas":{"c":{"minProperties":2}}}"#,
        &[r#"{"c":1,"d":1}"#],
        &[r#"{"c":1}"#],
    );
}

#[test]
fn arrays() {
    holds(
        r#"{"items":{"type":"integer"},"uniqueItems":true}"#,
        &["[]", "[1,2]"],
        &["[1,\"a\"]", "[1,1.0]", r#"[1,2,1]"#],
    );
    holds(
        r#"{"uniqueItems":true}"#,
        &[r#"[1,true,[1],{"a":1}]"#],
        &[r#"[{"a":1,"b":2},{"b":2,"a":1}]"#],
    );
    holds(
        r#"{"prefixItems":[{"type":"string"}],"items":false}"#,
        &["[]", "[\"a\"]"],
        &["[1]", "[\"a\",1]"],
    );
    holds(
        r#"{"items":[{"type":"string"}],"additionalItems":{"type":"null"}}"#,
        &["[\"a\"]", "[\"a\",null]"],
        &["[1]", "[\"a\",1]"],
    );
    holds(
        r#"{"contains":{"type":"null"}}"#,
        &["[1,null]"],
        &["[]", "[1]"],
    );
    holds(
        r#"{"contains":{"type":"null"},"minContains":0,"maxContains":1}"#,
        &["[]", "[null]"],
        &["[null,null]"],
    );
}

#[test]
fn schemas_of_schemas() {
    holds(
        r#"{"allOf":[{"minimum":1},{"maximum":3}]}"#,
        &["2"],
        &["0", "4"],
    );
    holds(
        r#"{"anyOf":[{"type":"null"},{"minimum":3}]}"#,
        &["null", "3"],
        &["2"],
    );
    holds(
        r#"{"oneOf":[{"multipleOf":2},{"multipleOf":3}]}"#,
        &["2", "9"],
        &["6", "7"],
    );
    holds(r#"{"not":{"type":"null"}}"#, &["1"], &["null"]);
    let conditional = r#"{"if":{"properties":{"kind":{"const":"a"}},"required":["kind"]},"then":{"required":["x"]},"else":{"required":["y"]}}"#;
    holds(
        conditional,
        &[r#"{"kind":"a","x":1}"#, r#"{"y":1}"#],
        &[r#"{"kind":"a","y":1}"#, r#"{"x":1}"#],
    );
}

#[test]
fn references_stay_in_the_file() {
    let tree = r##"{"$ref":"#/$defs/node","$defs":{"node":{"properties":{"next":{"$ref":"#/$defs/node"},"v":{"type":"integer"}},"required":["v"]}}}"##;
    holds(
        tree,
        &[r#"{"v":1,"next":{"v":2}}"#],
        &[r#"{"v":1,"next":{"v":2,"next":{}}}"#],
    );
    holds(
        r##"{"$defs":{"a b":{"$anchor":"n","type":"null"}},"items":{"$ref":"#n"},"properties":{"x":{"$ref":"#/$defs/a%20b"}}}"##,
        &["[null]", r#"{"x":null}"#],
        &["[1]", r#"{"x":1}"#],
    );
    holds(
        r##"{"$id":"https://example.com/s.json","$defs":{"n":{"type":"null"}},"items":{"$ref":"https://example.com/s.json#/$defs/n"}}"##,
        &["[null]"],
        &["[1]"],
    );
    // Beside a reference, other keywords count from draft 2019-09 on only.
    let with = |draft: &str| {
        format!(
            r##"{{"$schema":"{draft}","definitions":{{"any":true}},"items":{{"$ref":"#/definitions/any","type":"null"}}}}"##
        )
    };
    holds(
        &with("http://json-schema.org/draft-07/schema#"),
        &["[1]"],
        &[],
    );
    holds(
        &with("https://json-schema.org/draft/2020-12/schema"),
        &["[null]"],
        &["[1]"],
    );
}

#[test]
fn what_cannot_be_evaluated_is_never_valid() {
    for (schema, says) in [
        (
            r#"{"$ref":"https://example.com/s.json"}"#,
            "nothing is fetched",
        ),
        (r#"{"$ref":"other.json"}"#, "nothing is fetched"),
        (r##"{"$ref":"#/$defs/gone"}"##, "leads to nothing"),
        (
            r##"{"$ref":"#/title","title":"t"}"##,
            "does not lead to a schema",
        ),
        (r#"{"unevaluatedProperties":false}"#, "not supported"),
        (r##"{"$dynamicRef":"#x"}"##, "not supported"),
        (r#"{"pattern":"(?=a)b"}"#, "not supported"),
        (r#"{"patternProperties":{"(a)\\1":true}}"#, "not supported"),
        (r#"{"exclusiveMinimum":true,"minimum":1}"#, "draft 4"),
        (r#"{"$defs":{"a":{"$id":"b"}}}"#, "address of its own"),
    ] {
        let v = on(schema, "{}");
        assert_eq!(v.status, Status::Incomplete, "{schema}: {v:?}");
        assert!(
            v.not_checked.iter().any(|w| w.contains(says)),
            "{schema}: {v:?}"
        );
    }
    // What is invalid all the same is said to be.
    let v = on(r#"{"type":"array","unevaluatedItems":false}"#, "{}");
    assert_eq!((v.status, v.not_checked.len()), (Status::Invalid, 1));
    // A format, or a keyword of nobody's, is told and does not count.
    let v = on(
        r#"{"format":"email","x-mine":1,"properties":{"format":{"type":"string"}}}"#,
        "\"no\"",
    );
    assert_eq!((v.status, v.notes.len()), (Status::Valid, 2), "{v:?}");
}

/// What a reference leads to is looked at too, wherever in the file it is, and what cannot be
/// told is neither met nor not met.
#[test]
fn a_part_that_cannot_be_told_decides_nothing() {
    for (schema, text) in [
        // Properties called as keywords that hold values, not schemas.
        (
            r#"{"properties":{"default":{"$ref":"other.json"}}}"#,
            r#"{"default":1}"#,
        ),
        (
            r#"{"properties":{"enum":{"pattern":"(?=a)"}}}"#,
            r#"{"enum":"b"}"#,
        ),
        // A part of the file that holds no schemas by itself.
        (
            r##"{"$ref":"#/components/U","components":{"U":{"unevaluatedProperties":false}}}"##,
            r#"{"a":1}"#,
        ),
        (
            r##"{"$ref":"#/components/U","components":{"U":{"pattern":"(?=a)b"}}}"##,
            "\"a\"",
        ),
        // An unknown alternative does not make two of one, nor none of any.
        (
            r#"{"oneOf":[{"$ref":"cat.json"},{"$ref":"dog.json"}]}"#,
            "1",
        ),
        (r#"{"oneOf":[{"type":"number"},{"$ref":"dog.json"}]}"#, "1"),
        (r#"{"anyOf":[{"type":"null"},{"$ref":"dog.json"}]}"#, "1"),
        (r#"{"not":{"$ref":"x.json"}}"#, "1"),
        (r#"{"if":{"$ref":"x.json"},"then":false,"else":false}"#, "1"),
        (r#"{"contains":{"$ref":"x.json"},"maxContains":1}"#, "[1,2]"),
        (
            r#"{"patternProperties":{"(?=a)":true},"additionalProperties":false}"#,
            r#"{"a":1}"#,
        ),
        // References go by the address of the schema they are in.
        (
            r##"{"properties":{"a":{"$id":"http://h/x","$ref":"#/$defs/t"}},"$defs":{"t":false}}"##,
            r#"{"a":1}"#,
        ),
    ] {
        let v = on(schema, text);
        assert_eq!(v.status, Status::Incomplete, "{schema}: {v:?}");
        assert!(
            !v.not_checked.is_empty() && v.findings.is_empty(),
            "{schema}: {v:?}"
        );
    }
    // One that is not met, whatever the unknown part says.
    for (schema, text) in [
        (r#"{"oneOf":[true,true,{"$ref":"x.json"}]}"#, "1"),
        (r#"{"not":{"anyOf":[true,{"$ref":"x.json"}]}}"#, "1"),
        (r#"{"contains":{"$ref":"x.json"},"minContains":3}"#, "[1,2]"),
        (r#"{"allOf":[{"$ref":"x.json"},{"type":"null"}]}"#, "1"),
    ] {
        assert_eq!(on(schema, text).status, Status::Invalid, "{schema}");
    }
    // A malformed schema is refused wherever a reference finds it, and an anchor is found there.
    let bad = r##"{"$ref":"#/components/U","components":{"U":{"minimum":"5"}}}"##;
    assert_eq!(
        Schema::parse(bad).err().map(|e| e.to_string()),
        Some("#/components/U/minimum is not a number".into())
    );
    holds(
        r##"{"allOf":[{"$ref":"#u"},{"$ref":"#/components/U"}],"components":{"U":{"$anchor":"u","maximum":5}}}"##,
        &["5"],
        &["6"],
    );
}

/// The limit is about the time a check takes, not only about how many schemas it applies.
#[test]
fn costly_keywords_stop_too() {
    let list = |n: usize, item: &str| vec![item; n].join(",");
    let long = format!("\"{}\"", "a".repeat(2_000_000));
    let items = format!("[{}]", list(90_000, "1"));
    let names = |n: usize| {
        (0..n)
            .map(|i| format!("\"n{i}\""))
            .collect::<Vec<_>>()
            .join(",")
    };
    let patterns: Vec<_> = (0..9_000).map(|i| format!("\"^x{i}$\":true")).collect();
    let members: Vec<_> = (0..30_000).map(|i| format!("\"m{i}\":1")).collect();
    let cases = [
        (
            format!(r#"{{"allOf":[{}]}}"#, list(45_000, r#"{"const":0}"#)),
            &items,
        ),
        (
            format!(
                r#"{{"allOf":[{}]}}"#,
                list(45_000, r#"{"uniqueItems":true}"#)
            ),
            &items,
        ),
        (
            format!(r#"{{"allOf":[{}]}}"#, list(45_000, r#"{"pattern":"b"}"#)),
            &long,
        ),
        (
            format!(r#"{{"items":{{"required":[{}]}}}}"#, names(90_000)),
            &format!("[{}]", list(40_000, "{}")),
        ),
        (
            format!(r#"{{"patternProperties":{{{}}}}}"#, patterns.join(",")),
            &format!("{{{}}}", members.join(",")),
        ),
    ];
    // Beside each other: each takes a few seconds in a build for tests, and more on a busy machine.
    std::thread::scope(|scope| {
        for (schema, text) in &cases {
            scope.spawn(move || {
                let began = std::time::Instant::now();
                let v = on(schema, text);
                assert!(
                    v.not_checked.iter().any(|w| w.contains("too long")),
                    "{:?}",
                    v.status
                );
                assert!(
                    began.elapsed().as_secs() < 180,
                    "{:.60}: {:?}",
                    schema,
                    began.elapsed()
                );
            });
        }
    });
}

#[test]
fn a_date_of_toml_is_the_text_it_is_written_as() {
    let schema = Schema::parse(r#"{"properties":{"d":{"enum":["2026-01-02"]}}}"#).unwrap();
    let on = |text: &str| schema.validate(text, Format::Toml).unwrap().status;
    assert_eq!(on("d = 2026-01-02"), Status::Valid);
    assert_eq!(on("d = 2026-01-03"), Status::Invalid);
}

#[test]
fn endless_and_deep_schemas_stop() {
    let v = on(r##"{"$ref":"#"}"##, "1");
    assert!(
        v.status == Status::Incomplete && v.not_checked[0].contains("back to itself"),
        "{v:?}"
    );
    let v = on(
        r##"{"$defs":{"a":{"anyOf":[{"$ref":"#/$defs/b"}]},"b":{"not":{"$ref":"#/$defs/a"}}},"$ref":"#/$defs/a"}"##,
        "1",
    );
    assert_eq!(v.status, Status::Incomplete, "{v:?}");
    // Every level doubles the work.
    let mut defs = vec![r#""d0":{"type":"null"}"#.to_owned()];
    for n in 1..40 {
        let below = format!(r##"{{"$ref":"#/$defs/d{}"}}"##, n - 1);
        defs.push(format!(r#""d{n}":{{"anyOf":[{below},{below}]}}"#));
    }
    let schema = format!(
        r##"{{"$defs":{{{}}},"$ref":"#/$defs/d39"}}"##,
        defs.join(",")
    );
    let began = std::time::Instant::now();
    let v = on(&schema, "1");
    assert!(
        v.status == Status::Incomplete && v.not_checked[0].contains("too long"),
        "{v:?}"
    );
    assert!(began.elapsed().as_secs() < 60);
    // A nested schema as deep as the reader takes it, and beyond.
    let nested = |n: usize| format!("{}true{}", r#"{"not":"#.repeat(n), "}".repeat(n));
    assert_eq!(on(&nested(60), "1").status, Status::Valid);
    assert!(Schema::parse(&nested(100_000)).is_err());
}

#[test]
fn what_is_no_schema_is_refused() {
    for (text, says) in [
        ("[]", "an object, true or false"),
        ("{", ""),
        (r#"{"type":"int"}"#, "#/type"),
        (r#"{"type":[]}"#, "#/type"),
        (r#"{"properties":[]}"#, "#/properties"),
        (r#"{"properties":{"a":1}}"#, "#/properties/a"),
        (r#"{"items":3}"#, "#/items"),
        (r#"{"required":"a"}"#, "#/required"),
        (r#"{"required":[1]}"#, "#/required"),
        (r#"{"minimum":"1"}"#, "#/minimum"),
        // More than can be calculated with, so nothing would ever be past it.
        (r#"{"minimum":1e99999999999999999999}"#, "#/minimum"),
        (
            r#"{"exclusiveMaximum":1e99999999999999999999}"#,
            "#/exclusiveMaximum",
        ),
        (r#"{"multipleOf":0}"#, "#/multipleOf"),
        (r#"{"minLength":-1}"#, "#/minLength"),
        (r#"{"maxItems":1.5}"#, "#/maxItems"),
        (r#"{"allOf":[]}"#, "#/allOf"),
        (r#"{"anyOf":{"type":"null"}}"#, "#/anyOf"),
        (r#"{"type":"null","type":"object"}"#, "uplicate"),
    ] {
        let e = Schema::parse(text)
            .err()
            .unwrap_or_else(|| panic!("{text} was taken"));
        assert!(format!("{e:#}").contains(says), "{text}: {e:#}");
    }
}

#[test]
fn yaml_and_toml_are_checked_by_their_values() {
    let schema = Schema::parse(
        r#"{"properties":{"port":{"type":"integer","maximum":65535},"day":{"type":"string","pattern":"^\\d{4}-"},"on":{"type":"boolean"}},"required":["port"]}"#,
    )
    .unwrap();
    let on = |text: &str, format| schema.validate(text, format).unwrap();
    let toml = on("day = 2024-05-01\non = true\nport = 80_80\n", Format::Toml);
    assert_eq!(toml.status, Status::Valid, "{toml:?}");
    let toml = on("on = \"yes\"\nport = 70000\n", Format::Toml);
    let lines: Vec<_> = toml.findings.iter().map(|f| f.line).collect();
    assert_eq!(
        (toml.status, lines),
        (Status::Invalid, vec![1, 2]),
        "{toml:?}"
    );
    assert_eq!(
        on("port: 8080\non: true\n", Format::Yaml).status,
        Status::Valid
    );
    // Numbers that JSON does not have are not taken for some that it has.
    assert_eq!(on("port: .inf\n", Format::Yaml).status, Status::Invalid);
    assert_eq!(on("port = nan\n", Format::Toml).status, Status::Invalid);
    assert_eq!(on("port = 0x50\n", Format::Toml).status, Status::Valid);
    assert_eq!(on("<a/>", Format::Xml).status, Status::Incomplete);
}

#[test]
fn reports_name_each_file_and_a_schema_that_is_not_there() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("s.json");
    let rule = SchemaRule {
        format: None,
        file: file.clone(),
        required: false,
    };
    let files = [("left", "1"), ("right", "\"a\""), ("other", "{")];
    let report = check(&rule, &files, Format::Json);
    assert_eq!(report.status(), Status::NoSchema);
    std::fs::write(&file, r#"{"type":"integer"}"#).unwrap();
    let report = check(&rule, &files, Format::Json);
    let found: Vec<_> = report
        .files
        .iter()
        .map(|f| (f.name.as_str(), f.validation.status))
        .collect();
    assert_eq!(
        found,
        [
            ("left", Status::Valid),
            ("right", Status::Invalid),
            ("other", Status::Incomplete)
        ]
    );
    assert_eq!(report.status(), Status::Invalid);
    assert_eq!(
        report.files[1].validation.first().unwrap(),
        "$ (1): expected integer, found string"
    );
    std::fs::write(&file, "[]").unwrap();
    assert_eq!(
        check(&rule, &files, Format::Json).status(),
        Status::NoSchema
    );
}

/// Damaged schemas and files are refused or checked, and never stop the program.
#[test]
fn damaged_input_never_panics() {
    let schema = r##"{"$ref":"#/$defs/a","$defs":{"a":{"type":["object","array"],"properties":{"é":{"pattern":"^[\\w-]+$","minLength":2}},"items":{"multipleOf":0.5}}}}"##;
    let text = r#"{"é":"ab","k":[1.5,{"é":""}]}"#;
    let mut seed = 7u32;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 8) as usize % n
    };
    for _ in 0..3000 {
        let mut both = [schema.as_bytes().to_vec(), text.as_bytes().to_vec()];
        let which = next(2);
        for _ in 0..1 + next(3) {
            let at = next(both[which].len());
            both[which][at] = b"{}[]\",:0a\\$#/"[next(13)];
        }
        let [schema, text] = both.map(|b| String::from_utf8_lossy(&b).into_owned());
        if let Ok(schema) = Schema::parse(&schema) {
            let _ = schema.validate(&text, Format::Json);
        }
    }
}

#[test]
fn a_finding_is_about_the_change_at_its_place_or_of_the_member_it_misses() {
    let schema =
        r#"{"required":["port"],"properties":{"net":{"properties":{"host":{"type":"string"}}}}}"#;
    let v = on(schema, r#"{"net":{"host":1},"portal":2}"#);
    let about = |change: &str| -> Vec<&str> {
        let found = v.findings.iter().filter(|f| f.is_about(change));
        found.map(|f| f.path.as_str()).collect()
    };
    let host = r#"$["net"]["host"]"#;
    assert_eq!(about(host), [host]);
    assert_eq!(about(r#"$["net"]"#), [host]);
    assert_eq!(about(r#"$["port"]"#), ["$"]);
    assert!(about(r#"$["portal"]"#).is_empty());
    assert!(about(r#"$["net"]["hosts"]"#).is_empty());
}
