use super::profile::{Profile, Rules};
use super::*;

fn with(profile: &str, a: &str, b: &str, format: Format) -> SemanticReport {
    let options = Options {
        array_key: None,
        profile: Some(Box::new(
            Profile::parse(profile).unwrap_or_else(|e| panic!("{profile}: {e:#}")),
        )),
    };
    let report = compare_with(a, b, format, &options);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    report
}

fn json(profile: &str, a: &str, b: &str) -> SemanticReport {
    with(profile, a, b, Format::Json)
}

fn paths(report: &SemanticReport) -> Vec<&str> {
    report.changes.iter().map(|c| c.path.as_str()).collect()
}

fn ignored(report: &SemanticReport) -> Vec<(&str, IgnoredReason)> {
    report
        .ignored
        .iter()
        .map(|i| (i.path.as_str(), i.reason))
        .collect()
}

#[test]
fn ignored_paths_leave_out_what_is_below_them_and_are_listed() {
    let a = r#"{"id":1,"meta":{"at":"t1","by":"x"},"items":[{"v":1,"at":"t1"},{"v":2,"at":"t1"}],"a.b":1}"#;
    let b = r#"{"id":1,"meta":{"at":"t2","by":"y"},"items":[{"v":1,"at":"t2"},{"v":3,"at":"t2"}],"a.b":2}"#;
    let r = json(r#"{"version":1,"ignore":["$..at","$['a.b']"]}"#, a, b);
    assert_eq!(paths(&r), [r#"$["items"][1]["v"]"#, r#"$["meta"]["by"]"#]);
    assert_eq!(r.ignored_count, 4);
    assert!(r.ignored.iter().all(|i| i.reason == IgnoredReason::Path));
    assert!(!r.identical());
    // Whole branches, one level only, and one place only.
    for (rule, left) in [
        ("$.meta", 4),
        ("$.*.at", 5),
        ("$.meta.*", 4),
        ("$.items[*].at", 4),
        ("$.items[0].at", 5),
        ("$.items[1]", 4),
        ("$..*.at", 3),
    ] {
        let r = json(&format!(r#"{{"version":1,"ignore":["{rule}"]}}"#), a, b);
        assert_eq!(r.changes.len(), left, "{rule}: {:?}", paths(&r));
    }
    // Equal but for what is ignored, which is not the same as equal.
    let r = json(r#"{"version":1,"ignore":["$.t"]}"#, r#"{"t":1}"#, "{}");
    assert!(r.identical() && r.ignored_count == 1);
    assert_eq!(ignored(&r), [(r#"$["t"]"#, IgnoredReason::Path)]);
    assert_eq!(r.ignored[0].kind, ChangeKind::Removed);
    assert!(r.notes.is_empty(), "{:?}", r.notes);
}

#[test]
fn rules_that_apply_to_nothing_are_noted() {
    let profile = r#"{"version":1,"ignore":["$.gone","$.same","/x"],
        "tolerances":[{"path":"$.same","absolute":1}]}"#;
    let r = json(profile, r#"{"same":1,"a":{"b":1}}"#, r#"{"same":1}"#);
    assert_eq!(r.changes.len(), 1);
    // `/x` is for XML, and the tolerance is never asked for a path that is ignored.
    let notes = r.notes.join("\n");
    assert!(notes.contains("$.gone") && !notes.contains("/x"), "{notes}");
    assert_eq!(r.notes.len(), 2, "{notes}");
    // A rule inside a part that is only on one side has something to apply to.
    let r = json(
        r#"{"version":1,"ignore":["$.a.b"]}"#,
        r#"{"a":{"b":1}}"#,
        "{}",
    );
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    assert_eq!(r.changes.len(), 1);
}

#[test]
fn tolerances_are_exact_at_their_limit() {
    let profile = r#"{"version":1,"tolerances":[
        {"path":"$..*","absolute":0.2},
        {"path":"$.share","relative":0.01},
        {"path":"$.exact","absolute":0}]}"#;
    let r = json(
        profile,
        r#"{"x":0.3,"y":0.3,"share":100,"zero":0,"exact":1,"text":"1","big":1e400,"n":null}"#,
        r#"{"x":0.1,"y":0.09,"share":99,"zero":0.2,"exact":1.1,"text":"1.1","big":1.1e400,"n":0}"#,
    );
    assert_eq!(
        paths(&r),
        [
            r#"$["big"]"#,
            r#"$["exact"]"#,
            r#"$["n"]"#,
            r#"$["text"]"#,
            r#"$["y"]"#
        ]
    );
    assert_eq!(r.ignored_count, 3);
    let share = r.ignored.iter().find(|i| i.path.contains("share")).unwrap();
    assert_eq!(
        (share.rule.as_str(), share.reason),
        ("$.share", IgnoredReason::Tolerance)
    );
    assert_eq!(
        (share.before.as_deref(), share.after.as_deref()),
        (Some("100"), Some("99"))
    );
}

#[test]
fn arrays_follow_the_last_rule_for_their_path() {
    let a = r#"{"tags":["a","b","b"],"steps":[1,2],"users":[{"id":1,"n":"x"},{"id":2,"n":"y"}]}"#;
    let b = r#"{"tags":["b","a","b"],"steps":[2,1],"users":[{"id":2,"n":"y"},{"id":1,"n":"z"}]}"#;
    let profile = r#"{"version":1,"arrays":[
        {"path":"$..*","order":"ignore"},
        {"path":"$.steps","order":"strict"},
        {"path":"$.users","key":"id"}]}"#;
    let r = json(profile, a, b);
    let found: Vec<_> = r
        .changes
        .iter()
        .map(|c| (c.path.as_str(), c.kind.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (r#"$["steps"][0]"#, ChangeKind::Modified),
            (r#"$["steps"][1]"#, ChangeKind::Modified),
            (r#"$["users"][1]"#, ChangeKind::Moved),
            (r#"$["users"][1]["n"]"#, ChangeKind::Modified),
        ]
    );
    assert_eq!(ignored(&r), [(r#"$["tags"]"#, IgnoredReason::Order)]);
}

/// The number of equal elements counts, though their order does not.
#[test]
fn an_array_without_order_is_a_set_with_repeats() {
    let set = r#"{"version":1,"arrays":[{"path":"$","order":"ignore"}]}"#;
    let kinds = |a: &str, b: &str| -> Vec<(ChangeKind, String)> {
        json(set, a, b)
            .changes
            .iter()
            .map(|c| (c.kind.clone(), c.path.clone()))
            .collect()
    };
    assert_eq!(kinds("[1,2,2,3]", "[2,3,2,1]"), []);
    assert_eq!(
        kinds("[1,2,2]", "[2,1]"),
        [(ChangeKind::Removed, "$[2]".into())]
    );
    assert_eq!(
        kinds("[1,2]", "[2,1,2]"),
        [(ChangeKind::Added, "$[2]".into())]
    );
    assert_eq!(
        kinds(r#"["a","b"]"#, r#"["c","b"]"#),
        [
            (ChangeKind::Added, "$[0]".into()),
            (ChangeKind::Removed, "$[0]".into())
        ]
    );
    assert_eq!(kinds("[]", "[]"), []);
    // Sets of sets, elements a tolerance makes equal, and ones equal but for an ignored path.
    let r = json(
        r#"{"version":1,"ignore":["$[*].at"],
            "arrays":[{"path":"$","order":"ignore"},{"path":"$[*].tags","order":"ignore"}],
            "tolerances":[{"path":"$[*].v","absolute":0.1}]}"#,
        r#"[{"v":1.0,"at":1,"tags":[1,2]},{"v":5,"at":2,"tags":[]}]"#,
        r#"[{"v":5.1,"at":8,"tags":[]},{"v":1.05,"at":9,"tags":[2,1]}]"#,
    );
    assert_eq!(r.changes.len(), 0, "{:?}", r.changes);
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    assert_eq!(r.ignored_count, 6);
}

/// Without order, the result is that of comparing sorted copies.
#[test]
fn unordered_arrays_agree_with_sorted_ones() {
    let mut seed = 77u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 16) % n
    };
    let set = r#"{"version":1,"arrays":[{"path":"$","order":"ignore"}]}"#;
    for _ in 0..500 {
        let mut list = || -> Vec<u32> { (0..next(8)).map(|_| next(4)).collect() };
        let (a, b) = (list(), list());
        let r = json(set, &format!("{a:?}"), &format!("{b:?}"));
        let count = |list: &[u32], v: u32| list.iter().filter(|x| **x == v).count();
        let apart: usize = (0..4).map(|v| count(&a, v).abs_diff(count(&b, v))).sum();
        assert_eq!(r.changes.len(), apart, "{a:?} {b:?}");
        assert!(r.changes.iter().all(|c| c.kind != ChangeKind::Moved));
    }
}

#[test]
fn xml_paths_know_namespaces_attributes_and_text() {
    let a = r#"<r xmlns:m="urn:m"><m:when>1</m:when><v ts="1" n="1.0">x</v><v ts="1">y</v></r>"#;
    // An element that is ignored moves none of its neighbors.
    let b = r#"<r xmlns:q="urn:m"><v ts="2" n="1.001">x</v><v ts="2">z</v><q:when>2</q:when></r>"#;
    let profile = r#"{"version":1,"ignore":["//p:when","/r/v/@ts","$.json.only"],
        "tolerances":[{"path":"//@n","absolute":0.01}],"namespaces":{"p":"urn:m"}}"#;
    let r = with(profile, a, b, Format::Xml);
    assert_eq!(paths(&r), ["$/root/node()[1]/node()[0]"], "{:?}", r.changes);
    assert_eq!(r.ignored_count, 4, "{:?}", r.ignored);
    // The same name in no namespace is another one.
    let plain = r#"{"version":1,"ignore":["//when","//v"]}"#;
    let r = with(plain, a, b, Format::Xml);
    assert_eq!(r.changes.len(), 1, "{:?}", r.changes);
    assert!(r.notes[0].contains("//when"), "{:?}", r.notes);
    let words = r#"{"version":1,"ignore":["//text()","//comment()"]}"#;
    let r = with(words, "<a>x<!--1--></a>", "<a>y<!--2--></a>", Format::Xml);
    assert!(r.identical() && r.ignored_count == 2, "{r:?}");
}

#[test]
fn yaml_and_toml_use_the_same_paths() {
    let profile = r#"{"version":1,"ignore":["$.build.date"],
        "tolerances":[{"path":"$.limits[*]","relative":0.1}]}"#;
    let yaml = |date: &str, limit: &str| format!("build:\n  date: {date}\nlimits: [{limit}, 5]\n");
    let r = with(profile, &yaml("a", "10"), &yaml("b", "9.5"), Format::Yaml);
    assert!(r.identical() && r.ignored_count == 2, "{r:?}");
    let toml = |date: &str, limit: &str| format!("limits = [{limit}, 5]\n[build]\ndate = {date}\n");
    let r = with(
        profile,
        &toml("2026-12-01", "10"),
        &toml("2026-12-22", "8.0"),
        Format::Toml,
    );
    assert_eq!(paths(&r), [r#"$["limits"][0]"#]);
}

#[test]
fn a_profile_that_cannot_be_used_says_why_and_where() {
    let error = |text: &str| match Profile::parse(text) {
        Ok(p) => panic!("{text}: {p:?}"),
        Err(e) => format!("{e:#}"),
    };
    let ignore = |path: &str| error(&format!(r#"{{"version":1,"ignore":[{path:?}]}}"#));
    for (path, says) in [
        ("a.b", "character 1: a path starts with"),
        ("$.a[", "character 5"),
        ("$.a[?(@.x)]", "character 5"),
        ("$.a[1:2]", "slices"),
        ("$.a[-1]", "from the end"),
        ("$.a[0,1]", "expected ]"),
        ("$.a-b", "quoted"),
        ("$a", "expected . or ["),
        ("$..", "expected a name"),
        ("$['a", "does not end"),
        ("$['\\q']", "escape"),
        ("$", "whole file"),
        ("/", "expected a name"),
        ("/a[1]", "predicates"),
        ("/x:a", "namespaces"),
        ("/@a/b", "only an element"),
        ("/a/text()/b", "only an element"),
    ] {
        let e = ignore(path);
        assert!(e.contains(says), "{path}: {e}");
    }
    let deep = format!("${}", ".a".repeat(64));
    assert!(ignore(&deep).contains("63 steps"));
    for (text, says) in [
        (r#"{"ignore":[]}"#, "version"),
        (r#"{"version":2,"later":1}"#, "newer"),
        (r#"{"version":1,"ignored":[]}"#, "unknown field"),
        (r#"{"version":1,"tolerances":[{"path":"$.a"}]}"#, "give"),
        (
            r#"{"version":1,"tolerances":[{"path":"$.a","absolute":-1}]}"#,
            "from 0",
        ),
        (
            r#"{"version":1,"arrays":[{"path":"$.a","key":"id","order":"strict"}]}"#,
            "not both",
        ),
        (
            r#"{"version":1,"arrays":[{"path":"$.a","key":""}]}"#,
            "empty",
        ),
        (
            r#"{"version":1,"arrays":[{"path":"/a","key":"id"}]}"#,
            "XML has no arrays",
        ),
    ] {
        let e = error(text);
        assert!(e.contains(says), "{text}: {e}");
    }
    // One that gets past that, such as from a rules file, still fails the comparison.
    let options = Options {
        array_key: None,
        profile: Some(Box::new(Profile {
            ignore: vec!["$.a[".into()],
            ..Default::default()
        })),
    };
    let r = compare_with("{}", "{}", Format::Json, &options);
    assert!(!r.identical() && r.errors[0].starts_with("Semantic profile: "));
}

#[test]
fn quoted_names_reach_any_member() {
    for (path, name) in [
        (r#"$["a b"]"#, "a b"),
        (r#"$['it\'s']"#, "it's"),
        (r#"$['\u0041\n']"#, "A\n"),
        ("$.名稱", "名稱"),
        (r#"$['\\"']"#, "\\\""),
        ("$['']", ""),
    ] {
        let profile = serde_json::json!({"version": 1, "ignore": [path]}).to_string();
        let doc = |v: u8| serde_json::json!({ name: v }).to_string();
        let r = json(&profile, &doc(1), &doc(2));
        assert!(r.identical() && r.ignored_count == 1, "{path}: {r:?}");
    }
}

/// A profile without rules, and rules for nothing, change no result.
#[test]
fn rules_that_do_not_apply_change_nothing() {
    let a = r#"{"a":[1,2,3],"b":{"c":[{"id":1},{"id":2}]},"d":null}"#;
    let b = r#"{"a":[3,1,2],"b":{"c":[{"id":2},{"id":1},{"id":3}]}}"#;
    let plain = compare(a, b, Format::Json);
    for profile in [
        r#"{"version":1}"#,
        r#"{"version":1,"ignore":["$.x","/a"],"arrays":[{"path":"$.y","order":"ignore"}],
            "tolerances":[{"path":"$.z","absolute":1}]}"#,
    ] {
        let r = json(profile, a, b);
        assert_eq!(
            serde_json::to_string(&r.changes).unwrap(),
            serde_json::to_string(&plain.changes).unwrap()
        );
        assert_eq!(r.ignored_count, 0);
    }
    assert!(Rules::new(&Profile::default(), Format::Json)
        .unwrap()
        .is_empty());
}

#[test]
fn three_way_comparisons_leave_out_the_same_paths() {
    let options = Options {
        array_key: None,
        profile: Some(Box::new(
            Profile::parse(r#"{"version":1,"ignore":["$.at"]}"#).unwrap(),
        )),
    };
    let r = three_way::compare_three(
        r#"{"at":1,"v":1}"#,
        r#"{"at":0,"v":0}"#,
        r#"{"at":2,"v":0}"#,
        Format::Json,
        &options,
    );
    assert_eq!((r.entries.len(), r.conflicts()), (1, 0));
    assert_eq!(
        (r.left_ignored.len(), r.right_ignored.len(), r.ignored_count),
        (1, 1, 2)
    );
}

#[test]
fn a_change_knows_the_rules_in_use_where_it_is() {
    let text = r#"{"version":1,
        "arrays":[{"path":"$.items","key":"id"},{"path":"$.items[*].tags","order":"ignore"}],
        "tolerances":[{"path":"$..v","absolute":0.5},{"path":"$.items[*].v","relative":0.01}]}"#;
    let profile = Profile::parse(text).unwrap();
    let at = |change: &str| {
        let (array, near) = profile.at(change, Format::Json);
        (
            array.map(|a| a.path.as_str()),
            near.map(|t| t.path.as_str()),
        )
    };
    let item = r#"$["items"][1]["v"]"#;
    assert_eq!(at(item), (Some("$.items"), Some("$.items[*].v")));
    assert_eq!(at(r#"$["v"]"#), (None, Some("$..v")));
    let tag = r#"$["items"][1]["tags"][0]"#;
    assert_eq!(at(tag), (Some("$.items[*].tags"), None));
    // The array nearest to the change has no rule, whatever the one around it has.
    assert_eq!(at(r#"$["items"][1]["sizes"][0]"#), (None, None));
    assert_eq!(at("$"), (None, None));
    let (array, near) = profile.at("/node()[0]", Format::Xml);
    assert!(array.is_none() && near.is_none());
}
