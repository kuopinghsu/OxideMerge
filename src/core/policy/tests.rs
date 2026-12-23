use super::check::Review;
use super::paths::{Pattern, Scope};
use super::report::{Report, Status, What};
use super::*;
use crate::core::review_state::{self, Decision, State};
use std::collections::BTreeMap;

struct Sides {
    dir: tempfile::TempDir,
}

impl Sides {
    /// Two folders with these files, each a path with its text on the left and on the right.
    fn new(files: &[(&str, Option<&str>, Option<&str>)]) -> Sides {
        let sides = Sides {
            dir: tempfile::tempdir().unwrap(),
        };
        for side in ["left", "right"] {
            std::fs::create_dir(sides.dir.path().join(side)).unwrap();
        }
        for (path, left, right) in files {
            for (side, text) in [("left", left), ("right", right)] {
                if let Some(text) = text {
                    sides.write(&format!("{side}/{path}"), text);
                }
            }
        }
        sides
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    fn loaded(&self, policy: &str) -> Loaded {
        self.write("policy.json", policy);
        Policy::load(&self.dir.path().join("policy.json")).unwrap_or_else(|e| panic!("{e:#}"))
    }
    /// The report of a policy with these checks, and with the given fields beside them.
    fn report_with(&self, checks: &str, more: &str, review: Option<&Review>) -> Report {
        let loaded = self.loaded(&format!(r#"{{"version":1,{more}"checks":[{checks}]}}"#));
        let specs = ["left", "right"].map(|side| BaselineSpec::Folder {
            path: self.dir.path().join(side),
        });
        run(
            &loaded,
            [&specs[0], &specs[1]],
            review,
            None,
            &AtomicBool::new(false),
            &AtomicUsize::new(0),
        )
        .unwrap()
        .report
    }
    fn report(&self, checks: &str) -> Report {
        self.report_with(checks, "", None)
    }
    /// A review that accepted `paths` as they are now, compared with `options`.
    fn review(&self, paths: &[&str], options: &DiffOptions) -> Review {
        let digest = |side: &str, path: &str| {
            let bytes = std::fs::read(self.dir.path().join(side).join(path)).ok()?;
            Some(analysis::digest(&bytes))
        };
        let decision = |path: &&str| {
            let sides = [digest("left", path), digest("right", path)];
            let decision = Decision {
                fingerprint: review_state::fingerprint_digests(path, &sides, options),
                state: State::Accepted,
                ..Decision::default()
            };
            (path.to_string(), decision)
        };
        Review {
            entries: paths.iter().map(decision).collect(),
            options: options.clone(),
            sha256: None,
        }
    }
}

type Whats<'a> = Vec<(What, &'a str)>;

fn whats(report: &Report) -> (Status, Whats<'_>, Whats<'_>) {
    let check = &report.checks[0];
    let list = |findings: &'static str| {
        let findings = match findings {
            "found" => &check.findings,
            _ => &check.not_evaluated,
        };
        findings.iter().map(|f| (f.what, &f.path[..])).collect()
    };
    (check.status, list("found"), list("missing"))
}

#[test]
fn paths_match_by_names_and_folders() {
    for (pattern, path, holds) in [
        ("src/main.c", "src/main.c", true),
        ("src/main.c", "src/Main.c", false),
        ("src/*.c", "src/main.c", true),
        ("src/*.c", "src/boot/main.c", false),
        ("src/**", "src/boot/main.c", true),
        ("src/**", "src", false),
        ("src/", "src/boot/main.c", true),
        ("**/main.c", "main.c", true),
        ("**/main.c", "src/boot/main.c", true),
        ("src/**/main.c", "src/main.c", true),
        ("src/**/b/*.c", "src/a/b/x.c", true),
        ("src/**/b/*.c", "src/a/c/x.c", false),
        ("**", "a", true),
        ("*", "a/b", false),
        ("?.c", "é.c", true),
        ("a*b*c", "a-b-b-c", true),
        ("a*b*c", "a-b-b", false),
        ("caf\u{e9}/*", "cafe\u{301}/menu", true),
    ] {
        let pattern = Pattern::new(pattern).unwrap();
        assert_eq!(pattern.matches(path), holds, "{} {path}", pattern.text);
    }
    for wrong in [
        "",
        "/etc",
        "a\\b",
        "a//b",
        "../x",
        "a/./b",
        "a**",
        "**/a/**/b/**/c/**",
    ] {
        assert!(Pattern::new(wrong).is_err(), "{wrong:?}");
    }
    let scope = |paths: &[&str], except: &[&str]| {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        Scope::new(&list(paths), &list(except)).unwrap()
    };
    // A folder that was not looked into may have a file that a check is about.
    for (paths, except, folder, may) in [
        (&["src/boot/*.c"][..], &[][..], "src", true),
        (&["src/boot/*.c"], &[], "src/boot", true),
        (&["src/boot/*.c"], &[], "src/lib", false),
        (&["src/boot/*.c"], &[], "src/boot/x", false),
        (&["**/x.c"], &[], "any/where", true),
        (&[], &["build/"], "build", false),
        (&[], &["build/"], "build/out", false),
        (&[], &["build/*.o"], "build", true),
        (&["docs/a"], &[], "", true),
        // The name of the folder is not that of a file in it.
        (&[], &["b*"], "build", true),
    ] {
        assert_eq!(
            scope(paths, except).may_have(folder, true),
            may,
            "{paths:?} {folder}"
        );
    }
    // What a link leads to may be a folder too.
    assert!(scope(&[], &["b*"]).may_have("bin", false));
    assert!(!scope(&[], &["bin"]).may_have("bin", false));
}

/// Policies that are refused, each with a part of what is said of it.
const REFUSED: &[(&str, &str)] = &[
    (r#"{"checks":[{"check":"complete"}]}"#, "version"),
    (r#"{"version":2,"checks":[]}"#, "newer"),
    (r#"{"version":0,"checks":[]}"#, "version"),
    (r#"{"version":1,"checks":[]}"#, "no checks"),
    (
        r#"{"version":1,"checks":[{"check":"complete"}],"shell":"x"}"#,
        "shell",
    ),
    (
        r#"{"version":1,"checks":[{"check":"completes"}]}"#,
        "completes",
    ),
    (
        r#"{"version":1,"checks":[{"check":"complete","levle":"warn"}]}"#,
        "levle",
    ),
    (
        r#"{"version":1,"checks":[{"check":"complete","max":3}]}"#,
        "max",
    ),
    (
        r#"{"version":1,"checks":[{"check":"max_changed_files"}]}"#,
        "max",
    ),
    (
        r#"{"version":1,"checks":[{"check":"schema","schema":"s.json"}]}"#,
        "paths",
    ),
    (
        r#"{"version":1,"checks":[{"check":"reviewed","optional":true}]}"#,
        "optional",
    ),
    (
        r#"{"version":1,"checks":[{"check":"reviewed","paths":["../x"]}]}"#,
        "../x",
    ),
    (
        r#"{"version":1,"checks":[{"check":"merge_verified","paths":["x"]}]}"#,
        "paths",
    ),
    (
        r#"{"version":1,"checks":[{"check":"field_limits","paths":["a.json"],"fields":[{"path":"$.a"}]}]}"#,
        "no limit",
    ),
    (
        r#"{"version":1,"checks":[{"check":"field_limits","paths":["a.json"],"fields":[{"path":"a","max":1}]}]}"#,
        "path",
    ),
    (
        r#"{"version":1,"checks":[{"check":"field_limits","paths":["a.json"],"fields":[{"path":"$.a","max_change":-1}]}]}"#,
        "max_change",
    ),
    (
        r#"{"version":1,"compare":{"filter":"[F] Mine"},"checks":[{"check":"complete"}]}"#,
        "filter",
    ),
];

#[test]
fn a_policy_that_says_something_unknown_is_refused() {
    let good = r#"{"version":1,"checks":[{"check":"complete"}]}"#;
    assert!(Policy::parse(good).is_ok());
    for (text, says) in REFUSED {
        let error = format!("{:#}", Policy::parse(text).unwrap_err());
        assert!(error.contains(says), "{text}: {error}");
    }
    // What a policy names has to be there and to be right.
    let sides = Sides::new(&[]);
    let load = |policy: &str| {
        sides.write("policy.json", policy);
        let error = Policy::load(&sides.dir.path().join("policy.json"));
        format!("{:#}", error.err().expect(policy))
    };
    sides.write("bad.oxrules", r#"{"ignore_lines":["("]}"#);
    sides.write("newer.oxrules", r#"{"schema_version":99}"#);
    for (rules, says) in [
        ("none.oxrules", "none.oxrules"),
        ("bad.oxrules", "pattern"),
        ("newer.oxrules", "not a rules file"),
    ] {
        let policy = format!(
            r#"{{"version":1,"compare":{{"rules":"{rules}"}},"checks":[{{"check":"complete"}}]}}"#
        );
        let error = load(&policy);
        assert!(error.contains(says), "{error}");
    }
}

/// Each kind has a name for the window, and the guide says what each does.
#[test]
fn every_kind_is_named_and_described() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let guides = [
        "docs/analysis-guide.md",
        "docs/user-guide.adoc",
        "docs/user-guide.zh-TW.adoc",
    ]
    .map(|name| (name, std::fs::read_to_string(root.join(name)).unwrap()));
    let schema = std::fs::read_to_string(root.join("samples/policy/policy.schema.json")).unwrap();
    for kind in Kind::ALL {
        assert_ne!(crate::i18n::tr_en(kind.key()), kind.key());
        assert!(
            schema.contains(&format!("{:?}", kind.name())),
            "{}",
            kind.name()
        );
        for (name, text) in &guides {
            assert!(
                text.contains(&format!("`{}`", kind.name())),
                "{name}: {}",
                kind.name()
            );
        }
    }
}

#[test]
fn conflict_markers_are_found_where_they_are() {
    let sides = Sides::new(&[
        ("a.txt", Some("one\n"), Some("one\n<<<<<<< mine\nx\n")),
        ("same.txt", Some(">>>>>>> x\n"), Some(">>>>>>> x\n")),
        ("docs/how.txt", Some("x\n"), Some("<<<<<<< as an example\n")),
    ]);
    let report = sides.report(r#"{"check":"no_conflicts","except":["docs/"]}"#);
    let (status, found, _) = whats(&report);
    assert_eq!(status, Status::Fail);
    assert_eq!(
        found,
        [
            (What::ConflictMarkers, "a.txt"),
            (What::ConflictMarkers, "same.txt")
        ]
    );
    assert_eq!(report.checks[0].findings[0].line, Some(2));
    assert_eq!(report.exit_code(), 1);
    let report = sides.report(r#"{"check":"no_conflicts","level":"warn"}"#);
    assert_eq!((report.outcome, report.exit_code()), (Status::Warn, 0));
}

#[test]
fn a_protected_file_is_gone_when_it_is_deleted_moved_or_made_a_folder() {
    let long = "a\nb\nc\nd\ne\n";
    let sides = Sides::new(&[
        ("legal/license", Some("text"), None),
        ("legal/moved", Some(long), None),
        ("elsewhere", None, Some(long)),
        ("legal/kind", Some("x"), None),
        ("legal/kind/file", None, Some("y")),
        ("other", Some("z"), None),
    ]);
    let report = sides.report(r#"{"check":"no_deletions","paths":["legal/**"]}"#);
    let (status, found, missing) = whats(&report);
    assert_eq!(status, Status::Fail);
    assert_eq!(
        found,
        [
            (What::Deleted, "legal/kind"),
            (What::Deleted, "legal/license"),
            (What::Renamed, "legal/moved")
        ]
    );
    assert!(missing.is_empty());
    let moved = &report.checks[0].findings[2];
    assert_eq!(moved.renamed_to.as_deref(), Some("elsewhere"));
}

#[test]
fn changed_files_are_counted_as_the_rules_of_the_policy_have_it() {
    let sides = Sides::new(&[
        ("a.log", Some("1\ntime 5\n"), Some("1\ntime 6\n")),
        ("b.txt", Some("x"), Some("y")),
        ("c.txt", None, Some("new")),
    ]);
    sides.write("team.oxrules", r#"{"ignore_lines":["^time"]}"#);
    let check = r#"{"check":"max_changed_files","max":2}"#;
    let plain = sides.report(check);
    assert_eq!(
        whats(&plain),
        (Status::Fail, vec![(What::TooManyChanged, "")], vec![])
    );
    assert_eq!(
        plain.checks[0].findings[0].message,
        "3 files are changed, and at most 2 may be"
    );
    let ruled = sides.report_with(check, r#""compare":{"rules":"team.oxrules"},"#, None);
    assert_eq!(ruled.outcome, Status::Pass, "{ruled:?}");
    // The rules are part of what the outcome rests on.
    assert_eq!(ruled.files[1].name, "team.oxrules");
    let only = sides.report(r#"{"check":"max_changed_files","max":0,"paths":["*.log"]}"#);
    assert_eq!(only.outcome, Status::Fail);
}

/// A file under another name is a change, also where nothing else in it counts as one.
#[test]
fn a_renamed_file_counts_though_its_edits_are_ignored() {
    let text = |time: u8| {
        let lines: String = (0..20).map(|i| format!("line {i}\n")).collect();
        format!("{lines}time {time}\n")
    };
    let sides = Sides::new(&[
        ("legal/old.log", Some(&text(5)), None),
        ("legal/new.log", None, Some(&text(6))),
    ]);
    sides.write("team.oxrules", r#"{"ignore_lines":["^time"]}"#);
    let rules = r#""compare":{"rules":"team.oxrules"},"#;
    let report = sides.report_with(
        r#"{"check":"no_deletions","paths":["legal/**"]}"#,
        rules,
        None,
    );
    assert_eq!(
        whats(&report),
        (Status::Fail, vec![(What::Renamed, "legal/old.log")], vec![])
    );
    let most = r#"{"check":"max_changed_files","max":0}"#;
    assert_eq!(sides.report_with(most, rules, None).outcome, Status::Fail);
}

/// A file that was not read, or that the filter leaves out though a check names it, keeps the
/// check from passing.
#[cfg(unix)]
#[test]
fn what_was_not_seen_never_passes() {
    let sides = Sides::new(&[
        ("src/a.c", Some("a"), Some("a")),
        ("build/x.o", Some("a"), Some("b")),
    ]);
    std::os::unix::fs::symlink("a.c", sides.dir.path().join("right/src/link")).unwrap();
    let filter = r#""compare":{"filter":"*.*;!build/"},"#;
    let status = |check: &str| {
        let report = sides.report_with(check, filter, None);
        let (status, found, missing) = whats(&report);
        let first = found.first().or(missing.first());
        (status, first.map(|(what, path)| (*what, path.to_string())))
    };
    let unread = Some((What::NotRead, "src/link".to_owned()));
    let left_out = Some((What::OutOfScope, "build".to_owned()));
    assert_eq!(
        status(r#"{"check":"complete"}"#),
        (Status::Fail, unread.clone())
    );
    for check in [
        r#"{"check":"max_changed_files","max":5}"#,
        r#"{"check":"no_conflicts","paths":["src/**"]}"#,
        r#"{"check":"no_deletions","paths":["src/**"]}"#,
        r#"{"check":"no_ambiguous_matches"}"#,
    ] {
        assert_eq!(
            status(check),
            (Status::NotEvaluated, unread.clone()),
            "{check}"
        );
    }
    assert_eq!(
        status(r#"{"check":"no_deletions","paths":["build/**"]}"#),
        (Status::NotEvaluated, left_out)
    );
    // Not among the paths of the check, or left out by it.
    for check in [
        r#"{"check":"no_conflicts","paths":["src/a.c"]}"#,
        r#"{"check":"complete","except":["src/link"]}"#,
    ] {
        assert_eq!(status(check), (Status::Pass, None), "{check}");
    }
    let report = sides.report_with(r#"{"check":"no_deletions"}"#, filter, None);
    assert_eq!(report.exit_code(), 3);
    assert_eq!(
        report.checks[0].not_evaluated[0].detail.as_deref(),
        Some("a link or a special file")
    );
    // A broken check stays broken when a part of it was not seen.
    sides.write("left/src/gone.c", "x");
    let check = r#"{"check":"no_deletions","paths":["src/**"]}"#;
    assert_eq!(status(check).0, Status::Fail);
}

/// A file that was not read matters to the checks that name it. It cannot have others in it, as a
/// folder may.
#[test]
fn a_file_that_was_not_read_has_no_files_in_it() {
    let sides = Sides::new(&[("a.json", Some("{}"), Some("{}"))]);
    for side in ["left", "right"] {
        sides.write(&format!("{side}/assets/video.mp4"), "");
        let video = sides.dir.path().join(side).join("assets/video.mp4");
        let video = std::fs::File::options().write(true).open(video).unwrap();
        video.set_len(17 << 20).unwrap();
    }
    for (paths, seen) in [("**/*.json", true), ("**/*.mp4", false), ("assets/", false)] {
        let report = sides.report(&format!(
            r#"{{"check":"no_conflicts","paths":["{paths}"]}}"#
        ));
        let status = report.checks[0].status;
        assert_eq!(status == Status::Pass, seen, "{paths}");
    }
}

/// A link to a folder is one that was not looked into, also where the other side has a file of
/// that name, which was not read either.
#[cfg(unix)]
#[test]
fn a_file_of_the_other_side_says_nothing_of_a_folder() {
    use std::os::unix::fs::symlink;
    let sides = Sides::new(&[("a.md", Some("a"), Some("a"))]);
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("c.txt"), "x").unwrap();
    for (file, folder) in [("left", "right"), ("right", "left")] {
        let [file, folder] = [file, folder].map(|side| sides.dir.path().join(side).join("data"));
        symlink("a.md", &file).unwrap();
        symlink(outside.path(), &folder).unwrap();
        for (paths, seen) in [("**/*.txt", false), ("*.md", true)] {
            let check =
                format!(r#"{{"check":"no_conflicts","paths":["{paths}"],"optional":true}}"#);
            let status = sides.report(&check).checks[0].status;
            assert_eq!(status == Status::Pass, seen, "{paths} {}", folder.display());
        }
        std::fs::remove_file(file).unwrap();
        std::fs::remove_file(folder).unwrap();
    }
}

/// A file whose folder gave way to a file, or that gave way to a folder, is gone. Where a link to a
/// folder is now, it is not known, and the check does not pass.
#[cfg(unix)]
#[test]
fn a_file_below_something_else_is_gone_or_not_known() {
    use std::os::unix::fs::symlink;
    let sides = Sides::new(&[
        ("legal/LICENSE", Some("a"), None),
        ("conf/a.json", Some("a"), None),
        ("ext/a.json", Some("a"), None),
        ("same.json", Some("a"), Some("a")),
    ]);
    let right = sides.dir.path().join("right");
    let outside = tempfile::tempdir().unwrap();
    symlink("same.json", right.join("legal")).unwrap();
    std::fs::write(right.join("conf"), "x").unwrap();
    symlink(outside.path(), right.join("ext")).unwrap();
    let json = r#""compare":{"filter":"*.json"},"#;
    let deleted =
        |paths: &str| format!(r#"{{"check":"no_deletions","paths":["{paths}"],"optional":true}}"#);
    let most = r#"{"check":"max_changed_files","max":1}"#.to_owned();
    for (check, filter, status) in [
        (deleted("legal/**"), "", Status::Fail),
        (deleted("conf/**"), "", Status::Fail),
        (deleted("conf/**"), json, Status::Fail),
        (deleted("ext/**"), "", Status::NotEvaluated),
        (deleted("ext/**"), json, Status::NotEvaluated),
        (deleted("same.json"), json, Status::Pass),
        // One is gone, and another one may be.
        (most, json, Status::NotEvaluated),
        (
            r#"{"check":"complete","except":["ext","legal"]}"#.to_owned(),
            "",
            Status::Fail,
        ),
        (
            r#"{"check":"complete","except":["ext","ext/**","legal"]}"#.to_owned(),
            "",
            Status::Pass,
        ),
        // Only the right side has something there, which may hold such files.
        (
            r#"{"check":"no_conflicts","paths":["*/*.json"],"except":["conf/"]}"#.to_owned(),
            json,
            Status::NotEvaluated,
        ),
    ] {
        let report = sides.report_with(&check, filter, None);
        assert_eq!(report.checks[0].status, status, "{check} {filter}");
        assert!(report.outcome != Status::Pass || status == Status::Pass);
    }
    std::fs::remove_dir_all(sides.dir.path().join("left/ext")).unwrap();
    let check = r#"{"check":"no_conflicts","paths":["**/*.json"]}"#;
    let report = sides.report_with(check, json, None);
    assert_eq!(report.checks[0].status, Status::NotEvaluated);
}

/// The number in an element is compared, not taken for something beside it, however the path
/// leads there.
#[test]
fn values_that_change_places_are_no_moved_elements() {
    let of =
        |a: u32, b: u32| format!("<r><it id='a'><v>{a}</v></it><it id='b'><v>{b}</v></it></r>");
    let sides = Sides::new(&[("a.xml", Some(&of(1, 3)), Some(&of(3, 5)))]);
    for path in ["//v", "/r//v", "/r/it/v"] {
        for (most, status) in [(2, Status::Pass), (1, Status::Fail)] {
            let report = sides.report(&format!(
                r#"{{"check":"field_limits","paths":["a.xml"],"fields":[{{"path":"{path}","max_change":{most}}}]}}"#
            ));
            assert_eq!(report.checks[0].status, status, "{path} {most}");
        }
    }
}

#[test]
fn a_path_that_no_file_has_is_told() {
    let sides = Sides::new(&[("src/a.c", Some("a"), Some("a"))]);
    let check = r#"{"check":"no_deletions","paths":["src/*.c","scr/*.c"]}"#;
    let report = sides.report(check);
    assert_eq!(
        whats(&report),
        (
            Status::NotEvaluated,
            vec![],
            vec![(What::NoSuchFile, "scr/*.c")]
        )
    );
    let check = r#"{"check":"no_deletions","paths":["scr/*.c"],"optional":true}"#;
    assert_eq!(sides.report(check).outcome, Status::Pass);
}

#[test]
fn a_review_counts_for_the_files_as_they_were_reviewed() {
    let sides = Sides::new(&[
        ("src/a.c", Some("1\n"), Some("2\n")),
        ("src/new.c", None, Some("new\n")),
        ("src/old.c", Some("old, and gone\n"), None),
        ("src/same.c", Some("="), Some("=")),
        ("notes", Some("x"), Some("y")),
    ]);
    let check = r#"{"check":"reviewed","paths":["src/**"]}"#;
    let options = DiffOptions::default();
    let none = sides.report(check);
    assert_eq!(
        whats(&none),
        (Status::NotEvaluated, vec![], vec![(What::NoReview, "")])
    );

    let mut review = sides.review(&["src/a.c", "src/new.c", "src/old.c"], &options);
    let report = |review: &Review| sides.report_with(check, "", Some(review));
    // A review is about the bytes: a change that the comparison ignores needs one too.
    sides.write("left/src/same.c", "=\n");
    sides.write("right/src/same.c", "=\r\n");
    let ignored = report(&review);
    let open = vec![(What::NotReviewed, "src/same.c")];
    assert_eq!(whats(&ignored), (Status::Fail, open, vec![]));
    for side in ["left", "right"] {
        sides.write(&format!("{side}/src/same.c"), "=");
    }
    assert_eq!(
        report(&review).outcome,
        Status::Pass,
        "{:?}",
        report(&review)
    );

    let first = |review: &Review| {
        let report = report(review);
        let (status, found, _) = whats(&report);
        (
            status,
            found
                .iter()
                .map(|(w, p)| (*w, p.to_string()))
                .collect::<Vec<_>>(),
        )
    };
    let one = |what| (Status::Fail, vec![(what, "src/a.c".to_owned())]);
    let entry = |review: &mut Review, change: &dyn Fn(&mut Decision)| {
        change(review.entries.get_mut("src/a.c").unwrap());
    };
    entry(&mut review, &|d| d.stale = true);
    assert_eq!(first(&review), one(What::ReviewOutdated));
    entry(&mut review, &|d| {
        (d.stale, d.state) = (false, State::NeedsAction)
    });
    assert_eq!(first(&review), one(What::NeedsAction));
    entry(&mut review, &|d| d.state = State::InReview);
    assert_eq!(first(&review), one(What::NotReviewed));
    entry(&mut review, &|d| d.state = State::Resolved);
    assert_eq!(first(&review).0, Status::Pass);
    review.entries.remove("src/new.c");
    assert_eq!(
        first(&review).1,
        [(What::NotReviewed, "src/new.c".to_owned())]
    );

    // An edit after the review, whatever the review file says of it.
    let review = sides.review(&["src/a.c", "src/new.c", "src/old.c"], &options);
    sides.write("right/src/a.c", "3\n");
    assert_eq!(first(&review), one(What::ReviewOutdated));
    // So is a decision made under other compare rules than those the review has.
    let mut other = sides.review(&["src/a.c", "src/new.c", "src/old.c"], &options);
    other.options.ignore_case = true;
    assert_eq!(first(&other).1.len(), 3);
}

#[test]
fn each_change_needs_a_decision_of_its_own_when_asked() {
    let lines = |n: usize, m: usize| {
        let line = |i: usize| {
            let end = if i == 3 {
                n
            } else if i == 20 {
                m
            } else {
                0
            };
            format!("line {i} {end}\n")
        };
        (0..30).map(line).collect::<String>()
    };
    let (left, right) = (lines(0, 0), lines(1, 1));
    let sides = Sides::new(&[("a.txt", Some(&left), Some(&right))]);
    let options = DiffOptions::default();
    let mut review = sides.review(&["a.txt"], &options);
    let report = |review: &Review| {
        sides.report_with(
            r#"{"check":"reviewed","each_change":true}"#,
            "",
            Some(review),
        )
    };
    let first = report(&review);
    assert_eq!(first.checks[0].findings[0].what, What::ChangesOpen);
    assert!(first.checks[0].findings[0].message.starts_with("2 of 2 "));

    let docs = [&left, &right].map(|t| crate::core::text::doc_from_bytes(None, t.as_bytes(), None));
    let panes = [&docs[0].lines[..], &docs[1].lines[..]];
    let blocks = crate::core::diff::compute(&panes, &options).blocks;
    let decisions: BTreeMap<_, _> = blocks
        .iter()
        .map(|block| {
            let accepted = Decision {
                state: State::Accepted,
                ..Decision::default()
            };
            (
                review_state::hunk_id(&panes, block, &options),
                Box::new(accepted),
            )
        })
        .collect();
    let file = review.entries.get_mut("a.txt").unwrap();
    file.hunks = decisions;
    file.hunks.values_mut().next().unwrap().stale = true;
    assert!(report(&review).checks[0].findings[0]
        .message
        .starts_with("1 of 2 "));
    let file = review.entries.get_mut("a.txt").unwrap();
    file.hunks.values_mut().for_each(|h| h.stale = false);
    assert_eq!(report(&review).outcome, Status::Pass);
}

#[test]
fn numbers_keep_to_their_limits() {
    let sides = Sides::new(&[
        (
            "a.json",
            Some(r#"{"t":10,"z":0,"list":[{"v":1.10},{"v":5}],"gone":1,"word":1}"#),
            Some(r#"{"t":12,"z":0.1,"list":[{"v":1.1},{"v":9}],"word":"x","new":7}"#),
        ),
        (
            "a.xml",
            Some("<c><t>10</t><u v='1'/></c>"),
            Some("<c><t>30</t><u v='1'/><w unit='rpm'><!-- fast -->100</w></c>"),
        ),
        ("bad.json", Some("{}"), Some("{")),
        ("a.txt", Some("1"), Some("1")),
    ]);
    let check = |paths: &str, field: &str| {
        let report = sides.report(&format!(
            r#"{{"check":"field_limits","paths":["{paths}"],"fields":[{field}]}}"#
        ));
        let check = &report.checks[0];
        let list = |findings: &[report::Finding]| {
            let told = |f: &report::Finding| (f.what, f.field.clone().unwrap_or_default());
            findings.iter().map(told).collect::<Vec<_>>()
        };
        (
            check.status,
            list(&check.findings),
            list(&check.not_evaluated),
        )
    };
    let pass = (Status::Pass, vec![], vec![]);
    let fails = |what, field: &str| (Status::Fail, vec![(what, field.to_owned())], vec![]);
    let t = r#"$["t"]"#;
    for (field, expected) in [
        (r#"{"path":"$.t","min":12,"max":12}"#, pass.clone()),
        (r#"{"path":"$.t","min":12.01}"#, fails(What::BelowMin, t)),
        (r#"{"path":"$.t","max":11.99}"#, fails(What::AboveMax, t)),
        (r#"{"path":"$.t","max_change":2}"#, pass.clone()),
        (
            r#"{"path":"$.t","max_change":1.9}"#,
            fails(What::ChangedTooMuch, t),
        ),
        (r#"{"path":"$.t","max_change_percent":20}"#, pass.clone()),
        (
            r#"{"path":"$.t","max_change_percent":19.9}"#,
            fails(What::ChangedTooMuchPercent, t),
        ),
        // No part of zero is more than zero.
        (
            r#"{"path":"$.z","max_change_percent":500}"#,
            fails(What::ChangedTooMuchPercent, r#"$["z"]"#),
        ),
        (
            r#"{"path":"$.list[*].v","max_change":0}"#,
            fails(What::ChangedTooMuch, r#"$["list"][1]["v"]"#),
        ),
        (
            r#"{"path":"$.gone","max":5}"#,
            fails(What::FieldGone, r#"$["gone"]"#),
        ),
        (
            r#"{"path":"$.word","max":5}"#,
            fails(What::NotANumber, r#"$["word"]"#),
        ),
        // Without a number before there is no change to measure.
        (r#"{"path":"$.new","max_change":0}"#, pass.clone()),
        (
            r#"{"path":"$.nowhere","max":5}"#,
            (
                Status::NotEvaluated,
                vec![],
                vec![(What::NoSuchField, "$.nowhere".to_owned())],
            ),
        ),
    ] {
        assert_eq!(check("a.json", field), expected, "{field}");
    }
    assert_eq!(
        check("a.xml", r#"{"path":"/c/t","max_change":19}"#),
        fails(What::ChangedTooMuch, "/c/t")
    );
    assert_eq!(check("a.xml", r#"{"path":"/c/u/@v","min":1}"#), pass);
    assert_eq!(check("a.xml", r#"{"path":"/c/w","max":100}"#), pass);
    assert_eq!(
        check("a.xml", r#"{"path":"/c/w","max":99}"#),
        fails(What::AboveMax, "/c/w")
    );
    // A comment, a line and an element put in before it leave it the same element.
    sides.write(
        "right/a.xml",
        "<c>\n  <!-- x --><n/>\n  <t>11</t><u v='1'/>\n</c>",
    );
    assert_eq!(check("a.xml", r#"{"path":"/c/t","max_change":1}"#), pass);
    let report = r#"{"path":"/c/t","max":1}"#;
    assert_eq!(check("a.xml", report), fails(What::AboveMax, "/c/t"));
    let max = r#"{"path":"$.t","max":5}"#;
    assert_eq!(check("bad.json", max).2[0].0, What::NotUnderstood);
    assert_eq!(check("a.txt", max).2[0].0, What::NotStructured);
}

#[test]
fn tables_keep_to_the_tolerances_of_their_profile() {
    let sides = Sides::new(&[
        (
            "m/a.csv",
            Some("id,v,w\n1,1.0,5\n2,2.0,5\n"),
            Some("id,v,w\n1,1.01,5\n2,2.5,5\n"),
        ),
        ("m/new.csv", None, Some("id,v\n1,1\n")),
    ]);
    sides.write(
        "profile.json",
        r#"{"version":1,"table":{"header":true,"keys":[{"name":"id"}],"columns":"name","ignore_order":true,"rules":[{"column":"v","absolute":0.1}]}}"#,
    );
    let check = r#"{"check":"table_limits","paths":["m/a.csv"],"profile":"profile.json"}"#;
    let report = sides.report(check);
    let (status, found, _) = whats(&report);
    assert_eq!(status, Status::Fail);
    assert_eq!(
        found,
        [
            (What::TableDiffers, "m/a.csv"),
            (What::ColumnOutside, "m/a.csv")
        ]
    );
    let column = &report.checks[0].findings[1];
    assert_eq!(column.field.as_deref(), Some("v"));
    assert_eq!(column.detail.as_deref(), Some("largest difference 0.5"));
    // A column of one side alone cannot keep to anything.
    sides.write("right/m/a.csv", "id,v,x\n1,1.0,5\n2,2.0,5\n");
    let report = sides.report(check);
    let fields: Vec<_> = report.checks[0].findings.iter().collect();
    let fields: Vec<_> = fields
        .iter()
        .map(|f| (f.what, f.field.as_deref()))
        .collect();
    let alone = |name| (What::ColumnOnOneSide, Some(name));
    assert_eq!(fields, [(What::TableDiffers, None), alone("w"), alone("x")]);
    sides.write("right/m/a.csv", "id,v,w\n2,1.95,5\n1,1.01,5\n");
    assert_eq!(sides.report(check).outcome, Status::Pass);
    let every = r#"{"check":"table_limits","paths":["m/*"],"profile":"profile.json"}"#;
    assert_eq!(
        whats(&sides.report(every)),
        (
            Status::NotEvaluated,
            vec![],
            vec![(What::NothingToCompare, "m/new.csv")]
        )
    );
}

#[test]
fn files_are_checked_against_a_schema() {
    let sides = Sides::new(&[
        ("c/a.json", None, Some(r#"{"port":70000}"#)),
        ("c/b.yaml", None, Some("port: 80\n")),
        ("c/d.txt", None, Some("x")),
    ]);
    sides.write("s.json", r#"{"properties":{"port":{"maximum":65535}}}"#);
    let report = sides.report(r#"{"check":"schema","paths":["c/*"],"schema":"s.json"}"#);
    let (status, found, missing) = whats(&report);
    assert_eq!(status, Status::Fail);
    assert_eq!(found, [(What::SchemaNotMet, "c/a.json")]);
    assert_eq!(missing, [(What::NotStructured, "c/d.txt")]);
    assert_eq!(report.checks[0].findings[0].line, Some(1));
    let names: Vec<_> = report.files.iter().map(|f| &f.name[..]).collect();
    assert_eq!(names, ["policy", "s.json"]);
}

/// A file that the check names and that is gone cannot meet its schema any more. One of several
/// that match may go.
#[test]
fn a_file_of_a_schema_that_is_gone_is_told() {
    let sides = Sides::new(&[
        ("config.json", Some("{}"), None),
        ("c/a.json", Some("{}"), Some("{}")),
        ("c/b.json", Some("{}"), None),
    ]);
    sides.write("s.json", "{}");
    let check = |more: &str| {
        let check = format!(r#"{{"check":"schema","schema":"s.json",{more}}}"#);
        let report = sides.report(&check);
        let (status, found, _) = whats(&report);
        let found = found
            .into_iter()
            .map(|(what, path)| (what, path.to_owned()));
        (status, found.collect::<Vec<_>>())
    };
    assert_eq!(
        check(r#""paths":["config.json"]"#),
        (Status::Fail, vec![(What::Deleted, "config.json".into())])
    );
    assert_eq!(check(r#""paths":["c/*.json"]"#), (Status::Pass, vec![]));
    let optional = check(r#""paths":["config.json"],"optional":true"#);
    assert_eq!(optional, (Status::Pass, vec![]));
}

/// The schema that a rules file names is found from there, and called by the same name on every
/// machine.
#[test]
fn a_schema_of_the_rules_file_is_named_from_the_policy() {
    let sides = Sides::new(&[("a.json", Some("{}"), Some("{}"))]);
    sides.write("team/s.json", "{}");
    sides.write(
        "team/r.oxrules",
        r#"{"name":"r","semantic":{"version":1,"schema":{"file":"s.json"}}}"#,
    );
    let more = r#""compare":{"rules":"team/r.oxrules"},"#;
    let report = sides.report_with(r#"{"check":"complete"}"#, more, None);
    let names: Vec<_> = report.files.iter().map(|f| &f.name[..]).collect();
    assert_eq!(names, ["policy", "team/r.oxrules", "team/s.json"]);
}

/// Structured files are read even where there is nothing to compare them with.
#[test]
fn a_new_or_binary_structured_file_has_to_be_understood() {
    let sides = Sides::new(&[
        ("new.json", None, Some(r#"{"a":"#)),
        ("binary.json", Some("{}"), Some("{\0}")),
        ("fine.yaml", None, Some("a: 1\n")),
        ("gone.json", Some("{"), None),
        ("new.txt", None, Some("{")),
    ]);
    let report = sides.report(r#"{"check":"complete"}"#);
    let (status, mut found, _) = whats(&report);
    found.sort_by_key(|f| f.1);
    assert_eq!(status, Status::Fail);
    let bad = ["binary.json", "new.json"].map(|path| (What::NotUnderstood, path));
    assert_eq!(found, bad);
    let report = sides.report(r#"{"check":"no_ambiguous_matches"}"#);
    let (status, found, missing) = whats(&report);
    assert_eq!((status, found.len()), (Status::NotEvaluated, 0));
    assert_eq!(missing, [(What::NotUnderstood, "binary.json")]);
}

#[test]
fn ambiguous_pairs_are_told_by_their_place() {
    let sides = Sides::new(&[(
        "a.json",
        Some(r#"{"list":[1,2,3]}"#),
        Some(r#"{"list":[0,1,2,3]}"#),
    )]);
    let report = sides.report(r#"{"check":"no_ambiguous_matches"}"#);
    let (status, found, _) = whats(&report);
    assert_eq!(status, Status::Fail);
    assert!(found.iter().all(|(what, _)| *what == What::Ambiguous));
    let field = report.checks[0].findings[0].field.as_deref();
    assert!(field.unwrap().starts_with(r#"$["list"]["#), "{field:?}");
}

/// The report does not say when or where it was made, so that the same files give the same one.
#[test]
fn the_same_files_give_the_same_report_anywhere() {
    let files = [
        ("src/a.c", Some("1\n"), Some("2\n")),
        ("legal", Some("text"), None),
    ];
    let checks = r#"{"check":"no_deletions","paths":["legal"]},{"check":"complete"}"#;
    let texts = [Sides::new(&files), Sides::new(&files)].map(|sides| {
        let report = sides.report(checks);
        let dir = sides.dir.path().to_string_lossy().into_owned();
        let texts = [
            analysis::json(&report).unwrap(),
            report.markdown(),
            report.junit(),
            report.html(),
        ];
        assert!(texts.iter().all(|t| !t.contains(&dir)));
        texts
    });
    assert_eq!(texts[0], texts[1]);
}

#[test]
fn hidden_names_and_values_are_in_no_report() {
    let sides = Sides::new(&[
        (
            "private/plan.json",
            Some(r#"{"cost":1}"#),
            Some(r#"{"cost":47115001}"#),
        ),
        (
            "open.json",
            Some(r#"{"cost":1}"#),
            Some(r#"{"cost":47115002}"#),
        ),
        (
            "keys.json",
            Some(r#"{"db_password":1}"#),
            Some(r#"{"db_password":47115003}"#),
        ),
        (
            "url.json",
            Some(r#"{"cost":1}"#),
            Some(r#"{"cost":"https://me:47115004@host/x"}"#),
        ),
    ]);
    let checks = r#"{"check":"field_limits","paths":["**"],"fields":[{"path":"$.*","max":5}]},
        {"check":"reviewed","paths":["private/**"]}"#;
    let texts = |redaction: &str| {
        let more = format!(r#""report":{redaction},"#);
        let report = sides.report_with(
            checks,
            &more,
            Some(&sides.review(&[], &DiffOptions::default())),
        );
        assert_eq!(report.outcome, Status::Fail);
        [
            analysis::json(&report).unwrap(),
            report.markdown(),
            report.junit(),
            report.html(),
        ]
    };
    for text in texts("{}") {
        assert!(
            text.contains("47115001") && text.contains("47115002"),
            "{text}"
        );
        // What looks like a sign-in is hidden without being asked for.
        assert!(
            !text.contains("47115003") && !text.contains("47115004"),
            "{text}"
        );
        assert!(text.contains("host/x"), "{text}");
    }
    for text in texts(r#"{"hide_paths":["private/"]}"#) {
        assert!(
            !text.contains("plan") && !text.contains("47115001"),
            "{text}"
        );
        assert!(
            text.contains("hidden-1") && text.contains("47115002"),
            "{text}"
        );
    }
    for text in texts(r#"{"hide_values":true}"#) {
        assert!(text.contains("plan"), "{text}");
        assert!(!text.contains("4711500"), "{text}");
    }
}

/// A name that is cut in the report, or further up, still tells that its value is secret.
#[test]
fn a_value_below_a_secret_name_is_hidden_however_long_its_path() {
    let long = "x".repeat(2000);
    let file = |value: u32| format!(r#"{{"{long}":{{"password":{{"{long}":{value}}}}}}}"#);
    let sides = Sides::new(&[("a.json", Some(&file(1)), Some(&file(47115005)))]);
    let check = format!(
        r#"{{"check":"field_limits","paths":["a.json"],"fields":[{{"path":"$.{long}.password.{long}","max":5}}]}}"#
    );
    let report = sides.report(&check);
    assert_eq!(whats(&report).1, [(What::AboveMax, "a.json")]);
    for text in [
        analysis::json(&report).unwrap(),
        report.markdown(),
        report.junit(),
        report.html(),
    ] {
        assert!(!text.contains("47115005"), "{text}");
    }
}

/// The path of a policy need not name the XML element or attribute that it leads to.
#[test]
fn a_secret_xml_value_is_hidden_whatever_the_path_to_it() {
    let file = |value: u32| {
        format!(
            "<c xmlns:s='urn:s'><s:password>{value}</s:password><token><v>{value}</v></token>\
             <u apiKey='{value}'/><speed>{}</speed></c>",
            value / 1000
        )
    };
    let sides = Sides::new(&[("a.xml", Some(&file(47115005)), Some(&file(48225006)))]);
    for (path, told) in [("/c/*", 2), ("//*", 3), ("/c/*/@*", 1), ("//text()", 3)] {
        let check = format!(
            r#"{{"check":"field_limits","paths":["a.xml"],"fields":[{{"path":"{path}","max_change":0}}]}}"#
        );
        let report = sides.report(&check);
        assert!(
            whats(&report).1.len() >= told,
            "{path}: {:?}",
            whats(&report)
        );
        let json = analysis::json(&report).unwrap();
        for text in [&json, &report.markdown(), &report.junit(), &report.html()] {
            for value in ["47115005", "48225006"] {
                assert!(!text.contains(value), "{path}: {text}");
            }
        }
        // What is no secret is still told.
        assert_eq!(json.contains("48225"), path != "/c/*/@*", "{path}: {json}");
    }
}

/// Changes are of the same element. Where elements of a list went in, out or elsewhere, which
/// number was which is not known, and that is told instead of a pass.
#[test]
fn a_change_is_not_judged_by_place_when_elements_moved() {
    let item = |name: &str, v: u32| format!(r#"{{"id":{},"n":"{name}","v":{v}}}"#, name.len());
    let list = |items: &[(&str, u32)]| {
        let items: Vec<String> = items.iter().map(|(n, v)| item(n, *v)).collect();
        format!(r#"{{"s":[{}]}}"#, items.join(","))
    };
    let xml = |items: &[(&str, u32)]| {
        let items = items
            .iter()
            .map(|(n, v)| format!("<i n='{n}'><v>{v}</v></i>\n"));
        format!("<s>{}</s>", items.collect::<String>())
    };
    type Items<'a> = &'a [(&'a str, u32)];
    let pair: Items = &[("a", 5), ("b", 5)];
    let (pass, fail, unknown) = (Status::Pass, Status::Fail, true);
    for (left, right, status, told) in [
        (pair, &[("x", 5), ("a", 5), ("b", 9999)][..], fail, unknown),
        (pair, &[("b", 9999)], fail, unknown),
        (pair, &[("b", 5), ("a", 5)], fail, unknown),
        (pair, &[("a", 5), ("b", 9999)], fail, false),
        // One more at the end has no change, and one of another name is still the second one.
        (pair, &[("a", 5), ("b", 6), ("c", 9)], pass, false),
        (pair, &[("a", 5), ("a", 6)], pass, false),
        (pair, &[("a", 5), ("other", 6)], pass, false),
    ] {
        let sides = Sides::new(&[
            ("a.json", Some(&list(left)), Some(&list(right))),
            ("a.xml", Some(&xml(left)), Some(&xml(right))),
        ]);
        for (file, path) in [("a.json", "$.s[*].v"), ("a.xml", "/s/i/v")] {
            let report = sides.report(&format!(
                r#"{{"check":"field_limits","paths":["{file}"],"fields":[{{"path":"{path}","max_change":1}}]}}"#
            ));
            let (got, found, missing) = whats(&report);
            let what = format!("{file} {right:?}: {found:?} {missing:?}");
            assert_eq!(
                missing.contains(&(What::NotFullyChecked, file)),
                told,
                "{what}"
            );
            assert_eq!(got == Status::Pass, status == Status::Pass, "{what}");
            assert!(
                !told || !found.iter().any(|f| f.0 == What::ChangedTooMuch),
                "{what}"
            );
        }
    }
}

/// All of a sign-in is hidden, whatever is in its password.
#[test]
fn a_sign_in_is_hidden_with_any_password() {
    let address = |sign_in: &str| format!("postgres://{sign_in}@host/x");
    for sign_in in [
        "bob:pass",
        "bob:p@ss",
        "bob:pa/ss",
        "bob",
        "p@ss",
        "bob:a?b#c@d",
    ] {
        let finding = report::Finding::new(What::SchemaNotMet).detail(&address(sign_in));
        let detail = finding.detail.unwrap();
        assert_eq!(detail, "postgres://***@host/x", "{sign_in}");
    }
    for plain in [
        "https://host/a",
        "https://host/~me@home",
        "see https://host and a@b",
    ] {
        let finding = report::Finding::new(What::SchemaNotMet).detail(plain);
        assert_eq!(finding.detail.unwrap(), plain);
    }
}

/// Markers are found whichever character ends the lines.
#[test]
fn conflict_markers_are_found_with_any_line_end() {
    for end in ["\n", "\r\n", "\r"] {
        let text = ["top", "<<<<<<< a", "x", "=======", "y", ">>>>>>> b", ""].join(end);
        let sides = Sides::new(&[("k.txt", None, Some(&text))]);
        let report = sides.report(r#"{"check":"no_conflicts"}"#);
        assert_eq!(
            whats(&report).1,
            [(What::ConflictMarkers, "k.txt")],
            "{end:?}"
        );
        assert_eq!(report.checks[0].findings[0].line, Some(2), "{end:?}");
    }
}

/// A name with a line break in it is one like all others.
#[cfg(unix)]
#[test]
fn a_file_with_a_line_break_in_its_name_is_checked() {
    let sides = Sides::new(&[
        ("n\nl.txt", Some("a"), None),
        ("b.txt", Some("b"), Some("b")),
    ]);
    let report = sides.report(r#"{"check":"no_deletions"}"#);
    assert_eq!(report.outcome, Status::Fail);
}

/// A folder that has only hidden files in it is hidden as they are.
#[cfg(unix)]
#[test]
fn a_folder_of_hidden_files_is_not_named() {
    let sides = Sides::new(&[("a.txt", Some("a"), Some("a"))]);
    let link = sides.dir.path().join("right/rocket");
    std::os::unix::fs::symlink("elsewhere", link).unwrap();
    let more = r#""report":{"hide_paths":["rocket/**"]},"#;
    let report = sides.report_with(r#"{"check":"complete"}"#, more, None);
    assert_eq!(report.outcome, Status::Fail);
    assert_eq!(report.checks[0].findings[0].path, "hidden-1");
    assert!(!analysis::json(&report).unwrap().contains("\"rocket\""));
}

/// What is wrong with a password does not quote it, and what is wrong with a hidden file does
/// not name its fields.
#[test]
fn a_schema_does_not_tell_what_is_hidden() {
    let sides = Sides::new(&[
        ("a.json", None, Some(r#"{"db":{"password":"hunter2"}}"#)),
        ("private/b.json", None, Some(r#"{"rocket":"red-7"}"#)),
    ]);
    sides.write(
        "s.json",
        r#"{"properties":{"db":{"properties":{"password":{"minLength":12,"enum":["x"]}}},
            "rocket":{"enum":["blue"]}}}"#,
    );
    let check = r#"{"check":"schema","paths":["**"],"schema":"s.json"}"#;
    let texts = |redaction: &str| {
        let more = format!(r#""report":{redaction},"#);
        let report = sides.report_with(check, &more, None);
        assert_eq!(report.outcome, Status::Fail);
        [
            analysis::json(&report).unwrap(),
            report.markdown(),
            report.junit(),
            report.html(),
        ]
    };
    for text in texts("{}") {
        assert!(!text.contains("hunter2"), "{text}");
        assert!(
            text.contains("password") && text.contains("red-7"),
            "{text}"
        );
    }
    for text in texts(r#"{"hide_paths":["private/"]}"#) {
        assert!(
            !text.contains("rocket") && !text.contains("red-7"),
            "{text}"
        );
        assert!(text.contains("password"), "{text}");
    }
}

/// Names and values of files cannot make a link, a tag or a mention of a report.
#[test]
fn a_report_shows_what_files_hold_as_it_is() {
    let nasty = r#"{"a|b":"<script>alert(1)</script> [x](http://e) `@someone` ]]>"}"#;
    let sides = Sides::new(&[("名前 `x`.json", None, Some(nasty))]);
    let checks = r#"{"check":"field_limits","name":"<b> @all | *","paths":["*"],"fields":[{"path":"$.*","max":5}]}"#;
    let report = sides.report(checks);
    let html = report.html();
    assert!(
        !html.contains("<script>") && !html.contains("<b>"),
        "{html}"
    );
    let markdown = report.markdown();
    assert!(markdown.contains("`` 名前 `x`.json ``"), "{markdown}");
    assert!(!markdown.contains("@all"), "{markdown}");
    assert!(markdown.contains(r"\<b\> \@"), "{markdown}");
    let junit = report.junit();
    let doc = semantic::parse(&junit, semantic::Format::Xml).unwrap();
    assert_eq!(doc.children.len(), 1, "{junit}");
    assert!(junit.contains("名前"), "{junit}");
}

/// The counts of a JUnit file are those of its elements, which is what CI systems go by.
#[test]
fn junit_has_a_failure_an_error_or_nothing_for_each_check() {
    let sides = Sides::new(&[("a", Some("1"), None), ("b", Some("1"), Some("1"))]);
    let checks = r#"{"check":"no_deletions"},
        {"check":"no_deletions","level":"warn"},
        {"check":"reviewed"},
        {"check":"reviewed","level":"warn"},
        {"check":"no_conflicts"}"#;
    let report = sides.report(checks);
    let statuses: Vec<_> = report.checks.iter().map(|c| c.status).collect();
    use Status::*;
    assert_eq!(statuses, [Fail, Warn, NotEvaluated, NotEvaluated, Pass]);
    let junit = report.junit();
    let count = |what: &str| junit.matches(what).count();
    assert_eq!(count(r#"tests="5" failures="1" errors="1""#), 2, "{junit}");
    assert_eq!(
        [
            count("<testcase"),
            count("<failure"),
            count("<error"),
            count("<system-out")
        ],
        [5, 1, 1, 2]
    );
    // Without the one that fails, what is left to decide is the one not evaluated.
    let report = sides.report(r#"{"check":"reviewed"},{"check":"no_deletions","level":"warn"}"#);
    assert_eq!((report.outcome, report.exit_code()), (NotEvaluated, 3));
    let report = sides.report(r#"{"check":"reviewed","level":"warn"},{"check":"complete"}"#);
    assert_eq!((report.outcome, report.exit_code()), (Warn, 0));
}

/// Reports and policies meet the schemas that `samples/policy` has of them, and what the program
/// refuses the schema refuses too, so an editor that knows it tells of the same mistakes.
#[test]
fn policies_and_reports_meet_their_schemas() {
    use crate::core::semantic::schema::{Schema, Status as Met};
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/policy");
    let schema = |name: &str| Schema::load(&samples.join(name)).unwrap();
    let [policy, report] = ["policy.schema.json", "report.schema.json"].map(schema);
    let check = |schema: &Schema, text: &str| {
        let checked = schema.validate(text, semantic::Format::Json).unwrap();
        (checked.status, checked.first())
    };
    let release = std::fs::read_to_string(samples.join("release.policy.json")).unwrap();
    assert_eq!(check(&policy, &release).0, Met::Valid);
    // As the program writes it, with every field that there is.
    let written = serde_json::to_string(&Policy::parse(&release).unwrap()).unwrap();
    assert_eq!(check(&policy, &written).0, Met::Valid, "{written}");
    for text in REFUSED.iter().map(|(text, _)| text) {
        let said = check(&policy, text);
        // A schema cannot tell a path that leaves the folder, a named filter, or two limits
        // that exclude each other.
        let told = !text.contains("../x") && !text.contains("[F]");
        assert_eq!(said.0 == Met::Invalid, told, "{text}: {said:?}");
    }

    let sides = Sides::new(&[
        ("設定.json", Some(r#"{"a":1}"#), Some(r#"{"a":7}"#)),
        ("secret/gone", Some("text"), None),
        ("x", Some("1"), Some("<<<<<<< x")),
    ]);
    let checks = r#"{"check":"no_conflicts"},{"check":"no_deletions"},{"check":"complete"},
        {"check":"reviewed","level":"warn"},{"check":"merge_verified"},
        {"check":"field_limits","paths":["*.json"],"fields":[{"path":"$.a","max":5}]}"#;
    let redactions = [
        "",
        r#""report":{"hide_paths":["secret/"],"hide_values":true},"#,
    ];
    for more in redactions {
        let made = sides.report_with(checks, more, None);
        let text = analysis::json(&made).unwrap();
        assert_eq!(check(&report, &text), (Met::Valid, None), "{text}");
        check_junit(&made);
    }
}

/// Whether `report` as JUnit XML has only the elements and attributes of the schema that Jenkins
/// publishes for it, in their order, with counts that are right.
fn check_junit(report: &Report) {
    use crate::core::semantic::Node;
    let xml = report.junit();
    let doc = semantic::parse(&xml, semantic::Format::Xml).unwrap();
    let allowed = |name: &str| -> (&[&str], &[&str]) {
        match name {
            "testsuites" => (&["name", "tests", "failures", "errors"], &["testsuite"]),
            "testsuite" => (
                &["name", "tests", "failures", "errors", "skipped"],
                &["properties", "testcase"],
            ),
            "properties" => (&[], &["property"]),
            "property" => (&["name", "value"], &[]),
            "testcase" => (&["name", "classname"], &["failure", "error", "system-out"]),
            "failure" | "error" => (&["type", "message"], &[]),
            "system-out" => (&[], &[]),
            other => panic!("{other} is no element of JUnit XML"),
        }
    };
    fn walk<'a>(node: &'a Node, visit: &mut impl FnMut(&'a Node)) {
        visit(node);
        node.children.values().for_each(|child| walk(child, visit));
    }
    fn element(node: &Node) -> Option<&str> {
        let name = node.value.as_deref().filter(|_| node.kind == "element")?;
        name.strip_prefix("{}")
    }
    let mut counts = BTreeMap::<String, usize>::new();
    walk(&doc, &mut |node| {
        let Some(name) = element(node) else {
            return;
        };
        *counts.entry(name.to_owned()).or_default() += 1;
        let (attributes, children) = allowed(name);
        for (key, child) in &node.children {
            if let Some(attribute) = key.strip_prefix("/@{}") {
                assert!(attributes.contains(&attribute), "{name} {attribute}");
            } else if let Some(inner) = element(child) {
                assert!(children.contains(&inner), "{name} {inner}");
            }
        }
    });
    let count = |name: &str| counts.get(name).copied().unwrap_or(0);
    assert_eq!(count("testcase"), report.checks.len());
    let of = |status| report.checks.iter().filter(|c| c.status == status).count();
    assert_eq!(count("failure"), of(Status::Fail));
    let errors =
        |c: &&report::CheckResult| c.status == Status::NotEvaluated && c.level == Level::Fail;
    assert_eq!(count("error"), report.checks.iter().filter(errors).count());
}

/// The decisions of a saved folder review are read from its file, with the rules it was made
/// under.
#[test]
fn a_saved_review_counts() {
    use crate::core::{filter::FileFilter, folder, review};
    let sides = Sides::new(&[
        ("a.c", Some("1\n"), Some("2\n")),
        ("same.c", Some("="), Some("=")),
    ]);
    let options = DiffOptions {
        ignore_blank_lines: true,
        ..DiffOptions::default()
    };
    let roots = ["left", "right"].map(|side| sides.dir.path().join(side));
    let fopts = folder::FolderOptions::default();
    let items = folder::Scanner {
        roots: &roots,
        filter: &FileFilter::default(),
        fopts: &fopts,
        dopts: &options,
        progress: &folder::Progress::default(),
    }
    .run();
    let mut workspace = review_state::Workspace::default();
    workspace.bind_policy(&options, &fopts, "*.*");
    workspace.entries = sides.review(&["a.c"], &options).entries;
    let path = sides.dir.path().join("team.oxmreview");
    let capture = review::Capture {
        roots: &roots,
        labels: &["Left".into(), "Right".into()],
        items: &items.iter().collect::<Vec<_>>(),
        options: &options,
        folder: &fopts,
        filter: "*.*",
        notes: &BTreeMap::new(),
    };
    review::save_with_workspace(&path, capture, &workspace).unwrap();
    let review = Review::load(&path).unwrap();
    let report = sides.report_with(r#"{"check":"reviewed"}"#, "", Some(&review));
    assert_eq!(report.outcome, Status::Pass, "{report:?}");
    assert_eq!(report.files.last().unwrap().name, "review");
    sides.write("right/a.c", "3\n");
    let report = sides.report_with(r#"{"check":"reviewed"}"#, "", Some(&review));
    assert_eq!(whats(&report).1, [(What::ReviewOutdated, "a.c")]);
}
