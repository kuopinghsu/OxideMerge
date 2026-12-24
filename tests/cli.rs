//! The command line end to end: the built program compares, writes reports and patches, and
//! exits with 0 (identical), 1 (different) or 2 (error). Every run gets settings of its own, so
//! the options of whoever runs the tests do not change the results.

use std::path::Path;
use std::process::{Command, Output};

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn oxidemerge(dir: &Path, args: &[&str]) -> Run {
    oxidemerge_with_env(dir, args, &[])
}

fn oxidemerge_with_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
    let config = dir.join(".config");
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new(env!("CARGO_BIN_EXE_oxidemerge"))
        .args(args)
        .current_dir(dir)
        .env("OXIDEMERGE_CONFIG_DIR", &config)
        .envs(env.iter().copied())
        .output()
        .expect("the program runs");
    Run {
        code: status.code().expect("the program exits by itself"),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    }
}

fn files(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn read(p: impl AsRef<Path>) -> String {
    let p = p.as_ref();
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn text_compares_exit_with_whether_files_differ() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[
            ("a.txt", "one\ntwo\nthree\n"),
            ("same.txt", "one\ntwo\nthree\n"),
            ("b.txt", "one\n2\nthree\n"),
            ("spaced.txt", "one\ntwo  \nthree\n"),
        ],
    );
    let same = oxidemerge(d, &["--cli", "a.txt", "same.txt"]);
    assert_eq!(
        (same.code, same.stdout.as_str()),
        (0, ""),
        "{}",
        same.stderr
    );

    let diff = oxidemerge(d, &["--cli", "a.txt", "b.txt"]);
    assert_eq!(diff.code, 1, "{}", diff.stderr);
    assert!(diff.stdout.contains("@@ -1,3 +1,3 @@"), "{}", diff.stdout);
    assert!(diff.stdout.contains("\n-two\n+2\n"), "{}", diff.stdout);

    assert_eq!(oxidemerge(d, &["--cli", "a.txt", "spaced.txt"]).code, 1);
    let ignored = oxidemerge(d, &["--cli", "--ignore-ws", "all", "a.txt", "spaced.txt"]);
    assert_eq!(ignored.code, 0, "{}", ignored.stdout);
}

#[test]
fn errors_exit_with_2_and_name_the_file() {
    let d = tmp();
    let d = d.path();
    files(d, &[("a.txt", "one\n")]);
    let run = oxidemerge(d, &["--cli", "a.txt", "nowhere.txt"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("nowhere.txt"), "{}", run.stderr);

    let run = oxidemerge(d, &["--cli", "a.txt"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.starts_with("error:"), "{}", run.stderr);

    let run = oxidemerge(d, &["--cli", "--rules", "no such rules", "a.txt", "a.txt"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("no such rules"), "{}", run.stderr);

    // Two or three sides at most, for files and folders alike.
    std::fs::create_dir_all(d.join("f")).unwrap();
    for args in [["a.txt"; 4], ["f"; 4]] {
        let mut all = vec!["--cli"];
        all.extend(args);
        let run = oxidemerge(d, &all);
        assert_eq!(run.code, 2, "{args:?}");
        assert!(run.stderr.contains("4 were given"), "{}", run.stderr);
    }
}

#[test]
fn patches_are_written_in_each_style() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[("a.txt", "one\ntwo\nthree\n"), ("b.txt", "one\n2\nthree\n")],
    );
    let styles = [
        ("unified", "\n-two\n+2\n"),
        ("context", "\n! two\n"),
        ("normal", "2c2\n< two\n---\n> 2\n"),
    ];
    for (style, expected) in styles {
        let out = format!("{style}.patch");
        let run = oxidemerge(
            d,
            &["--patch", &out, "--patch-style", style, "a.txt", "b.txt"],
        );
        assert_eq!(run.code, 1, "{style}: {}", run.stderr);
        let patch = read(d.join(&out));
        assert!(patch.contains(expected), "{style}:\n{patch}");
    }
    let run = oxidemerge(
        d,
        &["--patch", "zero.patch", "--context", "0", "a.txt", "b.txt"],
    );
    assert_eq!(run.code, 1);
    assert!(read(d.join("zero.patch")).contains("@@ -2 +2 @@\n-two\n+2\n"));
}

#[test]
fn outputs_that_cannot_be_written_leave_no_file() {
    let d = tmp();
    let d = d.path();
    files(d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    for flag in ["--patch", "--report"] {
        let out = d.join("missing").join("out.html");
        let run = oxidemerge(d, &[flag, out.to_str().unwrap(), "a.txt", "b.txt"]);
        assert_eq!(run.code, 2, "{flag}");
        assert!(run.stderr.contains("out.html"), "{flag}: {}", run.stderr);
        assert!(!out.exists());
    }
}

fn folders(d: &Path) {
    files(
        d,
        &[
            ("left/same.txt", "same\n"),
            ("left/changed.txt", "left <b>\n"),
            ("left/only-left.txt", "x\n"),
            ("left/sub/deep.txt", "deep\n"),
            ("right/same.txt", "same\n"),
            ("right/changed.txt", "right\n"),
            ("right/sub/deep.txt", "deeper\n"),
        ],
    );
}

#[test]
fn structured_files_compare_by_structure_in_folders_and_three_ways() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[
            ("left/conf.json", "{\"a\": 1, \"b\": 2}"),
            ("right/conf.json", "{\n  \"b\": 2,\n  \"a\": 1\n}\n"),
            ("l.yaml", "port: 8080\nmode: fast\n"),
            ("base.yaml", "port: 80\nmode: slow\n"),
            ("r.yaml", "port: 80\nmode: safe\n"),
            ("broken.yaml", "port: [80\n"),
        ],
    );
    assert_eq!(oxidemerge(d, &["--cli", "-r", "left", "right"]).code, 1);
    let run = oxidemerge(d, &["--cli", "-r", "--structured", "left", "right"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);

    let run = oxidemerge(d, &["--semantic", "l.yaml", "base.yaml", "r.yaml"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let report: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
    let states: Vec<_> = report["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["path"].as_str().unwrap(), e["state"].as_str().unwrap()))
        .collect();
    assert_eq!(
        states,
        [("$[\"mode\"]", "conflict"), ("$[\"port\"]", "left")]
    );
    let same = oxidemerge(d, &["--semantic", "base.yaml", "base.yaml", "base.yaml"]);
    assert_eq!(same.code, 0, "{}{}", same.stdout, same.stderr);
    let bad = oxidemerge(d, &["--semantic", "l.yaml", "base.yaml", "broken.yaml"]);
    assert_eq!(bad.code, 2, "{}", bad.stdout);
}

#[test]
fn folder_compares_list_and_report_the_differences() {
    let d = tmp();
    let d = d.path();
    folders(d);
    let run = oxidemerge(d, &["--cli", "-r", "left", "right"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    for name in ["changed.txt", "only-left.txt", "deep.txt"] {
        assert!(run.stdout.contains(name), "{name}:\n{}", run.stdout);
    }
    assert!(!run.stdout.contains("same.txt"), "{}", run.stdout);

    let same = oxidemerge(d, &["--cli", "-r", "left", "left"]);
    assert_eq!(same.code, 0, "{}", same.stdout);

    for (out, marker) in [
        ("report.html", "<html"),
        ("report.csv", "changed.txt,"),
        ("report.txt", "only-left.txt"),
    ] {
        let run = oxidemerge(d, &["--report", out, "-r", "left", "right"]);
        assert_eq!(run.code, 1, "{out}: {}", run.stderr);
        let text = read(d.join(out));
        assert!(text.contains(marker), "{out}:\n{text}");
    }

    let run = oxidemerge(
        d,
        &[
            "--report",
            "diffs.html",
            "--report-diffs",
            "-r",
            "left",
            "right",
        ],
    );
    assert_eq!(run.code, 1);
    let html = read(d.join("diffs.html"));
    assert!(html.contains("left &lt;b&gt;"), "file text is not escaped");
    assert!(!html.contains("left <b>"));
}

#[test]
fn reports_are_written_as_xml_and_slideshows() {
    let d = tmp();
    let d = d.path();
    folders(d);
    // Folder compares.
    let run = oxidemerge(d, &["--report", "f.xml", "-r", "left", "right"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let xml = read(d.join("f.xml"));
    assert!(
        xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"),
        "{xml}"
    );
    assert!(xml.contains("type=\"folder\""), "{xml}");
    assert!(xml.contains("path=\"only-left.txt\"") && xml.contains("status=\"unique\""));
    let run = oxidemerge(
        d,
        &["--report", "f.html", "--slideshow", "-r", "left", "right"],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    let slides = read(d.join("f.html"));
    assert!(
        slides.contains("<section class=\"title\">"),
        "a title slide"
    );
    assert!(
        slides.contains("changed.txt"),
        "a slide for the changed file"
    );

    // Text compares.
    files(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\nTWO\n")]);
    let run = oxidemerge(d, &["--report", "t.xml", "a.txt", "b.txt"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let xml = read(d.join("t.xml"));
    assert!(
        xml.contains("type=\"text\"") && xml.contains("kind=\"changed\""),
        "{xml}"
    );
    assert!(xml.contains("<line number=\"2\">TWO</line>"), "{xml}");
    let run = oxidemerge(d, &["--report", "t.html", "--slideshow", "a.txt", "b.txt"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    // Title, one difference, end.
    assert_eq!(read(d.join("t.html")).matches("<section").count(), 3);

    // A slideshow is HTML: other report types say so and are written as asked.
    let run = oxidemerge(d, &["--report", "t2.xml", "--slideshow", "a.txt", "b.txt"]);
    assert!(
        run.stderr.contains("--slideshow only applies"),
        "{}",
        run.stderr
    );
    assert!(read(d.join("t2.xml")).contains("<comparison "));
}

#[test]
fn html_reports_come_in_three_details() {
    let d = tmp();
    let d = d.path();
    let long: String = (0..1000).map(|i| format!("{i}\n")).collect();
    files(
        d,
        &[
            ("left/f.txt", &long),
            ("right/f.txt", "other\n"),
            ("a.txt", &long),
            ("b.txt", "other\n"),
        ],
    );
    let folder = |detail: &str, out: &str| {
        let args = [
            "--report",
            out,
            "--report-diffs",
            "--report-detail",
            detail,
            "-r",
            "left",
            "right",
        ];
        let run = oxidemerge(d, &args);
        assert_eq!(run.code, 1, "{}", run.stderr);
        read(d.join(out))
    };
    let summary = folder("summary", "s.html");
    assert!(!summary.contains("class=\"hunk"));
    assert!(summary.contains("id=\"completeness\""));
    let full = folder("full", "f.html");
    assert!(full.contains("<td class=\"n\">1000</td>"), "every row");
    let standard = folder("standard", "d.html");
    assert!(
        !standard.contains("<td class=\"n\">1000</td>"),
        "400 rows a block"
    );

    let run = oxidemerge(
        d,
        &[
            "--report",
            "t.html",
            "--report-detail",
            "full",
            "a.txt",
            "b.txt",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(read(d.join("t.html")).contains("<td class=\"n\">1000</td>"));
    // Only HTML reports have it, and saying so is not an error.
    let run = oxidemerge(
        d,
        &[
            "--report",
            "t.xml",
            "--report-detail",
            "full",
            "a.txt",
            "b.txt",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run
        .stderr
        .contains("--report-detail only applies to .html reports"));
}

#[cfg(unix)]
#[test]
fn file_names_in_reports_are_escaped() {
    let d = tmp();
    let d = d.path();
    let name = "<img src=x onerror=alert(1)>.txt";
    files(
        d,
        &[
            (&format!("left/{name}"), "a\n"),
            (&format!("right/{name}"), "b\n"),
        ],
    );
    for args in [
        &[
            "--report",
            "folder.html",
            "--report-diffs",
            "-r",
            "left",
            "right",
        ][..],
        &[
            "--report",
            "file.html",
            &format!("left/{name}"),
            &format!("right/{name}"),
        ],
    ] {
        let run = oxidemerge(d, args);
        assert_eq!(run.code, 1, "{}", run.stderr);
        let html = read(d.join(args[1]));
        assert!(
            html.contains("&lt;img src=x onerror=alert(1)&gt;"),
            "{}",
            args[1]
        );
        assert!(!html.contains("<img src=x"), "{}", args[1]);
    }
}

#[test]
fn folder_patches_cover_every_changed_text_file() {
    let d = tmp();
    let d = d.path();
    folders(d);
    let run = oxidemerge(d, &["--patch", "all.patch", "-r", "left", "right"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let patch = read(d.join("all.patch"));
    for part in [
        "changed.txt",
        "-left <b>",
        "+right",
        "sub/deep.txt",
        "only-left.txt",
    ] {
        assert!(patch.contains(part), "{part}:\n{patch}");
    }
}

/// A folder's patch leaves out what it cannot write and says so on the error output. Files
/// that are not text, such as pictures and documents, are only noted, so the run still ends
/// as a compare with differences; a text file whose changes are missing is an error, and the
/// run ends with 2. The patch is written either way.
#[test]
fn folder_patches_note_files_that_are_not_text_and_fail_on_lost_text() {
    let d = tmp();
    let d = d.path();
    let write = |name: &str, bytes: &[u8]| {
        let p = d.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    write("left/a.txt", b"old\n");
    write("right/a.txt", b"new\n");
    // A picture and a document, which no text patch holds. Real files: one the compare
    // cannot read at all is an error of its own.
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    for side in ["left", "right"] {
        for (from, to) in [
            ("web/images/van-layout.png", "p.png"),
            ("docs/report.pdf", "r.pdf"),
        ] {
            let source = samples.join(side).join(from);
            if source.exists() {
                write(&format!("{side}/{to}"), &std::fs::read(source).unwrap());
            }
        }
    }
    let run = oxidemerge(d, &["--patch", "notes.patch", "-r", "left", "right"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(read(d.join("notes.patch")).contains("+new"));
    assert!(
        // In English whatever language the window is in.
        run.stderr
            .contains("note: r.pdf left out of the patch: not a text file"),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains("error:"), "{}", run.stderr);

    // A text file in windows-1252, which a text patch cannot hold: its changes are lost.
    write("left/latin.txt", b"caf\xe9 1\n");
    write("right/latin.txt", b"caf\xe9 2\n");
    let run = oxidemerge(d, &["--patch", "lost.patch", "-r", "left", "right"]);
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(read(d.join("lost.patch")).contains("+new"), "still written");
    assert!(
        run.stderr.contains("error: latin.txt left out"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("changes of 1 text file\n")
            || run.stderr.contains("changes of 1 text file\r\n"),
        "{}",
        run.stderr
    );
}

#[test]
fn three_way_compares_list_their_blocks() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[
            ("left.txt", "a\nleft\nc\n"),
            ("base.txt", "a\nb\nc\n"),
            ("right.txt", "a\nright\nc\n"),
        ],
    );
    let run = oxidemerge(d, &["--cli", "left.txt", "base.txt", "right.txt"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("Conflict: left 2-2, middle 2-2, right 2-2"),
        "{}",
        run.stdout
    );
}

#[test]
fn binary_files_report_the_ranges_that_differ() {
    let d = tmp();
    let d = d.path();
    std::fs::write(d.join("a.bin"), [0u8, 1, 2, 3, 4, 5, 6, 7]).unwrap();
    std::fs::write(d.join("b.bin"), [0u8, 1, 9, 9, 4, 5, 6, 7]).unwrap();
    let run = oxidemerge(d, &["--cli", "a.bin", "b.bin"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("0x00000002-0x00000003 differ"),
        "{}",
        run.stdout
    );
    let same = oxidemerge(d, &["--cli", "a.bin", "a.bin"]);
    assert_eq!(same.code, 0);
}

/// Images are compared by their pixels, as in the window, unless another way is asked for.
/// Files read in parts give the exit codes, patches and byte ranges that files held do.
#[test]
fn outputs_never_replace_a_compared_file_or_each_other() {
    let d = tmp();
    let d = d.path();
    files(d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    std::fs::hard_link(d.join("b.txt"), d.join("same.txt")).unwrap();
    for args in [
        &["--report", "a.txt", "a.txt", "b.txt"][..],
        &["--patch", "./b.txt", "a.txt", "b.txt"],
        &["--patch", "same.txt", "a.txt", "b.txt"],
        &[
            "--large-files",
            "always",
            "--report",
            "b.txt",
            "a.txt",
            "b.txt",
        ],
        &[
            "--report",
            "out.txt",
            "--patch",
            "./out.txt",
            "a.txt",
            "b.txt",
        ],
    ] {
        let run = oxidemerge(d, args);
        assert_eq!(run.code, 2, "{args:?}: {}", run.stderr);
        assert!(run.stderr.contains("cannot"), "{args:?}: {}", run.stderr);
        assert_eq!(
            (read(d.join("a.txt")), read(d.join("b.txt"))),
            ("one\n".into(), "two\n".into())
        );
        assert!(!d.join("out.txt").exists());
    }
    // Nor a file that two folders have, but an earlier report in one of them is written anew.
    files(d, &[("l/a.txt", "one\n"), ("r/a.txt", "two\n")]);
    let run = oxidemerge(d, &["--report", "l/a.txt", "l", "r"]);
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert_eq!(read(d.join("l/a.txt")), "one\n");
    for _ in 0..2 {
        let run = oxidemerge(d, &["--report", "l/report.html", "l", "r"]);
        assert_eq!(run.code, 1, "{}", run.stderr);
    }
    // Two names of one file that is not there yet.
    if cfg!(any(windows, target_os = "macos")) {
        let args = [
            "--report", "OUT.html", "--patch", "out.html", "a.txt", "b.txt",
        ];
        assert_eq!(oxidemerge(d, &args).code, 2);
        assert!(!d.join("out.html").exists());
    }
    // A job says so as well.
    let job = r#"{"version":1,"jobs":[{"left":"a.txt","right":"b.txt","report":"a.txt"}]}"#;
    files(d, &[("job.json", job)]);
    assert_eq!(oxidemerge(d, &["--job", "job.json"]).code, 2);
    assert_eq!(read(d.join("a.txt")), "one\n");
}

/// Runs Git in `dir`, whatever its settings are here; none where it is not installed.
fn git_in(dir: &Path, args: &[&str]) -> Option<bool> {
    let all = [
        "user.name=t",
        "user.email=t@example.com",
        "core.autocrlf=false",
    ];
    let mut run = Command::new("git");
    for setting in all.iter().chain(&["protocol.file.allow=always"]) {
        run.args(["-c", setting]);
    }
    run.env("GIT_CONFIG_GLOBAL", dir.join(".no-config"));
    let out = run.args(args).current_dir(dir).output().ok()?;
    Some(out.status.success())
}

/// The `.git` file of a linked worktree or a submodule is no file of the project: a checkout
/// without changes is the same as its commit.
#[test]
fn the_git_file_of_a_worktree_is_not_compared() {
    let d = tmp();
    let d = d.path();
    let checks = r#"{"version": 1, "checks": [{"check": "no_deletions"},
        {"check": "max_changed_files", "max": 0}, {"check": "complete"}]}"#;
    files(d, &[("repo/a.txt", "one\n"), ("policy.json", checks)]);
    let repo = d.join("repo");
    for args in [
        &["init", "-q"][..],
        // For the Git that OxideMerge runs too: Git for Windows writes CRLF by itself.
        &["config", "core.autocrlf", "false"],
        &["add", "."],
        &["commit", "-qm", "one"],
        &["worktree", "add", "-q", "--detach", "../tree"],
    ] {
        assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
    }
    assert!(d.join("tree/.git").is_file());
    for [left, right] in [["tree", "git:HEAD:tree"], ["git:HEAD:tree", "tree"]] {
        let sides = ["--baseline-left", left, "--baseline-right", right];
        let r = oxidemerge(
            d,
            &[&["--check-policy", "policy.json"][..], &sides].concat(),
        );
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        let r = oxidemerge(d, &sides);
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    }
}

/// Copies of revisions and unpacked archives are compared in the place of what was given: a file
/// there is still one that a report never replaces.
#[test]
fn outputs_never_replace_what_copies_were_made_of() {
    let d = tmp();
    let d = d.path();
    // An archive against a folder: what it holds is known only once it is unpacked.
    files(d, &[("A/f.txt", "two\n")]);
    let mut w = zip::ZipWriter::new(std::fs::File::create(d.join("b.zip")).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    w.start_file("f.txt", options).unwrap();
    std::io::Write::write_all(&mut w, b"one\n").unwrap();
    w.finish().unwrap();
    let run = oxidemerge(d, &["--cli", "b.zip", "A", "--patch", "A/f.txt"]);
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert_eq!(read(d.join("A/f.txt")), "two\n");

    // The patches of two JSON files and their report, by other names for one file.
    files(d, &[("1.json", "{\"a\":1}"), ("2.json", "{\"a\":2}")]);
    let other = if cfg!(any(windows, target_os = "macos")) {
        "OUT.json"
    } else {
        "./out.json"
    };
    for outputs in [
        ["--json-patch", "out.json", "--report", other],
        ["--json-patch", "out.json", "--merge-patch", other],
        ["--json-patch", "out.json", "--report", "A/../out.json"],
    ] {
        let run = oxidemerge(
            d,
            &[&["--semantic", "1.json", "2.json"][..], &outputs].concat(),
        );
        assert_eq!(run.code, 2, "{outputs:?}: {}", run.stderr);
        assert!(!d.join("out.json").exists(), "{outputs:?}");
    }

    #[cfg(unix)]
    {
        // A link in a compared folder is one of its files, though it leads out of it.
        files(
            d,
            &[
                ("ext/data.txt", "data\n"),
                ("L/l.txt", "one\n"),
                ("R/x", ""),
            ],
        );
        std::os::unix::fs::symlink("../ext/data.txt", d.join("R/l.txt")).unwrap();
        let run = oxidemerge(d, &["--cli", "L", "R", "--report", "R/l.txt"]);
        assert_eq!(run.code, 2, "{}", run.stderr);
        assert_eq!(read(d.join("ext/data.txt")), "data\n");
        // A device takes any number of them.
        let null = ["--report", "/dev/null", "--patch", "/dev/null"];
        let run = oxidemerge(d, &[&["--cli", "L/l.txt", "A/f.txt"][..], &null].concat());
        assert_eq!(run.code, 1, "{}", run.stderr);
    }

    let repo = d.join("repo");
    files(&repo, &[("a.txt", "one\n"), ("sub/b.txt", "one\n")]);
    if git_in(&repo, &["init", "-q"]).is_none() {
        eprintln!("Git is not installed; the rest is skipped");
        return;
    }
    assert_eq!(git_in(&repo, &["add", "."]), Some(true));
    assert_eq!(git_in(&repo, &["commit", "-q", "-m", "first"]), Some(true));
    files(&repo, &[("a.txt", "two\n"), ("sub/b.txt", "two\n")]);
    let states = [
        "--cli",
        "-r",
        "--rev-left",
        "HEAD",
        "--rev-right",
        "WORKTREE",
    ];
    for more in [
        [".", "--patch", "a.txt"],
        [".", "--report", "sub/b.txt"],
        ["sub", "--patch", "sub/b.txt"],
        ["a.txt", "--patch", "a.txt"],
    ] {
        let run = oxidemerge(&repo, &[&states[..], &more].concat());
        assert_eq!(run.code, 2, "{more:?}: {}", run.stderr);
        assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
        let now = (read(repo.join("a.txt")), read(repo.join("sub/b.txt")));
        assert_eq!(now, ("two\n".into(), "two\n".into()), "{more:?}");
    }
    // An earlier report is in the working tree only, and is written anew.
    for _ in 0..2 {
        let more = [".", "--report", "report.html"];
        let run = oxidemerge(&repo, &[&states[..], &more].concat());
        assert_eq!(run.code, 1, "{}", run.stderr);
    }

    // What the copies are without is still in the revisions: files that did not change, and links
    // that lead out of the folder.
    let ok = |args: &[&str]| assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
    files(d, &[("out.txt", "outside\n")]);
    files(&repo, &[("same.txt", "same\n"), ("sub/was.txt", "x\n")]);
    #[cfg(unix)]
    for link in ["sub/link", "sub/lnk"] {
        std::os::unix::fs::symlink("../../out.txt", repo.join(link)).unwrap();
    }
    ok(&["add", "a.txt", "same.txt", "sub"]);
    ok(&["commit", "-q", "-m", "second"]);
    files(&repo, &[("a.txt", "three\n")]);
    if cfg!(unix) {
        std::fs::remove_file(repo.join("sub/lnk")).unwrap();
        files(&repo, &[("sub/lnk", "a file now\n")]);
    }
    ok(&["commit", "-q", "-a", "-m", "third"]);
    let mut kept = vec!["same.txt", "sub/was.txt", "a.txt"];
    if cfg!(any(windows, target_os = "macos")) {
        kept.push("SAME.txt");
    }
    if cfg!(unix) {
        kept.extend(["sub/link", "sub/lnk"]);
    }
    let texts = || {
        let names = ["same.txt", "sub/was.txt", "a.txt", "../out.txt"];
        names.map(|name| read(repo.join(name)))
    };
    let before = texts();
    for sides in [
        ["HEAD~1", "HEAD"],
        ["HEAD", "HEAD~1"],
        ["HEAD~1", "INDEX"],
        ["WORKTREE", "HEAD~1"],
    ] {
        for scope in ["full", "changed"] {
            for out in &kept {
                let sides = ["--rev-left", sides[0], "--rev-right", sides[1]];
                let more = ["--revision-scope", scope, ".", "--report", out];
                let run = oxidemerge(&repo, &[&["--cli", "-r"][..], &sides, &more].concat());
                assert_eq!(run.code, 2, "{sides:?} {more:?}: {}", run.stderr);
                assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
            }
            assert_eq!(texts(), before);
            // One that no revision has.
            let sides = ["--rev-left", sides[0], "--rev-right", sides[1]];
            let more = ["--revision-scope", scope, ".", "--report", "report.html"];
            let run = oxidemerge(&repo, &[&["--cli", "-r"][..], &sides, &more].concat());
            assert_eq!(run.code, 1, "{sides:?} {more:?}: {}", run.stderr);
        }
    }
    // Beside the working tree at a revision, too.
    for scope in ["full", "changed"] {
        let more = ["--cli", "-r", "--rev", "HEAD", ".", "--revision-scope"];
        for out in &kept {
            let run = oxidemerge(&repo, &[&more[..], &[scope, "--report", out]].concat());
            assert_eq!(run.code, 2, "{scope} {out}: {}", run.stderr);
            assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
            assert_eq!(texts(), before);
        }
        let run = oxidemerge(
            &repo,
            &[&more[..], &[scope, "--report", "report.html"]].concat(),
        );
        assert_eq!(run.code, 1, "{scope}: {}", run.stderr);
    }
}

/// Beside a revision, a folder is compared by what changed since, unless all is asked for.
#[test]
fn a_folder_is_compared_with_a_revision_by_its_changed_files() {
    let d = tmp();
    let repo = d.path().join("repo");
    files(
        &repo,
        &[("a.txt", "1\n"), ("sub/b.txt", "1\n"), ("c.txt", "1\n")],
    );
    if git_in(&repo, &["init", "-q"]).is_none() {
        eprintln!("Git is not installed; skipped");
        return;
    }
    assert_eq!(git_in(&repo, &["add", "-A"]), Some(true));
    assert_eq!(git_in(&repo, &["commit", "-q", "-m", "1"]), Some(true));
    let run = |more: &[&str]| {
        let args = [&["--cli", "--lang", "en", "-r", "repo"], more].concat();
        oxidemerge(d.path(), &args)
    };
    let note = "3 unchanged files left out";
    let same = run(&["--rev", "HEAD"]);
    assert_eq!(same.code, 0, "{}{}", same.stdout, same.stderr);
    assert!(same.stderr.contains(note), "{}", same.stderr);

    files(&repo, &[("sub/b.txt", "2\n")]);
    let changed = run(&["--rev", "HEAD"]);
    assert_eq!(changed.code, 1, "{}", changed.stderr);
    assert!(changed.stdout.contains("b.txt"), "{}", changed.stdout);
    assert!(!changed.stdout.contains("a.txt"), "{}", changed.stdout);
    let note = "2 unchanged files left out";
    assert!(changed.stderr.contains(note), "{}", changed.stderr);
    let asked = run(&["--rev", "HEAD", "--revision-scope", "changed"]);
    assert_eq!((asked.code, asked.stderr), (1, changed.stderr));

    let whole = run(&["--rev", "HEAD", "--revision-scope", "full"]);
    assert_eq!(whole.code, 1, "{}", whole.stderr);
    assert!(!whole.stderr.contains("left out"), "{}", whole.stderr);
    assert!(whole.stdout.contains("b.txt"), "{}", whole.stdout);
    let alone = run(&["--revision-scope", "full"]);
    assert_eq!(alone.code, 2, "{}", alone.stderr);
    assert!(alone.stderr.contains("--revision-scope needs --rev"));
}

/// A link that leads out of the folder cannot be copied, but that it leads elsewhere now, or that
/// it is a file, is a difference.
#[cfg(unix)]
#[test]
fn a_link_that_leads_out_counts_when_it_changed() {
    let d = tmp();
    let d = d.path();
    let run = |dir: &Path, program: &str, args: &[&str]| {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(dir).env("HGRCPATH", "");
        cmd.output().ok().map(|out| out.status.success())
    };
    let ok = |dir: &Path, program: &str, args: &[&str]| {
        assert_eq!(run(dir, program, args), Some(true), "{program} {args:?}");
    };
    // Four states: a link, the same one, one that leads elsewhere, and a file.
    let state = |dir: &Path, n: usize| {
        files(dir, &[("n.txt", &n.to_string())]);
        if n == 1 {
            files(dir, &[("s/a.txt", "same\n")]);
        }
        let at = dir.join("s/lnk");
        if n != 2 {
            let _ = std::fs::remove_file(&at);
        }
        match n {
            1 => std::os::unix::fs::symlink("../../out.txt", at).unwrap(),
            3 => std::os::unix::fs::symlink("../../other.txt", at).unwrap(),
            4 => files(dir, &[("s/lnk", "a file now\n")]),
            _ => {}
        }
    };
    let compare = |dir: &Path, sides: &[&str], differs: bool, env: &[(&str, &str)]| {
        let args = [&["--cli", "--lang", "en", "-r", "s"], sides].concat();
        let run = oxidemerge_with_env(dir, &args, env);
        let told = format!("{args:?}: {}{}", run.stdout, run.stderr);
        assert_eq!(run.code, i32::from(differs), "{told}");
        let note = "not the same on both sides: lnk";
        assert_eq!(run.stderr.contains(note), differs, "{told}");
        // One that did not change can be among those that are only counted.
        let counted = sides.contains(&"changed") || sides[0] == "--rev" && sides.len() == 2;
        assert!(counted && !differs || run.stderr.contains("lnk"), "{told}");
    };
    let compare_rev = |dir: &Path, rev: &str, differs: bool| {
        compare(dir, &["--rev", rev], differs, &[]);
        let whole = ["--rev", rev, "--revision-scope", "full"];
        compare(dir, &whole, differs, &[]);
    };
    // The names of the four revisions, the last of them the working copy's.
    let all = |dir: &Path, vcs: &str, revs: [&str; 4], env: &[(&str, &str)]| {
        for (a, b, scope) in [
            (0, 1, "full"),
            (0, 1, "changed"),
            (1, 2, "changed"),
            (3, 2, "full"),
        ] {
            let sides = ["--rev-left", revs[a], "--rev-right", revs[b]];
            let more = ["--vcs", vcs, "--revision-scope", scope];
            compare(dir, &[sides, more].concat(), (a, b) != (0, 1), env);
        }
    };

    let with_git = || {
        let git = d.join("git");
        std::fs::create_dir(&git).unwrap();
        if git_in(&git, &["init", "-q"]) == Some(true) {
            for n in 1..=4 {
                state(&git, n);
                assert_eq!(git_in(&git, &["add", "-A"]), Some(true));
                assert_eq!(git_in(&git, &["commit", "-q", "-m", "x"]), Some(true));
            }
            all(&git, "git", ["HEAD~3", "HEAD~2", "HEAD~1", "HEAD"], &[]);
            compare_rev(&git, "HEAD~1", true);
            state(&git, 3);
            compare_rev(&git, "HEAD~1", false);
            compare_rev(&git, "HEAD~2", true);
            let sides = ["--rev-left", "HEAD~1", "--rev-right", "WORKTREE"];
            compare(&git, &sides, false, &[]);
        }
    };
    let with_mercurial = || {
        let hg = d.join("hg");
        std::fs::create_dir(&hg).unwrap();
        if run(&hg, "hg", &["init"]) == Some(true) {
            for n in 1..=4 {
                state(&hg, n);
                ok(&hg, "hg", &["commit", "-q", "-A", "-u", "t", "-m", "x"]);
            }
            all(&hg, "hg", ["0", "1", "2", "3"], &[]);
            state(&hg, 3);
            compare_rev(&hg, "2", false);
            compare_rev(&hg, "1", true);
        }
    };
    let with_subversion = || {
        let (repo, wc) = (d.join("svn"), d.join("wc"));
        let [at, url] = [
            repo.display().to_string(),
            format!("file://{}", repo.display()),
        ];
        if run(d, "svnadmin", &["create", &at]) == Some(true) {
            ok(d, "svn", &["checkout", "-q", &url, "wc"]);
            for n in 1..=4 {
                if n > 2 {
                    ok(&wc, "svn", &["update", "-q"]);
                    ok(&wc, "svn", &["delete", "-q", "s/lnk"]);
                }
                state(&wc, n);
                ok(&wc, "svn", &["add", "-q", "--force", "s", "n.txt"]);
                ok(&wc, "svn", &["commit", "-q", "-m", "x"]);
            }
            all(&wc, "svn", ["1", "2", "3", "4"], &[]);
        }
    };
    let with_perforce = || {
        if let Some(server) = Perforce::new(&d.join("p4"), Path::new("/usr/bin/false")) {
            for n in 1..=4 {
                match n {
                    1 => {}
                    _ => server.ok(&["edit", "s/lnk"], ""),
                }
                if n > 1 {
                    server.ok(&["edit", "n.txt"], "");
                }
                state(&server.ws, n);
                match n {
                    1 => server.ok(&["add", "s/a.txt", "s/lnk", "n.txt"], ""),
                    4 => server.ok(&["reopen", "-t", "text", "s/lnk"], ""),
                    _ => {}
                }
                server.ok(&["submit", "-f", "submitunchanged", "-d", "x"], "");
            }
            let settings = server.settings();
            let mut env: Vec<_> = settings.iter().map(|(k, v)| (*k, &v[..])).collect();
            env.extend([("P4CONFIG", ""), ("P4ENVIRO", "/dev/null")]);
            all(&server.ws, "p4", ["1", "2", "3", "4"], &env);
            // A report does not replace what the depot has, by its name there.
            let sides = ["--rev-left", "1", "--rev-right", "4"];
            for (path, out) in [("//depot/s", "s/a.txt"), ("//depot/n.txt", "n.txt")] {
                let args = ["--cli", "-r", "--vcs", "p4", path, "--report", out];
                let run = oxidemerge_with_env(&server.ws, &[&args[..], &sides].concat(), &env);
                assert_eq!(run.code, 2, "{path}: {}", run.stderr);
                assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
            }
            assert_eq!(read(server.ws.join("s/a.txt")), "same\n");
            let args = [
                "--cli",
                "-r",
                "--vcs",
                "p4",
                "//depot/s",
                "--report",
                "s/new.txt",
            ];
            let run = oxidemerge_with_env(&server.ws, &[&args[..], &sides].concat(), &env);
            assert_eq!(run.code, 1, "{}", run.stderr);
        }
    };
    std::thread::scope(|s| {
        s.spawn(with_git);
        s.spawn(with_mercurial);
        s.spawn(with_subversion);
        s.spawn(with_perforce);
    });
}

/// The arguments that compare folder `path`, and what is said when `name`, which was left out, is
/// not the same. With one revision, in both scopes.
#[cfg(unix)]
fn left_out(dir: &Path, path: &str, sides: &[&str], name: &str, differs: bool) {
    let of_changed = matches!(sides, ["--rev", _]);
    if of_changed {
        let whole = [sides, &["--revision-scope", "full"]].concat();
        left_out(dir, path, &whole, name, differs);
    }
    let args = [&["--cli", "--lang", "en", "-r", path], sides].concat();
    let run = oxidemerge(dir, &args);
    let told = format!("{args:?}: {}{}", run.stdout, run.stderr);
    assert_eq!(run.code, i32::from(differs), "{told}");
    let mut lines = run.stderr.lines();
    let differing = lines.find_map(|line| line.split_once("not the same on both sides: "));
    let named = differing.is_some_and(|(_, names)| names.split(", ").any(|n| n == name));
    assert_eq!(named, differs, "{told}");
    // One that did not change can be among those that are only counted.
    let counted = of_changed && !differs && run.stderr.contains("unchanged files left out");
    assert!(counted || run.stderr.contains(name), "{told}");
}

/// A link that leads out is asked for in the submodule it is in, and one that is not in Git yet
/// is only in the folder.
#[cfg(unix)]
#[test]
fn links_in_submodules_and_new_ones_count() {
    use std::os::unix::fs::symlink;
    let d = tmp();
    let d = d.path();
    let Some(repo) = repository_with_submodule(d) else {
        eprintln!("Git is not installed; skipped");
        return;
    };
    let ok = |dir: &Path, args: &[&str]| assert_eq!(git_in(dir, args), Some(true), "{args:?}");
    let sub = repo.join("d/sub");
    let link = |to: &str| {
        let _ = std::fs::remove_file(sub.join("out"));
        symlink(to, sub.join("out")).unwrap();
    };
    // The files of the submodule stay the same: only its link does not.
    for (to, message) in [("/etc/one", "3"), ("/etc/two", "4")] {
        link(to);
        ok(&sub, &["add", "-A"]);
        ok(&sub, &["commit", "-q", "-m", message]);
        ok(&repo, &["commit", "-q", "-a", "-m", message]);
    }
    let commits = ["--rev-left", "HEAD~1", "--rev-right", "HEAD"];
    let index = ["--rev-left", "HEAD~1", "--rev-right", "INDEX"];
    let tree = ["--rev-left", "HEAD", "--rev-right", "WORKTREE"];
    let (now, before) = (["--rev", "HEAD"], ["--rev", "HEAD~1"]);
    let all = |sides: &[&str], differs: bool| {
        left_out(d, "repo/d", sides, "sub/out", differs);
        left_out(d, "repo", sides, "d/sub/out", differs);
    };
    std::thread::scope(|s| {
        s.spawn(|| all(&commits, true));
        s.spawn(|| all(&index, true));
        s.spawn(|| all(&before, true));
        s.spawn(|| all(&now, false));
    });
    link("/etc/three");
    all(&now, true);
    link("/etc/two");
    // One that nobody told Git about.
    let new = repo.join("d/new");
    symlink("/etc/new", &new).unwrap();
    let staged = ["--rev-left", "INDEX", "--rev-right", "WORKTREE"];
    std::thread::scope(|s| {
        s.spawn(|| left_out(&repo, "d", &tree, "new", true));
        s.spawn(|| left_out(&repo, "d", &staged, "new", true));
    });
}

/// Names that cannot be written here are left out and named from the folder compared, and count
/// when their files changed. A `\\` in a name is part of it.
#[cfg(unix)]
#[test]
fn names_that_are_left_out_are_told_as_they_are() {
    use std::io::Write;
    let d = tmp();
    let repo = d.path().join("repo");
    files(&repo, &[("d/a.txt", "a\n"), ("one", "1\n"), ("two", "2\n")]);
    if git_in(&repo, &["init", "-q"]).is_none() {
        eprintln!("Git is not installed; skipped");
        return;
    }
    let ok = |args: &[&str]| assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
    ok(&["add", "-A"]);
    let commit = |file: &str| {
        let id = Command::new("git")
            .args(["hash-object", "-w", file])
            .current_dir(&repo)
            .output()
            .unwrap();
        let id = String::from_utf8(id.stdout).unwrap();
        let mut add = Command::new("git")
            .args(["update-index", "--index-info"])
            .current_dir(&repo)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let line = [b"100644 ", id.trim().as_bytes(), b"\td/b\xffd.txt\n"].concat();
        add.stdin.take().unwrap().write_all(&line).unwrap();
        assert!(add.wait().unwrap().success());
        ok(&["commit", "-q", "-m", file]);
    };
    commit("one");
    commit("two");
    let sides = ["--rev-left", "HEAD~1", "--rev-right", "HEAD"];
    let same = ["--rev-left", "HEAD", "--rev-right", "HEAD"];
    let scope = |sides: &[&'static str], scope| [sides, &["--revision-scope", scope]].concat();
    for (path, name) in [("d", "b\u{FFFD}d.txt"), (".", "d/b\u{FFFD}d.txt")] {
        left_out(&repo, path, &scope(&sides, "changed"), name, true);
        left_out(&repo, path, &scope(&sides, "full"), name, true);
        left_out(&repo, path, &scope(&same, "full"), name, false);
    }

    let link = repo.join("d/we\\ird");
    for to in ["/etc/one", "/etc/two"] {
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(to, &link).unwrap();
        ok(&["add", "d/we\\\\ird"]);
        ok(&["commit", "-q", "-m", to]);
    }
    for whole in ["full", "changed"] {
        left_out(&repo, "d", &scope(&sides, whole), "we\\ird", true);
    }
}

/// A report does not replace a file of the revisions whose name the file system takes for another
/// way to write the same one.
#[cfg(target_os = "macos")]
#[test]
fn reports_replace_no_file_by_another_spelling_of_its_name() {
    let d = tmp();
    let repo = d.path().join("repo");
    let (composed, apart) = ("caf\u{e9}.txt", "cafe\u{301}.txt");
    files(
        &repo,
        &[("In/Case.txt", "c\n"), (composed, "n\n"), ("o.txt", "1\n")],
    );
    if git_in(&repo, &["init", "-q"]).is_none() {
        eprintln!("Git is not installed; skipped");
        return;
    }
    let ok = |args: &[&str]| assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
    ok(&["add", "-A"]);
    ok(&["commit", "-q", "-m", "1"]);
    files(&repo, &[("o.txt", "2\n")]);
    ok(&["commit", "-q", "-a", "-m", "2"]);
    for (from, to) in [(composed, apart), ("In/Case.txt", "In/CASE.txt")] {
        let between = repo.join("between");
        std::fs::rename(repo.join(from), &between).unwrap();
        std::fs::rename(&between, repo.join(to)).unwrap();
    }
    let sides = [
        &["--rev-left", "HEAD~1", "--rev-right", "HEAD"][..],
        &["--rev-left", "HEAD", "--rev-right", "WORKTREE"],
        &["--rev-left", "HEAD", "--rev-right", "INDEX"],
        &["--commit", "HEAD"],
    ];
    std::thread::scope(|s| {
        for sides in &sides {
            s.spawn(|| {
                for (out, text) in [
                    (apart, "n\n"),
                    ("In/CASE.txt", "c\n"),
                    ("in/case.txt", "c\n"),
                ] {
                    for scope in ["changed", "full"] {
                        let more = ["--revision-scope", scope, "--report", out, "."];
                        let args = [&["--cli", "-r"], *sides, &more].concat();
                        let run = oxidemerge(&repo, &args);
                        assert_eq!(run.code, 2, "{args:?}: {}", run.stderr);
                        assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
                        assert_eq!(read(repo.join(out)), text, "{args:?}");
                    }
                }
            });
        }
    });
}

/// Runs `git` in `dir` with `typed` as its input.
#[cfg(target_os = "macos")]
fn git_typed(dir: &Path, args: &[&str], typed: &[u8]) -> String {
    use std::io::Write;
    let mut git = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    git.stdin.take().unwrap().write_all(typed).unwrap();
    let out = git.wait_with_output().unwrap();
    assert!(out.status.success(), "{args:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Adds `name` to the index of the repository at `dir`, whether or not it can be written there.
#[cfg(target_os = "macos")]
fn stage(dir: &Path, mode: &str, name: &str, content: &str) {
    let id = git_typed(dir, &["hash-object", "-w", "--stdin"], content.as_bytes());
    let entry = format!("{mode} {id} 0\t{name}\0");
    let args = ["update-index", "-z", "--index-info"];
    git_typed(dir, &args, entry.as_bytes());
}

/// Git on macOS writes the accents in the names it is given in its own way, and then does not find
/// a name that a repository has in the other way.
#[cfg(target_os = "macos")]
#[test]
fn names_that_git_has_with_accents_apart_are_found() {
    let d = tmp();
    let d = d.path();
    let repo = d.join("repo");
    files(&repo, &[("a.txt", "1\n")]);
    if git_in(&repo, &["init", "-q"]).is_none() {
        eprintln!("Git is not installed; skipped");
        return;
    }
    let ok = |args: &[&str]| assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
    let (link, folder) = ("cafe\u{301}.lnk", "dircafe\u{301}");
    let file = format!("{folder}/f.txt");
    ok(&["add", "-A"]);
    stage(&repo, "100644", &file, "f\n");
    stage(&repo, "120000", link, "/etc/one");
    ok(&["commit", "-q", "-m", "1"]);
    stage(&repo, "120000", link, "/etc/two");
    ok(&["commit", "-q", "-m", "2"]);
    ok(&["checkout", "-q", "-f", "HEAD"]);
    let commits = ["--rev-left", "HEAD~1", "--rev-right", "HEAD"];
    let tree = ["--rev-left", "HEAD", "--rev-right", "WORKTREE"];
    let index = ["--rev-left", "HEAD", "--rev-right", "INDEX"];
    let changed = [&commits[..], &["--revision-scope", "changed"]].concat();
    std::thread::scope(|s| {
        s.spawn(|| left_out(d, "repo", &commits, link, true));
        s.spawn(|| left_out(d, "repo", &changed, link, true));
        s.spawn(|| left_out(d, "repo", &["--rev", "HEAD~1"], link, true));
        s.spawn(|| {
            for sides in [&tree[..], &index, &["--rev", "HEAD"]] {
                left_out(d, "repo", sides, link, false);
            }
        });
        s.spawn(|| {
            for sides in [&commits[..], &tree, &index, &["--rev", "HEAD~1"]] {
                for path in [folder, &file] {
                    let path = format!("repo/{path}");
                    let run = oxidemerge(d, &[&["--cli", "-r", &path], sides].concat());
                    assert_eq!(run.code, 0, "{path} {sides:?}: {}", run.stderr);
                }
            }
        });
        s.spawn(|| {
            let out = format!("repo/{file}");
            for scope in ["changed", "full"] {
                let more = ["--revision-scope", scope, "--report", &out, "repo"];
                let run = oxidemerge(d, &[&["--cli", "-r"], &commits[..], &more].concat());
                assert_eq!(run.code, 2, "{scope}: {}", run.stderr);
                assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
                assert_eq!(read(repo.join(&file)), "f\n");
            }
        });
    });
}

/// The same files under one folder name, whose accents each commit writes in its own way, are the
/// same in every scope.
#[cfg(target_os = "macos")]
#[test]
fn a_folder_whose_accents_changed_between_commits_is_the_same() {
    let d = tmp();
    let d = d.path();
    let repo = d.join("repo");
    files(&repo, &[("a.txt", "1\n")]);
    if git_in(&repo, &["init", "-q"]).is_none() {
        eprintln!("Git is not installed; skipped");
        return;
    }
    let ok = |args: &[&str]| assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
    ok(&["add", "-A"]);
    let [apart, whole] = ["cafe\u{301}", "caf\u{e9}"];
    for (folder, more) in [(apart, "old\n"), (whole, "new\n")] {
        ok(&["rm", "-r", "-q", "-f", "--cached", "."]);
        stage(&repo, "100644", &format!("{folder}/f.txt"), "f\n");
        stage(&repo, "100644", &format!("{folder}/g.txt"), more);
        ok(&["commit", "-q", "-m", folder]);
    }
    std::fs::create_dir_all(repo.join(whole)).unwrap();
    for scope in ["full", "changed"] {
        let run = oxidemerge(
            d,
            &[
                "--cli",
                "-r",
                "--rev-left",
                "HEAD~1",
                "--rev-right",
                "HEAD",
                "--revision-scope",
                scope,
                &format!("repo/{whole}"),
            ],
        );
        assert_eq!(run.code, 1, "{scope}: {}{}", run.stdout, run.stderr);
        assert!(run.stdout.contains("g.txt"), "{scope}: {}", run.stdout);
        assert!(
            !run.stdout.contains("Right only"),
            "{scope}: {}",
            run.stdout
        );
        let told = run.stdout.lines().any(|l| l.contains("f.txt"));
        assert!(scope == "full" || !told, "{scope}: {}", run.stdout);
    }
}

/// A new file is found by its name on the disk however Git lists it, and one in a revision by the
/// name it has there.
#[cfg(target_os = "macos")]
#[test]
fn new_and_renamed_files_with_accents_are_found() {
    let d = tmp();
    let d = d.path();
    if git_in(d, &["--version"]).is_none() {
        eprintln!("Git is not installed; skipped");
        return;
    }
    let (apart, composed) = ("cafe\u{301}", "caf\u{e9}");
    std::thread::scope(|s| {
        for set in ["true", "false"] {
            s.spawn(move || {
                let repo = d.join(set);
                let ok = |args: &[&str]| assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
                files(&repo, &[("a.txt", "1\n")]);
                ok(&["init", "-q"]);
                ok(&["config", "core.precomposeunicode", set]);
                ok(&["add", "-A"]);
                // The old commit has the name apart, and the new one composed.
                for name in [apart, composed] {
                    ok(&["rm", "-q", "--cached", "-r", "--ignore-unmatch", "p"]);
                    stage(&repo, "120000", &format!("p/{name}.lnk"), "/etc/one");
                    stage(&repo, "100644", &format!("p/{name}.txt"), "old\n");
                    ok(&["commit", "-q", "-m", name]);
                }
                let text = format!("p/{apart}.txt");
                files(&repo, &[(&text, "old\n")]);
                let link = repo.join(format!("p/{apart}.lnk"));
                std::os::unix::fs::symlink("/etc/one", link).unwrap();
                left_out(&repo, "p", &["--rev", "HEAD"], ".lnk", false);
                let (new, folder) = (format!("new{apart}.txt"), format!("d{apart}"));
                files(&repo, &[(&new, "new\n"), (&format!("{folder}/z"), "z\n")]);
                files(&repo, &[(&text, "new\n")]);
                let tree = ["--rev-left", "HEAD", "--rev-right", "WORKTREE"];
                for (args, said) in [
                    ([&["--cli", &new], &tree[..]].concat(), "+new"),
                    ([&["--cli", "-r", &folder], &tree[..]].concat(), "z "),
                    (vec!["--cli", "--rev", "HEAD~1", &text], "-old"),
                    (vec!["--cli", "--rev", "HEAD", &text], "-old"),
                ] {
                    let run = oxidemerge(&repo, &args);
                    assert_eq!(run.code, 1, "{set} {args:?}: {}", run.stderr);
                    assert!(run.stdout.contains(said), "{set} {args:?}: {}", run.stdout);
                }
            });
        }
    });
}

/// The same content under a name whose accents are only written in another way is no difference.
#[cfg(target_os = "macos")]
#[test]
fn another_way_to_write_a_name_is_no_difference() {
    let d = tmp();
    let d = d.path();
    let repo = d.join("repo");
    files(&repo, &[("a.txt", "1\n")]);
    if git_in(&repo, &["init", "-q"]).is_none() {
        eprintln!("Git is not installed; skipped");
        return;
    }
    let ok = |args: &[&str]| assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
    ok(&["add", "-A"]);
    for (accents, to) in [("e\u{301}", "one"), ("\u{e9}", "one"), ("e\u{301}", "two")] {
        ok(&["rm", "-q", "--cached", "-r", "--ignore-unmatch", "p"]);
        stage(
            &repo,
            "120000",
            &format!("p/d{accents}/out"),
            &format!("/etc/{to}"),
        );
        stage(&repo, "100644", &format!("p/d{accents}/f"), "f\n");
        ok(&["commit", "-q", "-m", to]);
    }
    let sides = |from: &'static str, to: &'static str| ["--rev-left", from, "--rev-right", to];
    left_out(d, "repo", &sides("HEAD~2", "HEAD~1"), "/out", false);
    let run = |to: &'static str| {
        let args = [
            &["--cli", "--lang", "en", "-r", "repo"],
            &sides("HEAD~1", to)[..],
        ]
        .concat();
        oxidemerge(d, &args)
    };
    let differs = run("HEAD");
    assert_eq!(differs.code, 1, "{}", differs.stderr);
    assert!(
        differs.stderr.contains("not the same"),
        "{}",
        differs.stderr
    );
}

/// What is edited in a submodule counts with the working tree. A folder that only holds another
/// repository is no submodule, and neither is one that became a submodule later.
#[cfg(unix)]
#[test]
fn submodules_count_when_edited_and_other_repositories_do_not() {
    use std::os::unix::fs::symlink;
    let d = tmp();
    let d = d.path();
    let Some(repo) = repository_with_submodule(d) else {
        eprintln!("Git is not installed; skipped");
        return;
    };
    let ok = |dir: &Path, args: &[&str]| assert_eq!(git_in(dir, args), Some(true), "{args:?}");
    let commits = ["--rev-left", "HEAD~1", "--rev-right", "HEAD"];
    let tree = ["--rev-left", "HEAD", "--rev-right", "WORKTREE"];
    let staged = ["--rev-left", "INDEX", "--rev-right", "WORKTREE"];
    left_out(d, "repo/d", &tree, "sub/", false);
    for (name, text) in [("l.txt", "edited\n"), ("new.txt", "new\n")] {
        files(&repo.join("d/sub"), &[(name, text)]);
        left_out(d, "repo/d", &tree, "sub/", true);
        left_out(d, "repo/d", &staged, "sub/", true);
        ok(&repo.join("d/sub"), &["clean", "-q", "-f"]);
        ok(&repo.join("d/sub"), &["checkout", "-q", "."]);
    }

    // Taken out of the index only: it is still there as it was.
    ok(&repo, &["rm", "-q", "--cached", "d/sub"]);
    left_out(d, "repo/d", &tree, "sub/", false);
    ok(&repo, &["reset", "-q"]);

    // Ordinary files with a repository of their own in the folder.
    let own = repo.join("own");
    files(&own, &[("x.txt", "x\n")]);
    let link = |to: &str| {
        let _ = std::fs::remove_file(own.join("out"));
        symlink(to, own.join("out")).unwrap();
    };
    for to in ["/etc/one", "/etc/two"] {
        link(to);
        ok(&repo, &["add", "-A"]);
        ok(&repo, &["commit", "-q", "-m", to]);
    }
    ok(&own, &["init", "-q"]);
    ok(&own, &["add", "-A"]);
    ok(&own, &["commit", "-q", "-m", "own"]);
    left_out(d, "repo", &commits, "own/out", true);
    left_out(d, "repo", &tree, "own/out", false);
    left_out(d, "repo", &staged, "own/out", false);
    std::fs::remove_dir_all(own.join(".git")).unwrap();
    // Taken out of the index, but still there as it was.
    ok(&repo, &["rm", "-q", "--cached", "own/out"]);
    left_out(d, "repo", &tree, "own/out", false);
    link("/etc/three");
    left_out(d, "repo", &tree, "own/out", true);
    // One that Git was told not to look at.
    ok(&repo, &["reset", "-q"]);
    ok(&repo, &["update-index", "--skip-worktree", "own/out"]);
    left_out(d, "repo", &tree, "own/out", true);
    link("/etc/two");
    left_out(d, "repo", &tree, "own/out", false);
}

/// Two names that the file system takes for one are left out where they cannot both be written,
/// and count when one of the files changed: one replaced the other without a word.
#[cfg(target_os = "macos")]
#[test]
fn names_that_are_one_name_here_are_left_out_in_every_system() {
    let d = tmp();
    let d = d.path();
    let run = |dir: &Path, program: &str, args: &[&str]| {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(dir).env("HGRCPATH", "");
        cmd.output().ok().map(|out| out.status.success())
    };
    let ok = |dir: &Path, program: &str, args: &[&str]| {
        assert_eq!(run(dir, program, args), Some(true), "{program} {args:?}");
    };
    let check = |dir: &Path, revs: [&'static str; 2]| {
        std::thread::scope(|s| {
            for (from, to, name, differs) in [
                (0, 1, "Readme.md", true),
                (0, 1, "readme.md", false),
                (0, 0, "Readme.md", false),
            ] {
                s.spawn(move || {
                    let sides = ["--rev-left", revs[from], "--rev-right", revs[to]];
                    let of = ["--cli", "--lang", "en", "-r", "p"];
                    let run = oxidemerge(dir, &[&of, &sides[..]].concat());
                    assert_eq!(run.code, i32::from(from != to), "{}", run.stderr);
                    assert!(run.stderr.contains(name), "{}", run.stderr);
                    let told = format!("not the same on both sides: {name}\n");
                    assert_eq!(run.stderr.contains(&told), differs, "{}", run.stderr);
                });
            }
        });
    };
    let with_mercurial = || {
        let hg = d.join("hg");
        files(&hg, &[("p/a.txt", "a\n")]);
        if run(&hg, "hg", &["init"]) != Some(true) {
            return;
        }
        ok(&hg, "hg", &["commit", "-q", "-A", "-u", "t", "-m", "0"]);
        let new = |name: &str, text: &str| {
            let head = format!("diff --git a/p/{name} b/p/{name}\nnew file mode 100644\n");
            format!("{head}--- /dev/null\n+++ b/p/{name}\n@@ -0,0 +1,1 @@\n+{text}\n")
        };
        for (n, upper) in [("1", "one"), ("2", "two")] {
            let patch = new("Readme.md", upper) + &new("readme.md", "lower");
            files(d, &[("one.diff", &patch)]);
            let args = [
                "import",
                "-q",
                "--bypass",
                "-u",
                "t",
                "-m",
                n,
                "../one.diff",
            ];
            ok(&hg, "hg", &args);
        }
        check(&hg, ["1", "2"]);
    };
    let with_subversion = || {
        let repo = d.join("svn");
        let (at, url) = (
            repo.display().to_string(),
            format!("file://{}", repo.display()),
        );
        if run(d, "svnadmin", &["create", &at]) != Some(true) {
            return;
        }
        files(d, &[("one", "one\n"), ("two", "two\n")]);
        for (name, from) in [("Readme.md", "one"), ("readme.md", "one"), ("a.txt", "one")] {
            let to = format!("{url}/p/{name}");
            ok(d, "svn", &["import", "-q", "-m", "x", from, &to]);
        }
        ok(
            d,
            "svn",
            &["checkout", "-q", "--depth", "empty", &url, "wc"],
        );
        let wc = d.join("wc");
        ok(&wc, "svn", &["update", "-q", "--set-depth", "empty", "p"]);
        for name in ["Readme.md", "a.txt"] {
            let to = format!("{url}/p/{name}");
            ok(d, "svnmucc", &["-m", "x", "put", "two", &to]);
        }
        check(&wc, ["3", "4"]);
        let sides = ["--rev-left", "4", "--rev-right", "5"];
        let run = oxidemerge(&wc, &[&["--cli", "-r", "p"], &sides[..]].concat());
        assert_eq!(run.code, 1, "{}", run.stderr);
        assert!(run.stdout.contains("a.txt"), "{}", run.stdout);
        // What they hold counts, and not when it was committed: two copies of one commit differ,
        // and what was changed back does not.
        let to = |name: &str| format!("{url}/{name}");
        let [p, q, same] = ["p", "q", "same"].map(to);
        let [upper, back] = ["q/Readme.md", "same/Readme.md"].map(to);
        let copies = ["cp", "3", &p, &q, "cp", "4", &p, &same];
        let put = ["put", "two", &upper, "put", "one", &back];
        ok(d, "svnmucc", &[&["-m", "x"], &copies[..], &put].concat());
        let copied = |from: &'static str, to: &'static str, differs: bool| {
            let sides = ["--rev-left", from, "--rev-right", to];
            left_out(&wc, ".", &sides, "Readme.md", differs);
        };
        std::thread::scope(|s| {
            s.spawn(|| copied("^/q@6", "^/same@6", true));
            s.spawn(|| copied("^/p@3", "^/same@6", false));
        });
    };
    std::thread::scope(|s| {
        s.spawn(with_mercurial);
        s.spawn(with_subversion);
    });
}

/// The subrepositories of a Mercurial repository are left out of both sides and named, and count
/// when they are at another revision, in a sub-folder too.
#[cfg(unix)]
#[test]
fn mercurial_subrepositories_count_when_they_moved() {
    let d = tmp();
    let d = d.path();
    let hg = |dir: &str, args: &[&str]| {
        let mut cmd = Command::new("hg");
        cmd.args(args).current_dir(d.join(dir)).env("HGRCPATH", "");
        cmd.output().ok().map(|out| out.status.success())
    };
    let ok = |dir: &str, args: &[&str]| assert_eq!(hg(dir, args), Some(true), "{args:?}");
    files(d, &[("sub/s.txt", "one\n"), ("top/d/b.txt", "b\n")]);
    if hg("sub", &["init"]) != Some(true) {
        eprintln!("Mercurial is not installed; skipped");
        return;
    }
    let commit = ["commit", "-q", "-A", "-u", "t", "-m", "x"];
    ok("sub", &commit);
    files(d, &[("sub/s.txt", "two\n")]);
    ok("sub", &commit);
    ok("top", &["init"]);
    ok("top", &["clone", "-q", "-u", "0", "../sub", "d/mod"]);
    files(d, &[("top/.hgsub", "d/mod = ../../sub\n")]);
    ok("top", &commit);
    let top = d.join("top");
    let now = ["--rev", "."];
    let commits = ["--rev-left", "0", "--rev-right", "1"];
    left_out(&top, "d", &now, "mod/", false);
    files(d, &[("top/d/mod/s.txt", "edited\n")]);
    left_out(&top, "d", &now, "mod/", true);
    ok("top/d/mod", &["update", "-q", "-C", "."]);
    files(d, &[("top/d/mod/new.txt", "new\n")]);
    left_out(&top, "d", &now, "mod/", true);
    std::fs::remove_file(d.join("top/d/mod/new.txt")).unwrap();
    ok("top/d/mod", &["update", "-q", "1"]);
    left_out(&top, "d", &now, "mod/", true);
    ok("top", &["commit", "-q", "-S", "-u", "t", "-m", "two"]);
    std::thread::scope(|s| {
        s.spawn(|| left_out(&top, "d", &now, "mod/", false));
        s.spawn(|| left_out(&top, "d", &["--rev", "0"], "mod/", true));
        for scope in ["full", "changed"] {
            let sides = [&commits[..], &["--revision-scope", scope]].concat();
            let top = &top;
            s.spawn(move || left_out(top, "d", &sides, "mod/", true));
        }
        let same = ["--rev-left", "1", "--rev-right", "1"];
        let top = &top;
        s.spawn(move || left_out(top, "d", &same, "mod/", false));
    });
    // Mercurial does not read this one without an extension, but where it is can be told.
    let requires = d.join("top/d/mod/.hg/requires");
    let needs = read(&requires) + "lfs\n";
    std::fs::write(&requires, needs).unwrap();
    left_out(&top, "d", &now, "mod/", false);
    ok(
        "top/d/mod",
        &["--config", "extensions.lfs=", "update", "-q", "0"],
    );
    left_out(&top, "d", &now, "mod/", true);
}

/// An external of a Subversion subrepository is no edit in it.
#[cfg(unix)]
#[test]
fn a_subversion_subrepository_with_externals_can_be_clean() {
    let d = tmp();
    let d = d.path();
    std::fs::write(d.join("hgrc"), "[subrepos]\nsvn:allowed = true\n").unwrap();
    let run = |dir: &str, program: &str, args: &[&str]| {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(d.join(dir));
        cmd.env("HGRCPATH", d.join("hgrc"));
        cmd.output().ok().map(|out| out.status.success())
    };
    let ok = |dir: &str, program: &str, args: &[&str]| {
        assert_eq!(run(dir, program, args), Some(true), "{program} {args:?}");
    };
    let made = run("", "svnadmin", &["create", "svn"]);
    if made != Some(true) || run("", "hg", &["init", "top"]) != Some(true) {
        eprintln!("Subversion or Mercurial is not installed; skipped");
        return;
    }
    files(d, &[("one", "1\n"), ("top/d/a.txt", "a\n")]);
    let to = |name: &str| format!("file://{}/{name}", d.join("svn").display());
    let [lib, trunk, l, t] = ["lib", "trunk", "lib/l.txt", "trunk/t.txt"].map(to);
    let made = ["-m", "x", "mkdir", &lib, "mkdir", &trunk];
    let put = ["put", "one", &l, "put", "one", &t];
    let external = ["propset", "svn:externals", "^/lib ext", &trunk];
    ok("", "svnmucc", &[&made[..], &put, &external].concat());
    ok("top/d", "svn", &["checkout", "-q", &trunk, "sub"]);
    let of = format!("d/sub = [svn]{trunk}\n");
    files(d, &[("top/.hgsub", &of)]);
    ok("top", "hg", &["add", "-q", "d/a.txt", ".hgsub"]);
    ok("top", "hg", &["commit", "-q", "-u", "t", "-m", "one"]);
    let top = d.join("top");
    left_out(&top, "d", &["--rev", "."], "sub/", false);
    files(d, &[("top/d/sub/t.txt", "edited\n")]);
    left_out(&top, "d", &["--rev", "."], "sub/", true);
}

/// A repository `repo` with two commits of a folder `d`, and in it a submodule `d/sub`, checked
/// out from `lib`. None where Git is not installed.
#[cfg(unix)]
fn repository_with_submodule(d: &Path) -> Option<std::path::PathBuf> {
    let (lib, repo) = (d.join("lib"), d.join("repo"));
    let ok = |dir: &Path, args: &[&str]| assert_eq!(git_in(dir, args), Some(true), "{args:?}");
    files(&lib, &[("l.txt", "lib\n")]);
    git_in(&lib, &["init", "-q"])?;
    ok(&lib, &["add", "-A"]);
    ok(&lib, &["commit", "-q", "-m", "1"]);
    files(&repo, &[("d/a.txt", "one\n")]);
    ok(&repo, &["init", "-q"]);
    ok(&repo, &["submodule", "--quiet", "add", "../lib", "d/sub"]);
    std::os::unix::fs::symlink("../../out.txt", repo.join("d/lead.txt")).unwrap();
    ok(&repo, &["add", "-A"]);
    ok(&repo, &["commit", "-q", "-m", "1"]);
    files(&repo, &[("d/a.txt", "two\n")]);
    ok(&repo, &["commit", "-q", "-a", "-m", "2"]);
    Some(repo)
}

/// A program that a repository or its submodule names in its own settings does not run when the
/// paths that were left out are looked at.
#[cfg(unix)]
#[test]
fn programs_that_a_repository_names_do_not_run() {
    let d = tmp();
    let d = d.path();
    let Some(repo) = repository_with_submodule(d) else {
        eprintln!("Git is not installed; skipped");
        return;
    };
    let ran = d.join("ran");
    let filter = format!("touch '{}'; cat", ran.display());
    for (dir, file) in [("", "d/a.txt"), ("d/sub", "l.txt")] {
        let dir = repo.join(dir);
        files(
            &dir,
            &[(".gitattributes", "*.txt filter=own\n"), (file, "new\n")],
        );
        for name in ["filter.own.clean", "filter.own.smudge", "core.fsmonitor"] {
            assert_eq!(git_in(&dir, &["config", name, &filter]), Some(true));
        }
    }
    // Setting them up can run them.
    let _ = std::fs::remove_file(&ran);
    // The submodule at a commit that nobody has, so that it is left out.
    let missing = "160000,0123456789012345678901234567890123456789,d/sub";
    assert_eq!(
        git_in(&repo, &["update-index", "--cacheinfo", missing]),
        Some(true)
    );
    let _ = std::fs::remove_file(&ran);
    std::fs::remove_file(repo.join("d/lead.txt")).unwrap();
    files(&repo, &[("d/lead.txt", "a file now\n")]);
    for sides in [
        &["--rev-left", "HEAD", "--rev-right", "WORKTREE"][..],
        &["--rev-left", "INDEX", "--rev-right", "WORKTREE"],
        &["--rev-left", "HEAD", "--rev-right", "INDEX"],
        &["--rev", "HEAD"],
    ] {
        let run = oxidemerge(&repo, &[&["--cli", "-r", "d"], sides].concat());
        assert_eq!(run.code, 1, "{sides:?}: {}", run.stderr);
        assert!(!ran.exists(), "{sides:?}: a filter ran");
    }
}

/// A submodule whose repository is gone ends no compare of the files around it.
#[cfg(unix)]
#[test]
fn a_broken_submodule_does_not_end_the_compare() {
    let d = tmp();
    let Some(repo) = repository_with_submodule(d.path()) else {
        eprintln!("Git is not installed; skipped");
        return;
    };
    files(&repo, &[("d/sub/.git", "gitdir: /nonexistent\n")]);
    for scope in ["full", "changed"] {
        for (left, code) in [("HEAD~1", 1), ("INDEX", 0)] {
            let sides = ["--rev-left", left, "--rev-right", "WORKTREE"];
            let args = [&["--cli", "-r", "d", "--revision-scope", scope], &sides[..]];
            let run = oxidemerge(&repo, &args.concat());
            assert_ne!(run.code, 2, "{left} {scope}: {}", run.stderr);
            if code == 1 {
                assert_eq!(run.code, 1, "{left} {scope}: {}", run.stderr);
            }
        }
    }
}

/// A report replaces neither a file of a submodule, whose contents the revisions compared do not
/// tell, nor the file compared when that is named from the folder of `--repo`.
#[cfg(unix)]
#[test]
fn reports_replace_nothing_in_submodules_or_named_from_the_repository() {
    let d = tmp();
    let d = d.path();
    let Some(repo) = repository_with_submodule(d) else {
        eprintln!("Git is not installed; skipped");
        return;
    };
    let refused = |dir: &Path, args: &[&str]| {
        let run = oxidemerge(dir, &[&["--cli", "-r"], args].concat());
        assert_eq!(run.code, 2, "{args:?}: {}{}", run.stdout, run.stderr);
        assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
        assert_eq!(read(repo.join("d/sub/l.txt")), "lib\n");
        assert_eq!(read(repo.join("d/a.txt")), "two\n");
    };
    let commits = ["--rev-left", "HEAD~1", "--rev-right", "HEAD"];
    for scope in ["full", "changed"] {
        let more = ["--revision-scope", scope, "d", "--report", "d/sub/l.txt"];
        refused(&repo, &[&commits[..], &more].concat());
    }
    std::os::unix::fs::symlink("a.txt", repo.join("d/in")).unwrap();
    for right in ["HEAD", "WORKTREE"] {
        for out in ["repo/d/a.txt", "repo/d/in"] {
            let sides = ["--rev-left", "HEAD~1", "--rev-right", right];
            let more = ["--repo", "repo", "d/a.txt", "--report", out];
            refused(d, &[&sides[..], &more].concat());
        }
    }
    // A submodule whose commit nobody has: all that is in it may be in the revision.
    let missing = "160000,0123456789012345678901234567890123456789,d/sub";
    let ok = |args: &[&str]| assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
    ok(&["update-index", "--cacheinfo", missing]);
    ok(&["commit", "-q", "-m", "3"]);
    refused(&repo, &["--rev", "HEAD", "d", "--report", "d/sub/l.txt"]);
}

/// A submodule is left out of both sides, whatever they are, and the comparison says when it is
/// at another commit on one of them.
#[test]
fn submodules_are_left_out_of_both_sides_and_count_when_they_moved() {
    let d = tmp();
    let d = d.path();
    let (inner, repo) = (d.join("inner"), d.join("repo"));
    files(&inner, &[("s.txt", "one\n")]);
    if git_in(&inner, &["init", "-q"]).is_none() {
        eprintln!("Git is not installed; skipped");
        return;
    }
    let ok = |dir: &Path, args: &[&str]| assert_eq!(git_in(dir, args), Some(true), "{args:?}");
    ok(&inner, &["add", "."]);
    ok(&inner, &["commit", "-q", "-m", "one"]);
    files(&repo, &[("a.txt", "a\n"), ("d/b.txt", "b\n")]);
    ok(&repo, &["init", "-q"]);
    ok(&repo, &["submodule", "--quiet", "add", "../inner", "d/sub"]);
    ok(
        &repo,
        &["submodule", "--quiet", "add", "../inner", "only/sub"],
    );
    ok(&repo, &["add", "."]);
    ok(&repo, &["commit", "-q", "-m", "first"]);
    let run = |sides: [&str; 2], more: &[&str]| {
        let sides = [
            "--cli",
            "--lang",
            "en",
            "-r",
            "--rev-left",
            sides[0],
            "--rev-right",
            sides[1],
        ];
        oxidemerge(d, &[&sides[..], more].concat())
    };
    let pairs = [
        ["HEAD", "INDEX"],
        ["HEAD", "WORKTREE"],
        ["WORKTREE", "HEAD"],
    ];
    for sides in pairs {
        for more in [
            &["repo"][..],
            &["repo/d"],
            &["repo/only"],
            &["repo", "--revision-scope", "changed"],
        ] {
            let same = run(sides, more);
            let told = (&same.stdout, &same.stderr);
            assert_eq!(same.code, 0, "{sides:?} {more:?}: {told:?}");
            let one_sided = ["Left only", "Right only"];
            let listed = one_sided.iter().any(|state| same.stdout.contains(state));
            assert!(!listed, "{sides:?} {more:?}: {told:?}");
            // Each is told once, as it is named from the folder compared.
            let paths = same.stderr.matches("sub/").count();
            let expected = if more[0] == "repo" { 2 } else { 1 };
            assert_eq!(paths, expected, "{sides:?} {more:?}: {told:?}");
        }
    }

    // Now it is at another commit, in the working tree, the index and then a commit.
    let sub = repo.join("d/sub");
    files(&sub, &[("s.txt", "two\n")]);
    ok(&sub, &["commit", "-q", "-a", "-m", "two"]);
    let moved = |sides: [&str; 2]| {
        let run = run(sides, &["repo"]);
        assert_eq!(run.code, 1, "{sides:?}: {} {}", run.stdout, run.stderr);
        let note = "not the same on both sides: d/sub/";
        assert!(run.stderr.contains(note), "{sides:?}: {}", run.stderr);
        assert!(!run.stderr.contains("sides: only"), "{}", run.stderr);
    };
    moved(["HEAD", "WORKTREE"]);
    moved(["WORKTREE", "INDEX"]);
    ok(&repo, &["add", "d/sub"]);
    moved(["HEAD", "INDEX"]);
    ok(&repo, &["commit", "-q", "-m", "second"]);
    // Whatever the settings say to ignore, also when the commit was never fetched.
    ok(&repo, &["config", "diff.ignoreSubmodules", "all"]);
    ok(&repo, &["config", "submodule.d/sub.ignore", "all"]);
    let missing = "0123456789012345678901234567890123456789";
    let gitlink = format!("160000,{missing},d/sub");
    ok(&repo, &["update-index", "--cacheinfo", &gitlink]);
    // An older Git takes what it is told to ignore for no change at all.
    ok(&repo, &["commit", "-q", "--allow-empty", "-m", "third"]);
    for scope in ["full", "changed"] {
        for sides in [["HEAD~2", "HEAD~1"], ["HEAD~1", "HEAD"]] {
            let run = run(sides, &["repo", "--revision-scope", scope]);
            let told = (&run.stdout, &run.stderr);
            assert_eq!(run.code, 1, "{sides:?} {scope}: {told:?}");
            if sides[1] == "HEAD" {
                let note = "not the same on both sides: d/sub/";
                assert!(run.stderr.contains(note), "{scope}: {told:?}");
                let listed = run.stdout.contains("only") || run.stdout.contains("s.txt");
                assert!(!listed, "{scope}: {told:?}");
            }
        }
    }
    ok(&repo, &["reset", "-q", "--soft", "HEAD~1"]);
    ok(&repo, &["reset", "-q"]);
    ok(&repo, &["submodule", "--quiet", "deinit", "-f", "--all"]);
    let not_there = |more: &[&str], code: i32| {
        let run = run(["HEAD~1", "HEAD"], more);
        assert_eq!(run.code, code, "{more:?}: {} {}", run.stdout, run.stderr);
        let told = run.stderr.contains("not the same on both sides");
        assert_eq!(told, code == 1, "{more:?}: {}", run.stderr);
    };
    not_there(&["repo"], 1);
    not_there(&["repo/d"], 1);
    not_there(&["repo", "--revision-scope", "changed"], 1);
    // The other one did not move.
    not_there(&["repo/only"], 0);
}

/// Files asked to be compared in parts, but that are not, are not compared whole in silence.
#[test]
fn asking_for_parts_where_there_are_none_is_told() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[("a.txt", "one\n"), ("b.txt", "two\n"), ("c.txt", "3\n")],
    );
    let three = ["a.txt", "b.txt", "c.txt"];
    let run = oxidemerge(
        d,
        &[&["--cli", "--large-files", "always"][..], &three].concat(),
    );
    assert!(run.stderr.contains("only two files"), "{}", run.stderr);
    let run = oxidemerge(d, &[&["--cli"][..], &three].concat());
    assert_eq!(run.stderr, "");
}

#[test]
fn files_compared_in_parts_give_the_same_answers() {
    let d = tmp();
    let d = d.path();
    let left: String = (0..3000).map(|i| format!("line {i}\n")).collect();
    let right = left
        .replace("line 70\n", "")
        .replace("line 1500\n", "Line 1500\nnew\n");
    files(d, &[("a.txt", &left), ("b.txt", &right), ("c.txt", &left)]);
    let parts = ["--cli", "--large-files", "always"];
    let run = |more: &[&str]| oxidemerge(d, &[&parts[..], more].concat());

    let same = run(&["a.txt", "c.txt"]);
    assert_eq!((same.code, same.stdout.as_str()), (0, ""));
    let r = run(&["a.txt", "b.txt", "--patch", "p.diff", "--report", "r.json"]);
    assert_eq!(r.code, 1, "{}", r.stderr);
    let named = [&parts[..], &["--report", "r.txt", "a.txt", "b.txt"]].concat();
    let written = oxidemerge(d, &named);
    assert!(
        written.stderr.contains("writing HTML"),
        "{}",
        written.stderr
    );
    assert!(read(d.join("r.txt"))
        .to_lowercase()
        .starts_with("<!doctype html>"));
    let whole = oxidemerge(d, &["--cli", "--large-files", "never", "a.txt", "b.txt"]);
    // The same but for the times that the headers of files held name.
    let body = |patch: &str| patch.lines().skip(2).map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(body(&r.stdout), body(&whole.stdout));
    assert_eq!(read(d.join("p.diff")), r.stdout);
    let report: serde_json::Value = serde_json::from_str(&read(d.join("r.json"))).unwrap();
    assert_eq!(report["differences"], 2);
    assert_eq!(report["exact"], true);

    // Without a patch that is right, there is none, and the places are listed.
    let r = run(&["a.txt", "b.txt", "--ignore-case", "--patch", "q.diff"]);
    assert_eq!(r.code, 2);
    assert!(!d.join("q.diff").exists());
    let r = run(&["a.txt", "b.txt", "--ignore-case", "--ignore-comments"]);
    assert_eq!(r.code, 1);
    assert!(
        r.stdout.starts_with("Different\n") && r.stdout.contains("\nleft 71-71, right 71-70\n"),
        "{}",
        r.stdout
    );
    assert!(
        r.stderr.contains("without ignoring comments"),
        "{}",
        r.stderr
    );
    let r = run(&["a.txt", "b.txt", "--report", "r.pdf"]);
    assert_eq!(r.code, 2);
    // Never written over what it is about.
    let r = run(&["a.txt", "b.txt", "--patch", "a.txt"]);
    assert_eq!(r.code, 2);
    assert_eq!(read(d.join("a.txt")), left);

    std::fs::write(d.join("a.bin"), [0, 1, 2, 3, 4, 5]).unwrap();
    std::fs::write(d.join("b.bin"), [0, 1, 9, 3, 4, 5, 6]).unwrap();
    let r = run(&["a.bin", "b.bin"]);
    let whole = oxidemerge(d, &["--cli", "a.bin", "b.bin"]);
    assert_eq!((r.code, &r.stdout), (1, &whole.stdout));
    assert_eq!(run(&["a.bin", "a.bin"]).code, 0);
    let r = run(&["a.bin", "missing.bin"]);
    assert_eq!(r.code, 2);
}

#[test]
fn images_are_compared_by_their_pixels() {
    let d = tmp();
    let d = d.path();
    let oxidemerge = |d, args: &[&str]| oxidemerge(d, &[&["--lang", "en"], args].concat());
    let plain = image::RgbImage::from_pixel(64, 48, image::Rgb([10, 20, 30]));
    let mut marked = plain.clone();
    for (x, y) in (10..20).flat_map(|x| (5..9).map(move |y| (x, y))) {
        marked.put_pixel(x, y, image::Rgb([200, 0, 0]));
    }
    plain.save(d.join("a.png")).unwrap();
    plain.save(d.join("a.bmp")).unwrap();
    marked.save(d.join("b.png")).unwrap();
    image::RgbImage::from_pixel(128, 96, image::Rgb([10, 20, 30]))
        .save(d.join("large.png"))
        .unwrap();

    for args in [&["--cli"][..], &["--cli", "-t", "image"]] {
        let run = oxidemerge(d, &[args, &["a.png", "b.png"]].concat());
        assert_eq!(run.code, 1, "{}", run.stderr);
        assert_eq!(
            run.stdout,
            "40 different pixels (1.302%), 1 regions\nAdded: 10×4 @ 10, 5 · 40 px\n"
        );
        // Another format with the same pixels.
        let run = oxidemerge(d, &[args, &["a.png", "a.bmp"]].concat());
        assert_eq!(run.code, 0, "{}", run.stdout);
        assert_eq!(run.stdout, "The images are identical\n");
        assert!(run.stderr.contains("the files are not"), "{}", run.stderr);
    }
    let run = oxidemerge(d, &["--cli", "a.png", "b.png", "a.bmp"]);
    assert_eq!(run.code, 1);
    assert!(run.stdout.starts_with("40 different"), "{}", run.stdout);

    // The same picture in another size is not the same image.
    let run = oxidemerge(d, &["--cli", "a.png", "large.png"]);
    assert_eq!((run.code, run.stdout.as_str()), (1, "64×48 ↔ 128×96\n"));

    // The bytes, when they are asked for, and an image with another file as before.
    let run = oxidemerge(d, &["--cli", "-t", "binary", "a.png", "a.bmp"]);
    assert_eq!(run.code, 1);
    assert!(run.stdout.contains("0x00000000-"), "{}", run.stdout);
    files(
        d,
        &[("t.txt", "text\n"), ("bad.png", "x"), ("worse.png", "y")],
    );
    for args in [["a.png", "t.txt"], ["-ttext", "a.png"]] {
        let run = oxidemerge(d, &[&["--cli", "b.png"][..], &args].concat());
        assert_eq!(run.code, 1);
        assert!(!run.stdout.contains("pixels"), "{}", run.stdout);
    }

    // No report or patch of images: it is said, and no file is left.
    let out = ["--report", "r.html", "--patch", "p.diff"];
    let run = oxidemerge(d, &[&["a.png", "b.png"][..], &out].concat());
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("--report is not written"));
    assert!(run.stderr.contains("--patch is not written"));
    assert!(!d.join("r.html").exists() && !d.join("p.diff").exists());

    // A file that is an image only by its name: its bytes tell whether it differs.
    let run = oxidemerge(d, &["--cli", "bad.png", "worse.png"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("bad.png"), "{}", run.stderr);
    assert!(run.stdout.contains("0x00000000-0x00000000 differ"));
    let run = oxidemerge(d, &["--cli", "bad.png", "bad.png"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let run = oxidemerge(d, &["--cli", "-t", "image", "bad.png", "worse.png"]);
    assert_eq!(run.code, 2);
    let run = oxidemerge(d, &["--cli", "a.png", "missing.png"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("missing.png"), "{}", run.stderr);

    // A job goes by the same rules.
    files(
        d,
        &[(
            "a.oxjob",
            r#"{"version": 1, "jobs": [
                {"name": "same", "kind": "compare", "left": "a.png", "right": "a.bmp"},
                {"name": "changed", "kind": "compare", "left": "a.png", "right": "b.png"}]}"#,
        )],
    );
    let job = oxidemerge(d, &["--job", "a.oxjob"]);
    let summary: serde_json::Value = serde_json::from_str(&job.stdout).unwrap();
    assert_eq!(summary["jobs"][0]["exit_code"], 0, "{summary}");
    assert_eq!(summary["jobs"][1]["exit_code"], 1, "{summary}");
}

/// SVG files are compared as text unless they are asked for as images: then what they look like
/// counts, at a scale that is told.
#[test]
fn svg_files_are_compared_as_text_or_as_drawings() {
    let d = tmp();
    let d = d.path();
    let svg = |body: &str| {
        let head = r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16">"#;
        format!("{head}\n{body}\n</svg>\n")
    };
    let square = r#"<rect x="4" y="4" width="8" height="8"/>"#;
    files(
        d,
        &[
            ("a.svg", &svg("")),
            ("b.svg", &svg(square)),
            (
                "same.svg",
                &svg(&format!("<!-- no change --><g>{square}</g>")),
            ),
            (
                "linked.svg",
                &svg(r#"<image href="/x.png" width="9" height="9"/>"#),
            ),
            ("bad.svg", "<svg"),
        ],
    );
    let compare = |args: &[&str]| oxidemerge(d, &[&["--lang", "en", "--cli"], args].concat());
    let run = compare(&["b.svg", "same.svg"]);
    assert_eq!(run.code, 1);
    assert!(run.stdout.contains("+<!-- no change -->"), "{}", run.stdout);

    let run = compare(&["-t", "image", "a.svg", "b.svg"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "262144 different pixels (12.500%), 1 regions\nAdded: 512×512 @ 256, 256 · 262144 px\n"
    );
    assert!(
        run.stderr.contains("64 times their own size"),
        "{}",
        run.stderr
    );
    let run = compare(&["-t", "image", "b.svg", "same.svg"]);
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (0, "The images are identical\n")
    );
    assert!(run.stderr.contains("the files are not"), "{}", run.stderr);

    let run = compare(&["-t", "image", "a.svg", "linked.svg"]);
    assert_eq!(run.code, 0);
    assert!(
        run.stderr.contains("is not drawn: /x.png"),
        "{}",
        run.stderr
    );
    let run = compare(&["-t", "image", "a.svg", "bad.svg"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("bad.svg: "), "{}", run.stderr);
}

/// A plugin set up to read images as text goes before the comparison of their pixels.
#[cfg(unix)]
#[test]
fn images_that_a_plugin_reads_are_compared_as_its_text() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[
            ("a.png", "one\n"),
            ("b.png", "two\n"),
            (
                ".config/config.json",
                r#"{"unpackers": [{"enabled": true, "pattern": "*.png", "command": "cat ${file}"}]}"#,
            ),
        ],
    );
    let run = oxidemerge(d, &["--cli", "a.png", "b.png"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("-one") && run.stdout.contains("+two"));
    let run = oxidemerge(d, &["--cli", "-t", "image", "a.png", "b.png"]);
    assert_eq!(run.code, 2, "{}", run.stdout);
    // It reads only one of these: its text is not set against the bytes of the other.
    let image = image::RgbImage::new(4, 4);
    image.save(d.join("c.png")).unwrap();
    image.save(d.join("c.bmp")).unwrap();
    let run = oxidemerge(d, &["--cli", "c.png", "c.bmp"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
}

/// How different two pixels must be is set in Options, for the console too.
#[test]
fn images_compare_with_the_color_threshold_of_the_settings() {
    let d = tmp();
    let d = d.path();
    let image = |red| image::RgbImage::from_pixel(8, 8, image::Rgb([red, 0, 0]));
    image(100).save(d.join("a.png")).unwrap();
    image(103).save(d.join("b.png")).unwrap();
    assert_eq!(oxidemerge(d, &["--cli", "a.png", "b.png"]).code, 1);
    files(d, &[(".config/config.json", r#"{"image_threshold": 5}"#)]);
    assert_eq!(oxidemerge(d, &["--cli", "a.png", "b.png"]).code, 0);
}

#[test]
fn web_pages_compare_their_visible_text() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[
            (
                "a.html",
                "<html><head><title>T</title><style>p{}</style></head><body><p>Hello</p><p>world</p></body></html>",
            ),
            (
                "b.html",
                "<html><head><title>T</title><style>q{}</style></head><body><p>Hello</p><p>there</p></body></html>",
            ),
        ],
    );
    let run = oxidemerge(d, &["--cli", "--compare-as", "web", "a.html", "b.html"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("-world") && run.stdout.contains("+there"));
    assert!(!run.stdout.contains("p{}"), "styles are not visible text");
}

/// The text mode compares the pages as downloaded, without what they hide.
#[test]
fn web_pages_compare_as_text_without_a_browser() {
    let d = tmp();
    let d = d.path();
    let page = |word: &str| {
        format!(
            "<html><head><title>{word}</title></head><body><p>Hello</p><p>{word}</p>\
             <p hidden>hidden {word}</p><span style='display:none'>none {word}</span></body></html>"
        )
    };
    let (a, b) = (page("one"), page("two"));
    files(d, &[("a.html", a.as_str()), ("b.html", b.as_str())]);
    std::fs::create_dir_all(d.join(".config")).unwrap();
    std::fs::write(d.join(".config/config.json"), r#"{"web_mode": "Text"}"#).unwrap();
    let run = oxidemerge(d, &["--cli", "--compare-as", "web", "a.html", "b.html"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("-one") && run.stdout.contains("+two"),
        "{}",
        run.stdout
    );
    assert!(
        !run.stdout.contains("hidden") && !run.stdout.contains("none"),
        "{}",
        run.stdout
    );
}

#[test]
fn messages_follow_the_language_chosen() {
    let d = tmp();
    let d = d.path();
    std::fs::write(d.join("a.bin"), [0u8, 1, 2]).unwrap();
    let english = oxidemerge(d, &["--cli", "--lang", "en", "a.bin", "a.bin"]);
    let german = oxidemerge(d, &["--cli", "--lang", "de", "a.bin", "a.bin"]);
    assert_eq!((english.code, german.code), (0, 0));
    assert!(!english.stdout.trim().is_empty());
    assert_ne!(english.stdout, german.stdout);

    let list = oxidemerge(d, &["--list-languages"]);
    assert_eq!(list.code, 0);
    for code in ["en", "zh-TW", "de"] {
        assert!(
            list.stdout.lines().any(|l| l.starts_with(code)),
            "{}",
            list.stdout
        );
    }
}

#[test]
fn format_regression_git_revision_checkout_modes() {
    let d = tmp();
    let d = d.path();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(d)
            .env("GIT_CONFIG_GLOBAL", d.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
    };
    if git(&["init", "-q"]).is_err() {
        eprintln!("git is not installed; skipped");
        return;
    }
    files(d, &[("f.txt", "old\n")]);
    for args in [
        &["add", "f.txt"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "first",
        ],
    ] {
        assert!(git(args).unwrap().status.success());
    }
    files(d, &[("f.txt", "new\n")]);
    // Git revisions use checkout filters. Windows runners normally enable autocrlf,
    // so assert the actual bytes in both modes instead of assuming LF on every OS.
    // Set configuration only on the child process: tests run concurrently.
    let gitconfig = d.join(".gitconfig");
    let gitconfig = gitconfig.to_str().unwrap();
    for (autocrlf, eol) in [("false", "\n"), ("true", "\r\n")] {
        let run = oxidemerge_with_env(
            d,
            &["--cli", "--git-rev", "HEAD", "f.txt"],
            &[
                ("GIT_CONFIG_GLOBAL", gitconfig),
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "core.autocrlf"),
                ("GIT_CONFIG_VALUE_0", autocrlf),
            ],
        );
        assert_eq!(run.code, 1, "autocrlf={autocrlf}: {}", run.stderr);
        assert!(
            run.stdout.contains(&format!("-old{eol}+new{eol}")),
            "autocrlf={autocrlf}: {:?}",
            run.stdout
        );
    }
}

#[test]
fn text_file_format_settings_affect_cli_exit_status() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[("a.txt", "one\r\n"), ("b.txt", "one\n"), ("end.txt", "one")],
    );
    assert_eq!(oxidemerge(d, &["--cli", "a.txt", "b.txt"]).code, 0);
    std::fs::create_dir_all(d.join(".config")).unwrap();
    std::fs::write(
        d.join(".config/config.json"),
        r#"{"diff":{"ignore_eol":false,"ignore_codepage":false}}"#,
    )
    .unwrap();
    assert_eq!(oxidemerge(d, &["--cli", "a.txt", "b.txt"]).code, 1);
    assert_eq!(oxidemerge(d, &["--cli", "b.txt", "end.txt"]).code, 1);
    std::fs::write(
        d.join("utf16.txt"),
        [0xff, 0xfe, b'o', 0, b'n', 0, b'e', 0, 10, 0],
    )
    .unwrap();
    assert_eq!(oxidemerge(d, &["--cli", "b.txt", "utf16.txt"]).code, 1);
}

#[cfg(unix)]
#[test]
fn generated_patches_apply_with_the_system_patch_utility() {
    for (old, new) in [
        ("old", "new"),
        ("old\n", "new"),
        ("old", "new\n"),
        ("one\n", "one"),
        ("one", "one\n"),
        ("head\nold", "HEAD\nold"),
        ("foo\nbar\n", "foo"),
        ("foo", "foo\nbar\n"),
    ] {
        let dir = tmp();
        let d = dir.path();
        files(d, &[("a.txt", old), ("b.txt", new), ("target.txt", old)]);
        for style in ["unified", "context", "normal"] {
            std::fs::write(d.join("target.txt"), old).unwrap();
            let run = oxidemerge(
                d,
                &[
                    "--cli",
                    "--patch-style",
                    style,
                    "--patch",
                    "fix.patch",
                    "a.txt",
                    "b.txt",
                ],
            );
            assert_eq!(run.code, 1, "{}", run.stderr);
            let mut native = Command::new("diff");
            native.current_dir(d);
            match style {
                "unified" => {
                    native.arg("-u");
                }
                "context" => {
                    native.arg("-c");
                }
                _ => {}
            }
            let native = native.args(["a.txt", "b.txt"]).output().unwrap();
            assert_eq!(native.status.code(), Some(1));
            let generated = read(d.join("fix.patch"));
            let native = String::from_utf8(native.stdout).unwrap();
            let skip = if style == "normal" { 0 } else { 2 };
            assert_eq!(
                generated.lines().skip(skip).collect::<Vec<_>>(),
                native.lines().skip(skip).collect::<Vec<_>>(),
                "{style}"
            );
            // Apple's legacy patch does not support EOF markers in normal/context patches,
            // including patches produced by its own diff. Unified patches are portable.
            if style != "unified" {
                continue;
            }
            let applied = Command::new("patch")
                .current_dir(d)
                .args(["target.txt", "fix.patch"])
                .output()
                .unwrap();
            assert!(
                applied.status.success(),
                "{old:?} -> {new:?} ({style}): {} {}",
                String::from_utf8_lossy(&applied.stdout),
                String::from_utf8_lossy(&applied.stderr)
            );
            assert_eq!(
                std::fs::read(d.join("target.txt")).unwrap(),
                new.as_bytes(),
                "{style}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn format_patches_apply_as_bytes_and_unsupported_encodings_leave_no_output() {
    let dir = tmp();
    let d = dir.path();
    std::fs::create_dir(d.join(".config")).unwrap();
    std::fs::write(
        d.join(".config/config.json"),
        r#"{"diff":{"ignore_eol":false,"ignore_codepage":false}}"#,
    )
    .unwrap();
    for (a, b) in [
        ("one\r\n", "one\n"),
        ("", "\u{feff}"),
        ("\u{feff}old\r\n", "new\n"),
        ("one\r\ntwo\n", "one\ntwo\r\n"),
    ] {
        files(d, &[("a.txt", a), ("b.txt", b), ("target.txt", a)]);
        let run = oxidemerge(d, &["--cli", "--patch", "fix.patch", "a.txt", "b.txt"]);
        assert_eq!(run.code, 1, "{}", run.stderr);
        let applied = Command::new("patch")
            .current_dir(d)
            .args(["target.txt", "fix.patch"])
            .output()
            .unwrap();
        assert!(
            applied.status.success(),
            "{} {}",
            String::from_utf8_lossy(&applied.stdout),
            String::from_utf8_lossy(&applied.stderr)
        );
        assert_eq!(std::fs::read(d.join("target.txt")).unwrap(), b.as_bytes());
    }
    std::fs::write(
        d.join("a.txt"),
        [0xff, 0xfe, b'o', 0, b'l', 0, b'd', 0, 10, 0],
    )
    .unwrap();
    files(d, &[("b.txt", "new\n")]);
    let run = oxidemerge(
        d,
        &[
            "--cli",
            "-t",
            "text",
            "--patch",
            "unsupported.patch",
            "a.txt",
            "b.txt",
        ],
    );
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("UTF-8"), "{}", run.stderr);
    assert!(!d.join("unsupported.patch").exists());
    let run = oxidemerge(d, &["--cli", "-t", "text", "a.txt", "b.txt"]);
    assert_eq!(run.code, 1);
}

#[test]
fn bom_files_keep_anchored_ignore_rules_during_patch_export() {
    let dir = tmp();
    let d = dir.path();
    std::fs::create_dir(d.join(".config")).unwrap();
    std::fs::write(
        d.join(".config/config.json"),
        r#"{"diff":{"line_filters_enabled":true,"line_filters":["^ignored"]}}"#,
    )
    .unwrap();
    let gap = (0..20).map(|i| format!("same {i}\n")).collect::<String>();
    let a = format!("\u{feff}ignored old\n{gap}old\n");
    let b = format!("\u{feff}ignored new\n{gap}new\n");
    files(d, &[("a.txt", &a), ("b.txt", &b)]);
    let run = oxidemerge(d, &["--cli", "--patch", "fix.patch", "a.txt", "b.txt"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let patch = read(d.join("fix.patch"));
    assert_eq!(patch.matches("@@ -").count(), 1, "{patch}");
    assert!(!patch.contains("ignored"), "{patch}");
}

#[test]
fn format_regression_cli_patches_apply_with_git() {
    let dir = tmp();
    let d = dir.path();
    std::fs::create_dir(d.join(".config")).unwrap();
    std::fs::write(
        d.join(".config/config.json"),
        r#"{"diff":{"ignore_eol":false,"ignore_codepage":false}}"#,
    )
    .unwrap();
    for (old, new) in [
        ("\u{feff}a\nb\n", "\u{feff}x\na\nb\n"),
        ("\u{feff}x\na\nb\n", "\u{feff}a\nb\n"),
        ("\u{feff}a\r\nb", "\u{feff}x\r\na\r\nb"),
        ("", "\u{feff}"),
        ("\u{feff}", ""),
        ("foo\nbar\n", "foo"),
        ("one\r\ntwo\n", "ONE\ntwo\r\n"),
    ] {
        files(d, &[("a.txt", old), ("b.txt", new), ("target.txt", old)]);
        let run = oxidemerge(
            d,
            &[
                "--cli",
                "--dl",
                "a/target.txt",
                "--dr",
                "b/target.txt",
                "--patch",
                "fix.patch",
                "a.txt",
                "b.txt",
            ],
        );
        assert_eq!(
            run.code, 1,
            "old={old:?}, target={new:?}, stderr={:?}",
            run.stderr
        );
        let applied = Command::new("git")
            .current_dir(d)
            .args([
                "-c",
                "core.autocrlf=false",
                "apply",
                "--whitespace=nowarn",
                "fix.patch",
            ])
            .env("GIT_CONFIG_GLOBAL", d.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git is required for format regressions");
        assert!(
            applied.status.success(),
            "old={old:?}, target={new:?}, patch={:?}, stderr={:?}",
            read(d.join("fix.patch")),
            String::from_utf8_lossy(&applied.stderr)
        );
        assert_eq!(
            read(d.join("target.txt")),
            new,
            "old={old:?}, target={new:?}, patch={:?}",
            read(d.join("fix.patch"))
        );
    }
}

#[cfg(unix)]
#[test]
fn converters_agree_for_files_folder_reports_and_failures() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    files(
        d,
        &[
            ("left/a.docx", "\0metadata-one\nvisible text\n"),
            ("right/a.docx", "\0metadata-two\nvisible text\n"),
        ],
    );
    std::fs::create_dir_all(d.join(".config")).unwrap();
    let config = |command: &str| {
        serde_json::json!({"unpackers":[{"enabled":true,"pattern":"*.docx","command":command}]})
            .to_string()
    };
    std::fs::write(d.join(".config/config.json"), config("tail -n +2 ${file}")).unwrap();
    let file = oxidemerge(d, &["--cli", "left/a.docx", "right/a.docx"]);
    assert_eq!(file.code, 0, "{}", file.stderr);
    let folder = oxidemerge(d, &["--cli", "-r", "left", "right"]);
    assert_eq!(folder.code, 0, "{}", folder.stderr);
    std::fs::write(d.join("right/a.docx"), "\0metadata-three\nchanged text\n").unwrap();
    let report = oxidemerge(
        d,
        &[
            "-r",
            "left",
            "right",
            "--report",
            "review.html",
            "--report-diffs",
        ],
    );
    assert_eq!(report.code, 1, "{}", report.stderr);
    let html = read(d.join("review.html"));
    assert!(html.contains("visible") && html.contains("changed"));
    assert!(!html.contains("metadata-three"));
    std::fs::write(
        d.join(".config/config.json"),
        config("printf partial; exit 9 # ${file}"),
    )
    .unwrap();
    assert_eq!(
        oxidemerge(d, &["--cli", "left/a.docx", "right/a.docx"]).code,
        2
    );
    assert_eq!(oxidemerge(d, &["--cli", "-r", "left", "right"]).code, 2);
}

#[test]
fn semantic_merge_validation_and_release_analysis_are_opt_in_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    files(
        d,
        &[
            ("a.json", r#"{"b":2,"a":1}"#),
            ("b.json", r#"{"a":1,"b":2}"#),
            ("a.yaml", "db:\n  port: 5432\n  host: x\n"),
            ("b.yml", "db:\n  host: x\n  port: 6543\n"),
            ("alias.yaml", "base: &b {port: 1}\ndb: *b\n"),
            ("a.toml", "[db]\nport = 5_432\n"),
            ("b.toml", "# same value\n[db]\nport = 5432\n"),
            ("list1.json", r#"[{"id":1,"v":1},{"id":2,"v":2}]"#),
            (
                "list2.json",
                r#"[{"id":3,"v":3},{"id":2,"v":2},{"id":1,"v":1}]"#,
            ),
            ("left", "a\nLEFT\nc\nd\ne\nf\n"),
            ("base", "a\nb\nc\nd\ne\nf\n"),
            ("right", "a\nb\nc\nd\ne\nRIGHT\n"),
            ("result", "a\nLEFT\nc\nd\ne\nRIGHT\n"),
            ("close", "a\nb\nc\nd\nCLOSE\nf\n"),
            ("old/old.txt", "same\n"),
            ("new/new.txt", "same\n"),
            ("old/app.ini", "k1=1\nk2=2\nk3=3\nk4=4\n"),
            ("new/main.ini", "k1=1\nk2=2\nk3=3\nk4=40\n"),
        ],
    );
    let r = oxidemerge(d, &["--semantic", "a.json", "b.json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.stdout.contains("policies"));
    assert_eq!(oxidemerge(d, &["--cli", "a.json", "b.json"]).code, 1);
    let keyed = oxidemerge(
        d,
        &[
            "--semantic",
            "--array-key",
            "id",
            "list1.json",
            "list2.json",
        ],
    );
    assert_eq!(keyed.code, 1, "{}", keyed.stderr);
    assert!(keyed.stdout.contains("\"kind\": \"moved\""));
    assert!(keyed.stdout.contains("\"from\": \"$[0]\""));
    assert!(keyed.stdout.contains("\"array_key\": \"id\""));
    assert_eq!(
        oxidemerge(d, &["--semantic", "--format", "ini", "a.json", "b.json"]).code,
        2
    );
    assert_eq!(
        oxidemerge(d, &["--semantic", "--format", "yaml", "a.json", "b.json"]).code,
        0
    );
    let yaml = oxidemerge(d, &["--semantic", "a.yaml", "b.yml"]);
    assert_eq!(yaml.code, 1, "{}", yaml.stderr);
    assert!(yaml.stdout.contains("\"format\": \"yaml\""));
    assert!(yaml.stdout.contains(r#"$[\"db\"][\"port\"]"#));
    let toml = oxidemerge(d, &["--semantic", "a.toml", "b.toml"]);
    assert_eq!(toml.code, 0, "{}", toml.stderr);
    assert_eq!(
        oxidemerge(d, &["--semantic", "a.yaml", "alias.yaml"]).code,
        2
    );
    let plan = oxidemerge(d, &["--merge-plan", "left", "base", "right"]);
    assert_eq!(plan.code, 0, "{}", plan.stderr);
    assert!(plan.stdout.contains("LEFT"));
    assert_eq!(read(d.join("base")), "a\nb\nc\nd\ne\nf\n");
    let close = oxidemerge(d, &["--merge-plan", "left", "base", "close"]);
    assert_eq!(close.code, 1, "{}", close.stderr);
    assert!(close.stdout.contains("\"nearby_edits\""));
    assert!(close.stdout.contains("\"mechanical\": false"));
    let validated = oxidemerge(d, &["--validate-merge", "result", "left", "base", "right"]);
    assert_eq!(validated.code, 0, "{}", validated.stderr);
    std::fs::write(d.join("result"), "CORRUPT\n").unwrap();
    assert_eq!(
        oxidemerge(d, &["--validate-merge", "result", "left", "base", "right"]).code,
        3
    );
    let release = oxidemerge(
        d,
        &[
            "--baseline-left",
            "folder:old",
            "--baseline-right",
            "folder:new",
            "--release-report",
            "release.json",
        ],
    );
    assert_eq!(release.code, 1, "{}", release.stderr);
    let json = read(d.join("release.json"));
    assert!(json.contains("\"moved\""));
    assert!(json.contains("\"renamed_modified\""));
    assert!(json.contains("\"similarity\": 75"));
    assert!(json.contains("\"captured_at\""));
    let split = oxidemerge(
        d,
        &[
            "--baseline-left",
            "folder:old",
            "--baseline-right",
            "folder:new",
            "--split-rename",
            "./main.ini",
        ],
    );
    assert_eq!(split.code, 1, "{}", split.stderr);
    assert!(!split.stdout.contains("\"renamed_modified\""));
    assert!(split.stdout.contains("\"split_renames\""));
    assert!(split.stderr.is_empty(), "{}", split.stderr);
    let unmatched = oxidemerge(
        d,
        &[
            "--baseline-left",
            "folder:old",
            "--baseline-right",
            "folder:new",
            "--split-rename",
            "nowhere.ini",
        ],
    );
    assert_eq!(unmatched.code, 1, "{}", unmatched.stderr);
    assert!(
        unmatched.stderr.contains("nowhere.ini: not an added path"),
        "{}",
        unmatched.stderr
    );
    let alone = oxidemerge(d, &["--split-rename", "main.ini", "old", "new"]);
    assert_eq!(alone.code, 2, "{}", alone.stderr);
    assert!(alone.stderr.contains("--split-rename"), "{}", alone.stderr);
    let scoped = oxidemerge(d, &["--impact", "--filter", "*.rs", "old", "new"]);
    assert_eq!(scoped.code, 0, "{}", scoped.stderr);
    assert!(scoped.stdout.contains("File excluded by scope"));
    assert_eq!(
        oxidemerge(
            d,
            &[
                "--impact",
                "--filter",
                "[F] missing-analysis-filter",
                "old",
                "new"
            ]
        )
        .code,
        2
    );
    let bad = oxidemerge(d, &["--semantic", "--report", "a.json", "a.json", "b.json"]);
    assert_eq!(bad.code, 2);
    assert_eq!(read(d.join("a.json")), r#"{"b":2,"a":1}"#);
}

#[test]
fn semantic_profiles_schemas_and_patches_work_from_the_command_line() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/structured");
    let page = read(samples.join("../README.md"));
    assert!(page.contains("lists 14 changes") && page.contains("Three changes remain"));
    let dir = tmp();
    let d = dir.path();
    for name in [
        "left.json",
        "right.json",
        "sensors.profile.json",
        "sensors.schema.json",
    ] {
        std::fs::copy(samples.join(name), d.join(name)).unwrap();
    }
    let json = |run: &Run| -> serde_json::Value {
        serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("{e}: {}", run.stderr))
    };
    let both = ["left.json", "right.json"];
    let with = |options: &[&str]| oxidemerge(d, &[options, &both].concat());

    let plain = with(&["--semantic"]);
    assert_eq!(plain.code, 1, "{}", plain.stderr);
    assert_eq!(json(&plain)["changes"].as_array().unwrap().len(), 14);
    assert!(json(&plain).get("ignored").is_none());
    let run = with(&["--semantic", "--semantic-profile", "sensors.profile.json"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let report = json(&run);
    assert_eq!(report["changes"].as_array().unwrap().len(), 3);
    assert_eq!(report["ignored_count"], 3);
    let status = |r: &serde_json::Value, n: usize| r["files"][n]["status"].clone();
    assert_eq!(status(&report["schema"], 0), "valid");
    assert_eq!(status(&report["schema"], 1), "invalid");

    // A schema on its own, and one that the command line asks for in a comparison.
    let schema = ["--schema", "sensors.schema.json"];
    let run = with(&schema);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert_eq!(json(&run)["files"][1]["findings"][0]["line"], 8);
    let one = |file: &str| oxidemerge(d, &[&schema[..], &[file]].concat()).code;
    assert_eq!(one("left.json"), 0);
    assert_eq!(with(&["--semantic", schema[0], schema[1]]).code, 2);
    files(
        d,
        &[
            ("remote.json", r#"{"$ref":"https://example.com/s.json"}"#),
            ("part.json", "{"),
            ("ok.yaml", "exported: 2026-01-01T00\nsite: x\nsensors: []\n"),
            ("typo.json", r#"{"version":1,"ignored":[]}"#),
            ("filter.json", r#"{"version":1,"ignore":["$.a[?(@.b)]"]}"#),
        ],
    );
    assert_eq!(one("ok.yaml"), 0);
    assert_eq!(one("part.json"), 2);
    for schema in ["remote.json", "part.json", "gone.json"] {
        let run = oxidemerge(d, &["--schema", schema, "left.json"]);
        assert_eq!(run.code, 2, "{schema}: {}", run.stdout);
    }
    for profile in ["typo.json", "filter.json", "gone.json"] {
        let run = with(&["--semantic", "--semantic-profile", profile]);
        assert_eq!(run.code, 2, "{profile}: {}", run.stdout);
        assert!(run.stderr.contains("Semantic profile"), "{}", run.stderr);
    }

    // Patches, which never replace a file that was read.
    let run = with(&[
        "--semantic",
        "--json-patch",
        "p.json",
        "--merge-patch",
        "m.json",
    ]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let patch: serde_json::Value = serde_json::from_str(&read(d.join("p.json"))).unwrap();
    assert_eq!(patch[0]["op"], "test");
    let merge: serde_json::Value = serde_json::from_str(&read(d.join("m.json"))).unwrap();
    assert_eq!(merge["tags"], serde_json::json!(["winter", "coastal"]));
    let before = read(d.join("left.json"));
    assert_eq!(with(&["--semantic", "--json-patch", "left.json"]).code, 2);
    assert_eq!(read(d.join("left.json")), before);
    let same = with(&[
        "--semantic",
        "--json-patch",
        "q.json",
        "--merge-patch",
        "q.json",
    ]);
    assert_eq!(same.code, 2);
    let yaml = oxidemerge(
        d,
        &["--semantic", "--json-patch", "q.json", "ok.yaml", "ok.yaml"],
    );
    assert_eq!(yaml.code, 2);
    assert!(!d.join("q.json").exists());

    // The result of a merge.
    files(
        d,
        &[
            ("s.json", r#"{"properties":{"a":{"maximum":5}}}"#),
            (
                "l.json",
                "{\n\"a\": 9,\n\"b\": 1,\n\"c\": 1,\n\"e\": 1,\n\"f\": 1,\n\"d\": 1\n}\n",
            ),
            (
                "b.json",
                "{\n\"a\": 1,\n\"b\": 1,\n\"c\": 1,\n\"e\": 1,\n\"f\": 1,\n\"d\": 1\n}\n",
            ),
            (
                "r.json",
                "{\n\"a\": 1,\n\"b\": 1,\n\"c\": 1,\n\"e\": 1,\n\"f\": 1,\n\"d\": 2\n}\n",
            ),
            (
                "out.json",
                "{\n\"a\": 9,\n\"b\": 1,\n\"c\": 1,\n\"e\": 1,\n\"f\": 1,\n\"d\": 2\n}\n",
            ),
        ],
    );
    let sides = ["l.json", "b.json", "r.json"];
    let check = [&["--validate-merge", "out.json"][..], &sides].concat();
    let run = oxidemerge(d, &check);
    assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
    let plan = [&["--schema", "s.json", "--merge-plan"][..], &sides].concat();
    let run = oxidemerge(d, &plan);
    assert_eq!(run.code, 1, "{} {}", run.stdout, run.stderr);
    assert!(run.stdout.contains("schema_not_met"));
    let run = oxidemerge(d, &[&["--schema", "s.json"][..], &check].concat());
    assert_eq!(run.code, 3, "{} {}", run.stdout, run.stderr);
    assert!(run.stdout.contains("schema_not_met"));
    // The name of the result need not tell what it is, if that of an input or --format does.
    for (from, to) in [
        ("out.json", "out"),
        ("l.json", "l"),
        ("b.json", "b"),
        ("r.json", "r"),
    ] {
        std::fs::copy(d.join(from), d.join(to)).unwrap();
    }
    let schema = ["--schema", "s.json", "--validate-merge", "out"];
    let run = oxidemerge(d, &[&schema[..], &sides].concat());
    assert_eq!(run.code, 3, "{} {}", run.stdout, run.stderr);
    let bare = [&schema[..], &["l", "b", "r"]].concat();
    let run = oxidemerge(d, &bare);
    assert_eq!(run.code, 2, "{} {}", run.stdout, run.stderr);
    assert!(run.stderr.contains("give --format"), "{}", run.stderr);
    let run = oxidemerge(d, &[&bare[..], &["--format", "json"]].concat());
    assert_eq!(run.code, 3, "{} {}", run.stdout, run.stderr);
    assert!(run.stdout.contains("schema_not_met"));
    // A schema is never passed over: XML has none.
    files(d, &[("x.xml", "<a/>\n")]);
    let xml = [
        "--schema",
        "s.json",
        "--merge-plan",
        "x.xml",
        "x.xml",
        "x.xml",
    ];
    let run = oxidemerge(d, &xml);
    assert_eq!(run.code, 2, "{} {}", run.stdout, run.stderr);
    assert!(run.stderr.contains("not XML"), "{}", run.stderr);
    let run = oxidemerge(d, &["--schema", "s.json", "--merge-plan", ".", ".", "."]);
    assert_eq!(run.code, 2, "{} {}", run.stdout, run.stderr);
    assert!(run.stderr.contains("not folders"), "{}", run.stderr);

    // Neither patch is written over by the other or by the report.
    for option in ["--merge-patch", "--report"] {
        let both = ["--semantic", "--json-patch", "p2.json", option, "p2.json"];
        let run = oxidemerge(d, &[&both[..], &["l.json", "r.json"]].concat());
        assert_eq!(run.code, 2, "{} {}", run.stdout, run.stderr);
        assert!(run.stderr.contains("a file each"), "{}", run.stderr);
        assert!(!d.join("p2.json").exists());
    }
}

#[test]
fn semantic_ambiguities_report_errors_instead_of_identical() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    files(
        d,
        &[
            ("a.json", r#"{"x":1,"x":2}"#),
            ("b.json", r#"{"x":2}"#),
            (
                "a.xml",
                "<!DOCTYPE a [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><a>&x;</a>",
            ),
            ("b.xml", "<a/>"),
        ],
    );
    for (a, b) in [("a.json", "b.json"), ("a.xml", "b.xml")] {
        let r = oxidemerge(d, &["--semantic", a, b]);
        assert_eq!(r.code, 2);
        assert!(r.stdout.contains("Text view"));
    }
}

#[test]
fn review_summary_accepts_version_one_archives_without_original_sources() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let f = std::fs::File::create(d.join("legacy.oxmreview")).unwrap();
    let mut writer = zip::ZipWriter::new(f);
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("manifest.json", options).unwrap();
    writer.write_all(br#"{"version":1,"saved":"baseline","labels":["left","right"],"options":{},"folder":{},"filter":"*","notes":{},"entries":[{"side":0,"path":"a.txt","directory":false,"modified":null,"converted":false},{"side":1,"path":"a.txt","directory":false,"modified":null,"converted":false}]}"#).unwrap();
    for (path, content) in [("data/0/a.txt", b"old"), ("data/1/a.txt", b"new")] {
        writer.start_file(path, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap();
    let r = oxidemerge(d, &["--review-summary", "legacy.oxmreview"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let summary: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(summary["total"], 1);
    assert_eq!(summary["unreviewed"], 1);
    assert_eq!(
        oxidemerge(
            d,
            &[
                "--review-summary",
                "legacy.oxmreview",
                "--report",
                "legacy.oxmreview"
            ]
        )
        .code,
        2
    );
}

#[test]
fn release_git_sources_record_immutable_commits_and_leave_the_working_tree_alone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(d)
            .env("GIT_CONFIG_GLOBAL", d.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q"]).status.success());
    files(d, &[("file.txt", "first\n")]);
    assert!(git(&["add", "file.txt"]).status.success());
    assert!(git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "first"
    ])
    .status
    .success());
    let first = String::from_utf8(git(&["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_owned();
    files(d, &[("file.txt", "second\n")]);
    assert!(git(&["add", "file.txt"]).status.success());
    assert!(git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "second"
    ])
    .status
    .success());
    let second = String::from_utf8(git(&["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_owned();
    files(d, &[("file.txt", "uncommitted\n")]);
    let report_dir = tempfile::tempdir().unwrap();
    let report_path = report_dir.path().join("release.json");
    let r = oxidemerge(
        d,
        &[
            "--baseline-left",
            "git:HEAD~1:.",
            "--baseline-right",
            "git:HEAD:.",
            "--release-report",
            report_path.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    let report: serde_json::Value = serde_json::from_str(&read(&report_path)).unwrap();
    assert_eq!(report["left"]["resolved_commit"], first);
    assert_eq!(report["right"]["resolved_commit"], second);
    assert_eq!(read(d.join("file.txt")), "uncommitted\n");
    assert!(git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "--allow-empty",
        "-qm",
        "advance"
    ])
    .status
    .success());
    let saved: serde_json::Value = serde_json::from_str(&read(&report_path)).unwrap();
    assert_eq!(saved, report);
}

#[test]
fn folder_merge_validation_checks_written_results_without_merging_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    files(
        d,
        &[
            ("left/a.txt", "a\nLEFT\nc\nd\n"),
            ("base/a.txt", "a\nb\nc\nd\n"),
            ("right/a.txt", "a\nb\nc\nRIGHT\n"),
            ("merged/a.txt", "a\nLEFT\nc\nRIGHT\n"),
        ],
    );
    let good = oxidemerge(d, &["--validate-merge", "merged", "left", "base", "right"]);
    assert_eq!(good.code, 0, "{}", good.stderr);
    assert_eq!(read(d.join("base/a.txt")), "a\nb\nc\nd\n");
    files(d, &[("merged/a.txt", "incorrect\n")]);
    let bad = oxidemerge(d, &["--validate-merge", "merged", "left", "base", "right"]);
    assert_eq!(bad.code, 3, "{}", bad.stderr);
}

#[test]
fn merge_validation_rejects_eol_conflicts_even_when_output_matches_the_base() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    files(d, &[("left", "a\r\n"), ("base", "a\n"), ("right", "a\r")]);
    std::fs::create_dir(d.join(".config")).unwrap();
    std::fs::write(
        d.join(".config/config.json"),
        r#"{"diff":{"ignore_eol":false,"ignore_codepage":false}}"#,
    )
    .unwrap();
    let run = oxidemerge(d, &["--validate-merge", "base", "left", "base", "right"]);
    assert_eq!(run.code, 3, "{} {}", run.stdout, run.stderr);
    assert!(run.stdout.contains("unresolved_conflict"));
    assert_eq!(read(d.join("base")), "a\n");
}

/// The capture times of `report`, the only part of a report that differs between runs, blanked.
fn without_capture_times(report: &str) -> String {
    let mut out = String::new();
    let mut rest = report;
    while let Some(at) = rest.find("captured_at") {
        let (head, tail) = rest.split_at(at);
        out.push_str(head);
        // "captured_at": "2026-11-01T13:38:33Z", quoted with `"` or `&quot;`
        let time = tail
            .char_indices()
            .find(|(_, c)| c.is_ascii_digit())
            .map(|(i, _)| i)
            .filter(|&i| i < 40 && tail.get(i..i + 20).is_some_and(|t| t.ends_with('Z')))
            .unwrap_or_else(|| panic!("a capture time after {}", &tail[..40.min(tail.len())]));
        out.push_str(&tail[..time]);
        out.push_str("CAPTURE-TIME");
        rest = &tail[time + 20..];
    }
    out.push_str(rest);
    out
}

/// Semantic, release summary and impact reports of fixed inputs match the reports saved under
/// `tests/fixtures/reports`, so any change to their content or layout is a reviewed change.
/// After an intended change, `OXIDEMERGE_UPDATE_REPORTS=1 cargo test --test cli reports_match`
/// saves the new reports to review in the diff.
#[test]
fn reports_match_the_saved_reference_reports() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let mut inputs = vec![
        (
            "a.json",
            r#"{"name":"svc","db":{"host":"x","port":5432},"items":[{"id":1,"v":1},{"id":2,"v":2}]}"#,
        ),
        (
            "b.json",
            r#"{"name":"svc","db":{"host":"x","port":6543},"items":[{"id":2,"v":2},{"id":1,"v":10}]}"#,
        ),
    ];
    let project = [
        ("src/lib.rs", "mod parser;\npub use parser::parse;\n"),
        ("src/main.rs", "use crate::parser::{parse, Token};\n\nfn main() {\n    let _t = Token;\n    println!(\"{}\", parse(\"x\"));\n}\n"),
        ("web/app.js", "import { format as fmt } from \"./util.js\";\n\nconsole.log(fmt(1));\n"),
        ("py/main.py", "from .helpers import normalize\n\nprint(normalize(\" a \"))\n"),
        ("c/main.c", "#include \"limits.h\"\n\nint main(void) { return LIMIT; }\n"),
        ("README.md", "Set db.timeout in config.json.\n"),
        ("notes.txt", "unchanged\n"),
    ];
    for side in ["old", "new"] {
        for (name, text) in project {
            inputs.push((Box::leak(format!("{side}/{name}").into_boxed_str()), text));
        }
    }
    inputs.extend([
        (
            "old/src/parser.rs",
            "pub fn parse(s: &str) -> usize {\n    s.len()\n}\n\npub struct Token;\n",
        ),
        (
            "new/src/parser.rs",
            "pub fn parse(s: &str) -> usize {\n    s.trim().len()\n}\n\npub struct Token;\n",
        ),
        (
            "old/web/util.js",
            "export function format(x) {\n  return String(x);\n}\n",
        ),
        (
            "new/web/util.js",
            "export function format(x, digits) {\n  return Number(x).toFixed(digits);\n}\n",
        ),
        (
            "old/py/helpers.py",
            "def normalize(text):\n    return text.strip()\n",
        ),
        (
            "new/py/helpers.py",
            "def normalize(text):\n    return text.strip().lower()\n",
        ),
        ("old/c/limits.h", "#define LIMIT 3\n"),
        ("new/c/limits.h", "#define LIMIT 4\n"),
        (
            "old/config.json",
            "{\"db\": {\"timeout\": 30, \"host\": \"x\"}}\n",
        ),
        (
            "new/config.json",
            "{\"db\": {\"timeout\": 60, \"host\": \"x\"}}\n",
        ),
        ("old/docs/guide.txt", "moved file\n"),
        ("new/guide.txt", "moved file\n"),
        ("old/app.ini", "k1=1\nk2=2\nk3=3\nk4=4\n"),
        ("new/main.ini", "k1=1\nk2=2\nk3=3\nk4=40\n"),
    ]);
    files(d, &inputs);
    let saved = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reports");
    let update = std::env::var_os("OXIDEMERGE_UPDATE_REPORTS").is_some();
    let mut differing = Vec::new();
    for ext in ["json", "xml"] {
        let runs: [(&str, Vec<&str>); 3] = [
            (
                "semantic",
                vec![
                    "--semantic",
                    "--array-key",
                    "id",
                    "a.json",
                    "b.json",
                    "--report",
                ],
            ),
            (
                "release-summary",
                vec![
                    "--baseline-left",
                    "folder:old",
                    "--baseline-right",
                    "folder:new",
                    "--release-report",
                ],
            ),
            ("impact", vec!["--impact", "old", "new", "--report"]),
        ];
        for (name, mut args) in runs {
            let file = format!("{name}.{ext}");
            args.push(&file);
            let run = oxidemerge(d, &args);
            assert_eq!(run.code, 1, "{file}: {}", run.stderr);
            let report = without_capture_times(&read(d.join(&file)));
            if update {
                std::fs::create_dir_all(&saved).unwrap();
                std::fs::write(saved.join(&file), &report).unwrap();
            } else if report != read(saved.join(&file)) {
                differing.push(file);
            }
        }
    }
    assert!(
        differing.is_empty(),
        "{differing:?} differ from tests/fixtures/reports; after an intended change, rerun with \
         OXIDEMERGE_UPDATE_REPORTS=1 and review the diff"
    );
}

#[test]
fn command_line_version_displays_the_same_build_identifier_as_about() {
    let dir = tempfile::tempdir().unwrap();
    let run = oxidemerge(dir.path(), &["--version"]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains(env!("CARGO_PKG_VERSION")));
    assert!(run
        .stdout
        .contains(&format!("(build {})", env!("OXIDEMERGE_BUILD_ID"))));
}

#[test]
fn folders_are_synchronized_from_a_plan_checked_again_before_applying() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[
            ("src/a.txt", "new\n"),
            ("src/sub/b.txt", "b\n"),
            ("dst/a.txt", "old\n"),
            ("dst/extra.txt", "extra\n"),
        ],
    );
    let plan = oxidemerge(
        d,
        &[
            "--sync-plan",
            "mirror",
            "src",
            "dst",
            "--report",
            "plan.json",
        ],
    );
    assert_eq!(plan.code, 1, "{}", plan.stderr);
    let json = read(d.join("plan.json"));
    assert!(json.contains("\"replace\"") && json.contains("\"delete\""));
    assert!(!json.contains(d.to_str().unwrap()), "no absolute paths");
    assert_eq!(
        read(d.join("dst/a.txt")),
        "old\n",
        "planning changes nothing"
    );

    let unconfirmed = oxidemerge(d, &["--sync-apply", "plan.json", "src", "dst"]);
    assert_eq!(unconfirmed.code, 2);
    assert_eq!(read(d.join("dst/extra.txt")), "extra\n");
    let filtered = oxidemerge(
        d,
        &[
            "--sync-apply",
            "plan.json",
            "--yes",
            "--filter",
            "*.md",
            "src",
            "dst",
        ],
    );
    assert_eq!(filtered.code, 2);
    assert!(filtered.stderr.contains("filter"), "{}", filtered.stderr);
    assert_eq!(read(d.join("dst/extra.txt")), "extra\n");

    files(d, &[("dst/a.txt", "OLD\n")]);
    let stale = oxidemerge(d, &["--sync-apply", "plan.json", "--yes", "src", "dst"]);
    assert_eq!(stale.code, 2, "{}", stale.stdout);
    assert_eq!(read(d.join("dst/a.txt")), "OLD\n");

    let plan = oxidemerge(
        d,
        &[
            "--sync-plan",
            "mirror",
            "src",
            "dst",
            "--report",
            "plan.json",
        ],
    );
    assert_eq!(plan.code, 1);
    // A file touched without changing its contents still fits the plan.
    std::fs::File::options()
        .write(true)
        .open(d.join("src/a.txt"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    let applied = oxidemerge(d, &["--sync-apply", "plan.json", "--yes", "src", "dst"]);
    assert_eq!(applied.code, 0, "{}{}", applied.stdout, applied.stderr);
    assert!(applied.stdout.contains("\"applied\""));
    assert_eq!(read(d.join("dst/a.txt")), "new\n");
    assert_eq!(read(d.join("dst/sub/b.txt")), "b\n");
    assert!(!d.join("dst/extra.txt").exists());
    let again = oxidemerge(d, &["--sync-plan", "update", "src", "dst"]);
    assert_eq!(again.code, 0, "{}", again.stdout);

    std::fs::write(
        d.join("future.json"),
        json.replacen("\"version\": 1", "\"version\": 99", 1),
    )
    .unwrap();
    let future = oxidemerge(d, &["--sync-apply", "future.json", "--yes", "src", "dst"]);
    assert_eq!(future.code, 2);
    assert!(future.stderr.contains("99"), "{}", future.stderr);
    let nested = oxidemerge(d, &["--sync-plan", "mirror", "src", "src/sub"]);
    assert_eq!(nested.code, 2);
    let recover = oxidemerge(d, &["--sync-recover"]);
    assert_eq!(recover.code, 0, "{}", recover.stdout);
    let yes_alone = oxidemerge(d, &["--yes", "src", "dst"]);
    assert_eq!(yes_alone.code, 2, "{}", yes_alone.stdout);
}

#[test]
fn a_compare_job_writes_what_its_command_line_writes() {
    let t = tmp();
    let d = t.path();
    folders(d);
    files(
        d,
        &[(
            "jobs/nightly.oxjob",
            r#"{"version": 1, "jobs": [
                {"name": "folders", "kind": "compare", "left": "../left", "right": "../right",
                 "recursive": true, "report": "../job.csv"}]}"#,
        )],
    );
    // A report outside the job file's folder is written only when allowed.
    let refused = oxidemerge(d, &["--job", "jobs/nightly.oxjob"]);
    assert_eq!(refused.code, 2, "{}{}", refused.stdout, refused.stderr);
    assert!(refused.stderr.contains("--yes"), "{}", refused.stderr);
    assert!(!d.join("job.csv").exists());
    let job = oxidemerge(d, &["--job", "jobs/nightly.oxjob", "--yes"]);
    assert_eq!(job.code, 1, "{}{}", job.stdout, job.stderr);
    let summary: serde_json::Value = serde_json::from_str(&job.stdout).unwrap();
    assert_eq!(summary["exit_code"], 1);
    assert_eq!(summary["jobs"][0]["name"], "folders");
    assert_eq!(summary["jobs"][0]["exit_code"], 1);
    let direct = oxidemerge(d, &["-r", "left", "right", "--report", "direct.csv"]);
    assert_eq!(direct.code, 1);
    // The same rows; the header names the folders as the job file's folder reaches them.
    let rows = |p: &str| {
        read(d.join(p))
            .lines()
            .skip(2)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(rows("job.csv"), rows("direct.csv"));
    let header = read(d.join("job.csv"));
    let first = header.lines().next().unwrap();
    assert!(
        first.ends_with(&format!("jobs{}../left", std::path::MAIN_SEPARATOR)),
        "{first}"
    );
}

#[test]
fn a_sync_job_changes_nothing_without_yes_and_stops_the_jobs_after_it() {
    let t = tmp();
    let d = t.path();
    files(
        d,
        &[
            ("src/a.txt", "new\n"),
            ("dst/a.txt", "old\n"),
            ("dst/extra.txt", "extra\n"),
            (
                "sync.oxjob",
                r#"{"version": 1, "jobs": [
                    {"kind": "sync_plan", "source": "src", "destination": "dst",
                     "mode": "mirror", "report": "plan.json"},
                    {"name": "mirror", "kind": "sync", "source": "src", "destination": "dst",
                     "mode": "mirror", "apply": true},
                    {"name": "after", "kind": "compare", "left": "src", "right": "dst"}]}"#,
            ),
        ],
    );
    let refused = oxidemerge(d, &["--job", "sync.oxjob"]);
    assert_eq!(refused.code, 2, "{}{}", refused.stdout, refused.stderr);
    let summary: serde_json::Value = serde_json::from_str(&refused.stdout).unwrap();
    assert_eq!(summary["jobs"][0]["exit_code"], 1, "the plan has changes");
    assert!(summary["jobs"][1]["error"]
        .as_str()
        .unwrap()
        .contains("--yes"));
    assert_eq!(summary["not_run"][0], "after");
    assert!(read(d.join("plan.json")).contains("\"delete\""));
    assert_eq!(read(d.join("dst/a.txt")), "old\n");
    assert_eq!(read(d.join("dst/extra.txt")), "extra\n");

    let applied = oxidemerge(d, &["--job", "sync.oxjob", "--yes"]);
    assert_eq!(applied.code, 1, "{}{}", applied.stdout, applied.stderr);
    let summary: serde_json::Value = serde_json::from_str(&applied.stdout).unwrap();
    assert_eq!(summary["jobs"][1]["sync"]["status"], "applied");
    assert_eq!(
        summary["jobs"][2]["exit_code"], 0,
        "identical after the sync"
    );
    assert_eq!(read(d.join("dst/a.txt")), "new\n");
    assert!(!d.join("dst/extra.txt").exists());
}

#[test]
fn jobs_go_on_after_a_failure_only_when_asked_and_large_deletions_need_leave() {
    let t = tmp();
    let d = t.path();
    std::fs::create_dir_all(d.join("src")).unwrap();
    for i in 0..60 {
        files(d, &[(&format!("dst/f{i}.txt"), "x\n")]);
    }
    files(
        d,
        &[
            ("a.txt", "a\n"),
            (
                "jobs.oxjob",
                r#"{"version": 1, "continue_on_error": true, "jobs": [
                    {"kind": "compare", "left": "missing.txt", "right": "a.txt"},
                    {"kind": "sync", "source": "src", "destination": "dst",
                     "mode": "mirror", "apply": true},
                    {"kind": "compare", "left": "a.txt", "right": "a.txt"}]}"#,
            ),
        ],
    );
    let run = oxidemerge(d, &["--job", "jobs.oxjob", "--yes"]);
    assert_eq!(run.code, 2);
    let summary: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(summary["jobs"][0]["exit_code"], 2);
    assert!(summary["jobs"][1]["error"]
        .as_str()
        .unwrap()
        .contains("allow_large_deletion"));
    assert_eq!(summary["jobs"][2]["exit_code"], 0);
    assert_eq!(std::fs::read_dir(d.join("dst")).unwrap().count(), 60);

    let with_paths = oxidemerge(d, &["--job", "jobs.oxjob", "a.txt", "a.txt"]);
    assert_eq!(with_paths.code, 2);
    for option in ["-r", "--ignore-case", "--filter=*.c", "--method=date"] {
        let with_option = oxidemerge(d, &["--job", "jobs.oxjob", option]);
        assert_eq!(with_option.code, 2, "{option}");
        assert!(with_option.stdout.is_empty(), "{option}: no job runs");
    }
    files(d, &[("future.oxjob", r#"{"version": 9, "jobs": []}"#)]);
    let future = oxidemerge(d, &["--job", "future.oxjob", "--lang", "en"]);
    assert_eq!(future.code, 2);
    assert!(future.stderr.contains("version 9"), "{}", future.stderr);
}

#[test]
fn pdf_reports_are_written_for_text_and_folder_compares() {
    let dir = tmp();
    let d = dir.path();
    files(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\nthree\n")]);
    let run = oxidemerge(d, &["a.txt", "b.txt", "--report", "t.pdf", "--unified"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let pdf = std::fs::read(d.join("t.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF-"), "a PDF file");
    assert!(!run.stderr.contains("note:"), "{}", run.stderr);

    folders(d);
    let run = oxidemerge(
        d,
        &[
            "left",
            "right",
            "-r",
            "--report",
            "f.pdf",
            "--report-diffs",
            "--page-size",
            "letter",
            "--whole-file",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    let pdf = std::fs::read(d.join("f.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(
        String::from_utf8_lossy(&pdf).contains("612"),
        "Letter pages"
    );

    // PDF options without a PDF report are pointed out.
    let run = oxidemerge(d, &["a.txt", "b.txt", "--report", "t.html", "--portrait"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains("--portrait only applies to .pdf"),
        "{}",
        run.stderr
    );
}

#[cfg(unix)]
#[test]
fn sync_links_copies_symbolic_links_as_links_from_a_plan_and_a_job() {
    let dir = tmp();
    let d = dir.path();
    files(d, &[("src/a.txt", "a\n"), ("dst/a.txt", "a\n")]);
    std::os::unix::fs::symlink("a.txt", d.join("src/to-a")).unwrap();
    std::os::unix::fs::symlink("gone", d.join("dst/old-link")).unwrap();

    // Without --sync-links a link is left alone.
    let plain = oxidemerge(d, &["--sync-plan", "mirror", "src", "dst"]);
    assert!(plain.stdout.contains("\"conflict\""), "{}", plain.stdout);

    let plan = oxidemerge(
        d,
        &[
            "--sync-plan",
            "mirror",
            "--sync-links",
            "src",
            "dst",
            "--report",
            "plan.json",
        ],
    );
    assert_eq!(plan.code, 1, "{}", plan.stderr);
    assert!(read(d.join("plan.json")).contains("\"copy_links\": true"));
    let applied = oxidemerge(d, &["--sync-apply", "plan.json", "--yes", "src", "dst"]);
    assert_eq!(applied.code, 0, "{}{}", applied.stdout, applied.stderr);
    assert_eq!(
        std::fs::read_link(d.join("dst/to-a")).unwrap(),
        Path::new("a.txt")
    );
    assert!(std::fs::symlink_metadata(d.join("dst/old-link")).is_err());

    // A job takes it as "copy_links", only for synchronizations.
    std::os::unix::fs::symlink("a.txt", d.join("src/second")).unwrap();
    std::fs::write(
        d.join("links.oxjob"),
        r#"{"version": 1, "jobs": [{"kind": "sync", "source": "src", "destination": "dst",
            "mode": "mirror", "apply": true, "copy_links": true}]}"#,
    )
    .unwrap();
    let job = oxidemerge(d, &["--job", "links.oxjob", "--yes"]);
    assert_eq!(job.code, 0, "{}{}", job.stdout, job.stderr);
    assert!(std::fs::symlink_metadata(d.join("dst/second")).is_ok_and(|m| m.is_symlink()));
    std::fs::write(
        d.join("bad.oxjob"),
        r#"{"version": 1, "jobs": [{"kind": "compare", "left": "src", "right": "dst",
            "copy_links": true}]}"#,
    )
    .unwrap();
    let bad = oxidemerge(d, &["--job", "bad.oxjob"]);
    assert_eq!(bad.code, 2);
    assert!(bad.stdout.contains("copy_links"), "{}", bad.stdout);
}

#[test]
fn diff_style_labels_title_the_sides_and_descriptions_win_over_them() {
    let d = tmp();
    let d = d.path();
    files(d, &[("old.txt", "a\nb\n"), ("new.txt", "a\nB\n")]);
    // As Subversion's --diff-cmd calls it: -u, then one -L per file, then the files.
    let run = oxidemerge(
        d,
        &[
            "--report",
            "labels.html",
            "-u",
            "-L",
            "f.txt\t(revision 1)",
            "-L",
            "f.txt\t(working copy)",
            "old.txt",
            "new.txt",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    let html = read(d.join("labels.html"));
    assert!(html.contains("f.txt\t(revision 1)"), "left label");
    assert!(html.contains("f.txt\t(working copy)"), "right label");

    // A file named with a leading dash still has its title taken as one.
    let run = oxidemerge(
        d,
        &[
            "--report",
            "dash.html",
            "-L",
            "-notes.txt\t(revision 1)",
            "-L",
            "-notes.txt\t(working copy)",
            "old.txt",
            "new.txt",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(read(d.join("dash.html")).contains("-notes.txt\t(revision 1)"));

    let run = oxidemerge(
        d,
        &[
            "--report",
            "described.html",
            "--label",
            "Left label",
            "--label",
            "Right label",
            "--dr",
            "Mine",
            "old.txt",
            "new.txt",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    let html = read(d.join("described.html"));
    assert!(
        html.contains("Left label"),
        "a label fills a side with no description"
    );
    assert!(
        html.contains("Mine") && !html.contains("Right label"),
        "--dr wins"
    );
}

#[test]
fn subversion_working_copies_compare_with_their_revisions() {
    let d = tmp();
    let d = d.path();
    let svn = |dir: &Path, program: &str, args: &[&str]| {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(dir);
        // A UTF-8 locale is how `svn` is given names on Unix. Windows uses the
        // ANSI code page instead, and a UTF-8 locale does not change that.
        if !cfg!(windows) {
            cmd.env(
                "LC_CTYPE",
                if cfg!(target_os = "macos") {
                    "UTF-8"
                } else {
                    "C.UTF-8"
                },
            );
        }
        cmd.output()
    };
    let repo = d.join("repo");
    if svn(d, "svnadmin", &["create", repo.to_str().unwrap()]).is_err() {
        eprintln!("Subversion is not installed; skipped");
        return;
    }
    let url = format!(
        "file:///{}",
        repo.to_str()
            .unwrap()
            .replace('\\', "/")
            .trim_start_matches('/')
    );
    let wc = d.join("wc");
    let ok = |dir: &Path, program: &str, args: &[&str]| {
        let out = svn(dir, program, args).unwrap();
        assert!(
            out.status.success(),
            "{program} {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    ok(d, "svn", &["checkout", "-q", &url, wc.to_str().unwrap()]);
    // A name with an @ (a peg revision to svn) and letters that are not ASCII.
    files(&wc, &[("f.txt", "one\n"), ("a @b/é.txt", "x\n")]);
    ok(&wc, "svn", &["add", "-q", "f.txt", "a @b@"]);
    ok(&wc, "svn", &["commit", "-q", "-m", "first"]);
    files(&wc, &[("f.txt", "two\n"), ("later.txt", "new\n")]);
    ok(&wc, "svn", &["add", "-q", "later.txt"]);
    ok(&wc, "svn", &["commit", "-q", "-m", "second"]);
    ok(&wc, "svn", &["update", "-q"]);

    let run = oxidemerge(&wc, &["--cli", "--rev", "BASE", "f.txt"]);
    assert_eq!(run.code, 0, "unchanged since BASE: {}", run.stderr);
    files(&wc, &[("f.txt", "three\n"), ("a @b/é.txt", "y\n")]);
    let run = oxidemerge(&wc, &["--cli", "--rev", "BASE", "f.txt"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("-two") && run.stdout.contains("+three"),
        "{}",
        run.stdout
    );
    // r1, as svn log prints it, is revision 1.
    let run = oxidemerge(&wc, &["--cli", "--git-rev", "r1", "f.txt"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("-one") && run.stdout.contains("+three"),
        "{}",
        run.stdout
    );
    let run = oxidemerge(&wc, &["--cli", "--rev", "BASE", "a @b/é.txt"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("-x") && run.stdout.contains("+y"),
        "{}",
        run.stdout
    );

    // A folder: later.txt was added after revision 1.
    let run = oxidemerge(
        &wc,
        &[
            "--lang", "en", "--cli", "--rev", "1", "-f", "*.txt", "-r", ".",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    let later = run.stdout.lines().find(|l| l.starts_with("later.txt"));
    assert!(
        later.is_some_and(|l| l.contains("Right only")),
        "{}",
        run.stdout
    );
    let run = oxidemerge(&wc, &["--cli", "--rev", "BASE", "a @b"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("é.txt"), "{}", run.stdout);

    // A folder that was not there in revision 1 compares as empty, as in Git.
    files(&wc, &[("added/n.txt", "n\n")]);
    ok(&wc, "svn", &["add", "-q", "added"]);
    ok(&wc, "svn", &["commit", "-q", "-m", "third"]);
    let run = oxidemerge(&wc, &["--lang", "en", "--cli", "--rev", "1", "-r", "added"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("Right only"), "{}", run.stdout);

    // A file added later, and one deleted afterwards, still compare as two revisions.
    let run = oxidemerge(
        &wc,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "1",
            "--rev-right",
            "2",
            "later.txt",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("new"), "{}", run.stdout);
    ok(&wc, "svn", &["delete", "-q", "later.txt"]);
    ok(&wc, "svn", &["commit", "-q", "-m", "gone"]);
    let run = oxidemerge(
        &wc,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "1",
            "--rev-right",
            "2",
            "later.txt",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("new"), "{}", run.stdout);
    ok(&wc, "svn", &["update", "-q"]);
    let run = oxidemerge(
        &wc,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "1",
            "--rev-right",
            "2",
            "later.txt",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("new"), "{}", run.stdout);

    let run = oxidemerge(&wc, &["--cli", "--rev", "99", "f.txt"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("E160006"), "{}", run.stderr);
    let run = oxidemerge(
        &wc,
        &["--cli", "--rev-left", "1", "--rev-right", "99", "f.txt"],
    );
    assert_eq!(run.code, 2, "{}", run.stderr);
    let run = oxidemerge(&wc, &["--cli", "--rev=-r1", "f.txt"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("invalid revision"), "{}", run.stderr);

    // Scheduled for deletion: BASE is still the working-copy revision, not a URL peg.
    ok(&wc, "svn", &["delete", "-q", "f.txt"]);
    let run = oxidemerge(
        &wc,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "BASE",
            "--rev-right",
            "1",
            "f.txt",
        ],
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("three") && run.stdout.contains("one"),
        "{}",
        run.stdout
    );
    assert!(!run.stderr.contains("E195002"), "{}", run.stderr);
    ok(&wc, "svn", &["revert", "-q", "f.txt"]);

    // Two folder revisions stay a folder compare after the working copy becomes a file.
    std::fs::create_dir(wc.join("node")).unwrap();
    std::fs::write(wc.join("node/x"), "one\n").unwrap();
    ok(&wc, "svn", &["add", "-q", "node"]);
    ok(&wc, "svn", &["commit", "-q", "-m", "folder"]);
    ok(&wc, "svn", &["update", "-q"]);
    std::fs::write(wc.join("node/x"), "two\n").unwrap();
    ok(&wc, "svn", &["commit", "-q", "-m", "folder again"]);
    ok(&wc, "svn", &["update", "-q"]);
    ok(&wc, "svn", &["delete", "-q", "node"]);
    ok(&wc, "svn", &["commit", "-q", "-m", "gone"]);
    ok(&wc, "svn", &["update", "-q"]);
    std::fs::write(wc.join("node"), "now-file\n").unwrap();
    ok(&wc, "svn", &["add", "-q", "node"]);
    ok(&wc, "svn", &["commit", "-q", "-m", "file"]);
    ok(&wc, "svn", &["update", "-q"]);
    let run = oxidemerge(
        &wc,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "5",
            "--rev-right",
            "6",
            "node",
        ],
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains("Text files are different"),
        "{}",
        run.stdout
    );

    // A file in one revision and a folder in the next is not compared as an empty folder.
    ok(&wc, "svn", &["delete", "-q", "node"]);
    ok(&wc, "svn", &["commit", "-q", "-m", "file gone"]);
    ok(&wc, "svn", &["update", "-q"]);
    std::fs::create_dir(wc.join("node")).unwrap();
    std::fs::write(wc.join("node/x"), "in\n").unwrap();
    ok(&wc, "svn", &["add", "-q", "node"]);
    ok(&wc, "svn", &["commit", "-q", "-m", "folder again"]);
    let run = oxidemerge(
        &wc,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "8",
            "--rev-right",
            "10",
            "node",
        ],
    );
    assert_eq!(run.code, 2, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stderr.contains("file") && run.stderr.contains("folder"),
        "{}",
        run.stderr
    );
}

/// A tag of a Subversion repository, by its place in it and by its whole URL, is a side of a
/// compare and a release baseline; `HEAD` is named by its number.
#[test]
fn subversion_tags_are_sides_and_baselines() {
    let tmp = tmp();
    let d = tmp.path();
    let repo = d.join("repo");
    let run = |dir: &Path, program: &str, args: &[&str]| {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(dir).output()
    };
    if run(d, "svnadmin", &["create", repo.to_str().unwrap()]).is_err() {
        eprintln!("Subversion is not installed; skipped");
        return;
    }
    let slashes = repo.to_str().unwrap().replace('\\', "/");
    let url = format!("file:///{}", slashes.trim_start_matches('/'));
    let wc = d.join("wc");
    let svn = |dir: &Path, args: &[&str]| {
        let out = run(dir, "svn", args).unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "svn {args:?}: {error}");
    };
    svn(d, &["checkout", "-q", &url, wc.to_str().unwrap()]);
    files(&wc, &[("trunk/n.txt", "one\n")]);
    svn(&wc, &["add", "-q", "trunk"]);
    svn(&wc, &["commit", "-q", "-m", "first"]);
    svn(&wc, &["copy", "-q", "-m", "tag", "^/trunk", "^/tag 1"]);
    files(&wc, &[("trunk/n.txt", "two\n")]);
    svn(&wc, &["commit", "-q", "-m", "third"]);

    for tag in ["^/tag 1".to_string(), format!("{url}/tag 1@2")] {
        let left = ["--rev-left", &tag, "--rev-right", "HEAD"];
        let mut args = vec!["--lang", "en", "--cli", "-r"];
        args.extend(left);
        args.push("trunk");
        let run = oxidemerge(&wc, &args);
        assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
        assert!(run.stdout.contains("n.txt"), "{}", run.stdout);
        assert!(!run.stdout.contains("only"), "{}", run.stdout);
        let left = format!("svn:{tag}:trunk");
        let sides = ["--baseline-left", &left, "--baseline-right"];
        let run = oxidemerge(&wc, &[&sides[..], &["svn:HEAD:trunk"]].concat());
        assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
        let number = if tag.ends_with("@2") { "2" } else { "3" };
        let left = format!(r#""resolved_commit": "{number}""#);
        assert!(run.stdout.contains(&left), "{}", run.stdout);
        assert!(run.stdout.contains(r#""resolved_commit": "3""#));
    }
    let run = oxidemerge(&wc, &["--cli", "--rev", "^/tag 1/n.txt", "trunk/n.txt"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("-one") && run.stdout.contains("+two"));
    let elsewhere = "file:///elsewhere/tags/1";
    let run = oxidemerge(&wc, &["--cli", "--rev", elsewhere, "trunk"]);
    assert_eq!(run.code, 2);
    assert!(
        run.stderr.contains("not in the repository"),
        "{}",
        run.stderr
    );
}

/// A letter Mercurial can store here. On Windows it has to survive the ANSI code page:
/// `é` does on 1252, and `中` does on 950. A page that has neither still runs the ASCII cases.
fn mercurial_letter() -> &'static str {
    for letter in ["é", "中", "я", "ä"] {
        if ansi_round_trips(letter) {
            return letter;
        }
    }
    "x"
}

#[cfg(not(windows))]
fn ansi_round_trips(_text: &str) -> bool {
    true
}

#[cfg(windows)]
fn ansi_round_trips(text: &str) -> bool {
    use windows_sys::Win32::Globalization::{GetACP, MultiByteToWideChar, WideCharToMultiByte};
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    // SAFETY: takes no arguments and only reads a system setting.
    let cp = unsafe { GetACP() };
    if cp == 65001 {
        return true;
    }
    // SAFETY: `wide` is NUL-terminated; a null output with length 0 only asks for the size.
    let bytes_len = unsafe {
        WideCharToMultiByte(
            cp,
            0,
            wide.as_ptr(),
            -1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
            std::ptr::null_mut(),
        )
    };
    if bytes_len <= 1 {
        return false;
    }
    let mut bytes = vec![0u8; bytes_len as usize];
    // SAFETY: `wide` is NUL-terminated, and `bytes` has room for the `bytes_len` bytes given.
    let wrote = unsafe {
        WideCharToMultiByte(
            cp,
            0,
            wide.as_ptr(),
            -1,
            bytes.as_mut_ptr(),
            bytes_len,
            std::ptr::null(),
            std::ptr::null_mut(),
        )
    };
    if wrote <= 1 {
        return false;
    }
    // SAFETY: `bytes` is NUL-terminated; a null output with length 0 only asks for the size.
    let wide_len =
        unsafe { MultiByteToWideChar(cp, 0, bytes.as_ptr(), -1, std::ptr::null_mut(), 0) };
    if wide_len <= 1 {
        return false;
    }
    let mut back = vec![0u16; wide_len as usize];
    // SAFETY: `bytes` is NUL-terminated, and `back` has room for the `wide_len` units given.
    unsafe {
        MultiByteToWideChar(cp, 0, bytes.as_ptr(), -1, back.as_mut_ptr(), wide_len);
    }
    back.pop();
    String::from_utf16(&back).ok().as_deref() == Some(text)
}

#[test]
fn mercurial_repositories_compare_with_their_revisions() {
    let d = tmp();
    let d = d.path();
    let repo = d.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let hgrc = d.join("hgrc");
    std::fs::write(&hgrc, "").unwrap();
    // Windows Mercurial reads names in the ANSI code page. Forcing UTF-8 makes a name
    // that code page can spell fail to add. Unix builds already use UTF-8.
    let hg = |args: &[&str]| {
        let mut cmd = Command::new("hg");
        cmd.args(args)
            .current_dir(&repo)
            .env("HGRCPATH", &hgrc)
            .env("HGUSER", "test")
            .env("HGPLAIN", "1");
        if cfg!(windows) {
            cmd.env_remove("HGENCODING");
        } else {
            cmd.env("HGENCODING", "utf-8");
        }
        cmd.output()
    };
    if hg(&["init"]).is_err() {
        eprintln!("Mercurial is not installed; skipped");
        return;
    }
    let ok = |args: &[&str]| {
        let out = hg(args).unwrap();
        assert!(
            out.status.success(),
            "hg {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    // Brackets would be a pattern to hg. The letter is one this system's ANSI code page
    // can spell: Mercurial on Windows cannot open a name outside that page.
    let extra = mercurial_letter();
    let nested = format!("a b[x]/{extra}.txt");
    files(&repo, &[("f.txt", "one\n"), (nested.as_str(), "x\n")]);
    ok(&["add", "-q"]);
    ok(&["commit", "-q", "-m", "first"]);
    files(&repo, &[("f.txt", "two\n"), ("later.txt", "new\n")]);
    ok(&["add", "-q", "later.txt"]);
    ok(&["commit", "-q", "-m", "second"]);
    let env = [("HGRCPATH", hgrc.to_str().unwrap())];

    let run = oxidemerge_with_env(&repo, &["--cli", "--rev", ".", "f.txt"], &env);
    assert_eq!(run.code, 0, "unchanged since the parent: {}", run.stderr);
    files(&repo, &[("f.txt", "three\n"), (nested.as_str(), "y\n")]);
    // No revision is the working copy's parent, and the title says which.
    let run = oxidemerge_with_env(&repo, &["--cli", "--rev", "", "f.txt"], &env);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("-two") && run.stdout.contains("+three"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("f.txt @ ."), "{}", run.stdout);
    let run = oxidemerge_with_env(&repo, &["--cli", "--rev", "0", "f.txt"], &env);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("-one"), "{}", run.stdout);
    let run = oxidemerge_with_env(&repo, &["--cli", "--rev", ".", &nested], &env);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("-x") && run.stdout.contains("+y"),
        "{}",
        run.stdout
    );

    let run = oxidemerge_with_env(
        &repo,
        &[
            "--lang", "en", "--cli", "--rev", "0", "-f", "*.txt", "-r", ".",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    let later = run.stdout.lines().find(|l| l.starts_with("later.txt"));
    assert!(
        later.is_some_and(|l| l.contains("Right only")),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains(".hg_archival"), "{}", run.stdout);
    // A folder with no files in that revision compares as empty.
    files(&repo, &[("new/n.txt", "n\n")]);
    let run = oxidemerge_with_env(
        &repo,
        &["--lang", "en", "--cli", "--rev", "0", "-r", "new"],
        &env,
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("n.txt"), "{}", run.stdout);

    // Mercurial counts back from the tip with negative numbers.
    let run = oxidemerge_with_env(&repo, &["--cli", "--rev=-2", "f.txt"], &env);
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("-one"), "{}", run.stdout);

    let run = oxidemerge_with_env(&repo, &["--cli", "--rev", "nosuch", "f.txt"], &env);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("unknown revision"), "{}", run.stderr);

    let run = oxidemerge_with_env(
        &repo,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "0",
            "--rev-right",
            "1",
            "later.txt",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("new"), "{}", run.stdout);
    ok(&["rm", "later.txt"]);
    ok(&["commit", "-m", "gone"]);
    let run = oxidemerge_with_env(
        &repo,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "1",
            "--rev-right",
            "2",
            "later.txt",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("new") && run.stdout.contains("not there"),
        "{}",
        run.stdout
    );

    // Two folder revisions stay a folder compare after the working copy becomes a file.
    std::fs::create_dir(repo.join("node")).unwrap();
    std::fs::write(repo.join("node/x"), "one\n").unwrap();
    ok(&["add", "node/x"]);
    ok(&["commit", "-m", "folder"]);
    std::fs::write(repo.join("node/x"), "two\n").unwrap();
    ok(&["commit", "-m", "folder again"]);
    ok(&["rm", "node/x"]);
    let _ = std::fs::remove_dir(repo.join("node"));
    std::fs::write(repo.join("node"), "now-file\n").unwrap();
    ok(&["add", "node"]);
    ok(&["commit", "-m", "file"]);
    let run = oxidemerge_with_env(
        &repo,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "3",
            "--rev-right",
            "4",
            "node",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains("Text files are different"),
        "{}",
        run.stdout
    );
}

#[test]
fn a_path_in_no_working_copy_names_every_system_looked_for() {
    let d = tmp();
    let d = d.path();
    files(d, &[("f.txt", "a\n")]);
    let run = oxidemerge_with_env(
        d,
        &["--cli", "--rev", "HEAD", "f.txt"],
        &[(
            "GIT_CEILING_DIRECTORIES",
            d.parent().unwrap().to_str().unwrap(),
        )],
    );
    assert_eq!(run.code, 2);
    assert!(
        run.stderr
            .contains("is not in a Git, Subversion or Mercurial working copy"),
        "{}",
        run.stderr
    );
}

#[test]
fn paths_on_a_server_are_checked_before_anything_connects() {
    let t = tmp();
    let d = t.path();
    files(d, &[("a.txt", "a\n")]);
    let no_password = [
        ("OXIDEMERGE_REMOTE_PASSWORD", ""),
        ("OXIDEMERGE_PROXY_PASSWORD", ""),
    ];
    let run = |args: &[&str]| {
        let mut all = vec!["--cli", "--lang", "en"];
        all.extend(args);
        oxidemerge_with_env(d, &all, &no_password)
    };

    let bad = run(&["sftp://", "a.txt"]);
    assert_eq!(bad.code, 2);
    assert!(bad.stderr.contains("Not a server path"), "{}", bad.stderr);

    // A password in the address is refused, and not repeated where others may see it.
    let password = run(&["sftp://ann:hunter2@127.0.0.1/x", "a.txt"]);
    assert_eq!(password.code, 2);
    assert!(
        password.stderr.contains("OXIDEMERGE_REMOTE_PASSWORD"),
        "{}",
        password.stderr
    );
    assert!(!password.stderr.contains("hunter2"), "{}", password.stderr);

    let ftp = run(&["ftp://ann@127.0.0.1:1/x", "a.txt"]);
    assert_eq!(ftp.code, 2);
    assert!(
        ftp.stderr.contains("OXIDEMERGE_REMOTE_PASSWORD"),
        "{}",
        ftp.stderr
    );

    let key = run(&["--ssh-key", "a.txt", "ftps://ann@127.0.0.1:1/x", "a.txt"]);
    assert_eq!(key.code, 2);
    assert!(!key.stderr.is_empty());

    // So is a password in a proxy's address, and an address that is not a proxy's.
    let proxy = |url: &str| run(&["--proxy", url, "ftp://127.0.0.1:1/x", "a.txt"]);
    let password = proxy("socks5://bob:hunter2@127.0.0.1:1");
    assert_eq!(password.code, 2);
    assert!(
        password.stderr.contains("OXIDEMERGE_PROXY_PASSWORD"),
        "{}",
        password.stderr
    );
    assert!(!password.stderr.contains("hunter2"), "{}", password.stderr);
    let bad = proxy("ftp://127.0.0.1:1");
    assert_eq!(bad.code, 2);
    assert!(bad.stderr.contains("Not a proxy address"), "{}", bad.stderr);

    // A client certificate is read before anything connects.
    let cert = run(&["--client-cert", "a.txt", "ftps://127.0.0.1:1/x", "a.txt"]);
    assert_eq!(cert.code, 2);
    assert!(
        cert.stderr.contains("Cannot read a certificate"),
        "{}",
        cert.stderr
    );

    // Nothing listens on port 1: the error names the server.
    let anonymous = run(&["ftp://127.0.0.1:1/x", "a.txt"]);
    assert_eq!(anonymous.code, 2);
    assert!(
        anonymous.stderr.contains("127.0.0.1"),
        "{}",
        anonymous.stderr
    );

    files(
        d,
        &[(
            "remote.oxjob",
            r#"{"version": 1, "jobs": [
                {"name": "site", "kind": "compare", "left": "a.txt",
                 "right": "ftp://ann@127.0.0.1:1/a.txt"}]}"#,
        )],
    );
    let job = oxidemerge_with_env(d, &["--job", "remote.oxjob", "--lang", "en"], &no_password);
    assert_eq!(job.code, 2, "{}{}", job.stdout, job.stderr);
    let summary: serde_json::Value = serde_json::from_str(&job.stdout).unwrap();
    assert!(summary["jobs"][0]["error"]
        .as_str()
        .unwrap()
        .contains("OXIDEMERGE_REMOTE_PASSWORD"));
}

/// Two archives are compared as the folders they unpack to, as the window compares them, and
/// the report names them, not the temporary folders they were unpacked to.
#[test]
fn archives_are_reported_as_the_folders_they_hold() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let make = |name: &str, files: &[(&str, &str)]| {
        let mut b = tar::Builder::new(std::fs::File::create(d.join(name)).unwrap());
        for (n, text) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(text.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, n, text.as_bytes()).unwrap();
        }
        b.finish().unwrap();
    };
    make("left.tar", &[("same.txt", "x\n"), ("changed.txt", "old\n")]);
    make(
        "right.tar",
        &[("same.txt", "x\n"), ("changed.txt", "new\n")],
    );

    let run = oxidemerge(d, &["--report", "report.txt", "left.tar", "right.tar"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let text = std::fs::read_to_string(d.join("report.txt")).unwrap();
    assert!(text.contains("changed.txt"), "{text}");
    assert!(text.contains("left.tar"), "{text}");
    assert!(
        !text.contains("oxidemerge-"),
        "a temporary folder is named:\n{text}"
    );

    make("same.tar", &[("same.txt", "x\n"), ("changed.txt", "old\n")]);
    let run = oxidemerge(d, &["--cli", "left.tar", "same.tar"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
}

/// An archive is compared with a folder as the folder it unpacks to, and an encrypted one is
/// opened with the password in `OXIDEMERGE_ARCHIVE_PASSWORD`.
#[test]
fn an_encrypted_archive_is_compared_with_a_folder() {
    use std::io::Write as _;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    {
        let mut w = zip::ZipWriter::new(std::fs::File::create(d.join("a.zip")).unwrap());
        let o = zip::write::SimpleFileOptions::default()
            .with_aes_encryption(zip::AesMode::Aes256, "sesame");
        w.start_file("f.txt", o).unwrap();
        w.write_all(b"same\n").unwrap();
        w.finish().unwrap();
    }
    std::fs::create_dir(d.join("folder")).unwrap();
    std::fs::write(d.join("folder/f.txt"), "same\n").unwrap();

    let none = oxidemerge(d, &["--cli", "a.zip", "folder"]);
    assert_eq!(none.code, 2, "{}", none.stderr);
    assert!(
        none.stderr.contains("OXIDEMERGE_ARCHIVE_PASSWORD"),
        "{}",
        none.stderr
    );

    let env = [("OXIDEMERGE_ARCHIVE_PASSWORD", "wrong")];
    let wrong = oxidemerge_with_env(d, &["--cli", "a.zip", "folder"], &env);
    assert_eq!(wrong.code, 2, "{}", wrong.stderr);
    assert!(wrong.stderr.contains("wrong"), "{}", wrong.stderr);

    let env = [("OXIDEMERGE_ARCHIVE_PASSWORD", "sesame")];
    let ok = oxidemerge_with_env(d, &["--cli", "a.zip", "folder"], &env);
    assert_eq!(ok.code, 0, "{}{}", ok.stdout, ok.stderr);
}

#[test]
fn two_revisions_compare_without_the_working_copy() {
    let d = tmp();
    let d = d.path();
    let git = |args: &[&str]| {
        Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(d)
            .env("GIT_CONFIG_GLOBAL", d.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
    };
    if git(&["init", "-q"]).is_err() {
        eprintln!("git is not installed; skipped");
        return;
    }
    std::fs::write(d.join(".gitignore"), ".config/\n").unwrap();
    files(d, &[("f.txt", "one\n"), ("same.txt", "same\n")]);
    assert!(git(&["add", "-A"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "first"]).unwrap().status.success());
    assert!(git(&["tag", "v1"]).unwrap().status.success());
    files(d, &[("f.txt", "two\n")]);
    assert!(git(&["commit", "-qam", "second"]).unwrap().status.success());
    // the working copy matches neither
    files(d, &[("f.txt", "three\n")]);
    let env = [
        (
            "GIT_CONFIG_GLOBAL",
            d.join(".gitconfig").to_str().unwrap().to_string(),
        ),
        ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
    ];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();

    let run = oxidemerge_with_env(
        d,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "v1",
            "--rev-right",
            "HEAD",
            "f.txt",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.contains("one") && run.stdout.contains("two"));
    assert!(!run.stdout.contains("three"), "{}", run.stdout);

    // a commit with its parent: the same
    let run = oxidemerge_with_env(d, &["--cli", "--commit", "HEAD", "f.txt"], &env);
    assert_eq!(run.code, 1, "{}", run.stderr);
    // the same revision twice is identical, whatever the working copy holds
    let run = oxidemerge_with_env(
        d,
        &[
            "--cli",
            "--rev-left",
            "HEAD",
            "--rev-right",
            "HEAD",
            "f.txt",
        ],
        &env,
    );
    assert_eq!(run.code, 0, "{}", run.stderr);

    // only the changed files, the unchanged ones counted
    let run = oxidemerge_with_env(
        d,
        &[
            "--lang",
            "en",
            "--cli",
            "-r",
            "--rev-left",
            "v1",
            "--rev-right",
            "HEAD",
            "--revision-scope",
            "changed",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    // same.txt and .gitignore
    assert!(run.stderr.contains("2 unchanged"), "{}", run.stderr);
    assert!(!run.stdout.contains("same.txt"), "{}", run.stdout);

    // a revision that is not there is an error, never identical
    let run = oxidemerge_with_env(
        d,
        &[
            "--cli",
            "--rev-left",
            "nope",
            "--rev-right",
            "HEAD",
            "f.txt",
        ],
        &env,
    );
    assert_eq!(run.code, 2);
    let run = oxidemerge_with_env(d, &["--cli", "--revision-scope", "changed", "f.txt"], &env);
    assert_eq!(run.code, 2);
    // A file has no unchanged siblings to leave out: changed scope still compares it.
    let run = oxidemerge_with_env(
        d,
        &[
            "--cli",
            "--rev-left",
            "v1",
            "--rev-right",
            "HEAD",
            "--revision-scope",
            "changed",
            "f.txt",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("one") && run.stdout.contains("two"),
        "{}",
        run.stdout
    );

    // a relative name gone from the working copy still compares the two revisions
    std::fs::remove_file(d.join("f.txt")).unwrap();
    let run = oxidemerge_with_env(
        d,
        &["--cli", "--rev-left", "v1", "--rev-right", "HEAD", "f.txt"],
        &env,
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(
        run.stdout.contains("one") && run.stdout.contains("two"),
        "{}",
        run.stdout
    );

    // A conflicted index entry has no stage 0; INDEX compare still has to open it.
    files(d, &[("f.txt", "ours\n")]);
    assert!(git(&["add", "f.txt"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "ours"]).unwrap().status.success());
    assert!(git(&["checkout", "-qb", "topic", "HEAD~1"])
        .unwrap()
        .status
        .success());
    files(d, &[("f.txt", "theirs\n")]);
    assert!(git(&["commit", "-qam", "topic"]).unwrap().status.success());
    assert!(git(&["checkout", "-q", "-"]).unwrap().status.success());
    let _ = git(&["merge", "topic"]);
    let unmerged = git(&["diff", "--name-only", "--diff-filter=U"]).unwrap();
    assert!(
        String::from_utf8_lossy(&unmerged.stdout).contains("f.txt"),
        "{}",
        String::from_utf8_lossy(&unmerged.stdout)
    );
    let run = oxidemerge_with_env(
        d,
        &[
            "--cli",
            "--rev-left",
            "INDEX",
            "--rev-right",
            "WORKTREE",
            "f.txt",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(
        !run.stderr.contains("No such file"),
        "{}{}",
        run.stdout,
        run.stderr
    );
    assert!(
        run.stdout.contains("ours") && run.stdout.contains("<<<<<<<"),
        "{}",
        run.stdout
    );
    files(d, &[("f.txt", "resolved-in-worktree\n")]);
    let run = oxidemerge_with_env(
        d,
        &[
            "--cli",
            "--rev-left",
            "INDEX",
            "--rev-right",
            "HEAD",
            "f.txt",
        ],
        &env,
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        !run.stdout.contains("resolved-in-worktree"),
        "{}",
        run.stdout
    );

    // Two file revisions stay a file compare after the working copy becomes a folder.
    let _ = git(&["merge", "--abort"]);
    files(d, &[("node", "one\n")]);
    assert!(git(&["add", "node"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "node one"])
        .unwrap()
        .status
        .success());
    files(d, &[("node", "two\n")]);
    assert!(git(&["commit", "-qam", "node two"])
        .unwrap()
        .status
        .success());
    std::fs::remove_file(d.join("node")).unwrap();
    std::fs::create_dir(d.join("node")).unwrap();
    std::fs::write(d.join("node/x"), "wc\n").unwrap();
    let run = oxidemerge_with_env(
        d,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "HEAD~1",
            "--rev-right",
            "HEAD",
            "node",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains("-one") && run.stdout.contains("+two"),
        "{}",
        run.stdout
    );

    // A file replaced by a folder is not compared as an empty folder.
    std::fs::remove_dir_all(d.join("node")).unwrap();
    files(d, &[("node", "file-content\n")]);
    assert!(git(&["add", "node"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "node file"])
        .unwrap()
        .status
        .success());
    std::fs::remove_file(d.join("node")).unwrap();
    std::fs::create_dir(d.join("node")).unwrap();
    std::fs::write(d.join("node/x"), "in\n").unwrap();
    assert!(git(&["add", "-A"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "node folder"])
        .unwrap()
        .status
        .success());
    let run = oxidemerge_with_env(
        d,
        &[
            "--lang",
            "en",
            "--cli",
            "--rev-left",
            "HEAD~1",
            "--rev-right",
            "HEAD",
            "node",
        ],
        &env,
    );
    assert_eq!(run.code, 2, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stderr.contains("file") && run.stderr.contains("folder"),
        "{}",
        run.stderr
    );
}

#[cfg(unix)]
#[test]
fn two_revision_changed_scope_compares_retargeted_symlinks() {
    let d = tmp();
    let d = d.path();
    let git = |args: &[&str]| {
        Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(d)
            .env("GIT_CONFIG_GLOBAL", d.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
    };
    if git(&["init", "-q"]).is_err() {
        eprintln!("git is not installed; skipped");
        return;
    }
    files(d, &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    std::os::unix::fs::symlink("a.txt", d.join("rel.txt")).unwrap();
    assert!(git(&["add", "-A"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "first"]).unwrap().status.success());
    std::fs::remove_file(d.join("rel.txt")).unwrap();
    std::os::unix::fs::symlink("b.txt", d.join("rel.txt")).unwrap();
    assert!(git(&["add", "rel.txt"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "retarget"])
        .unwrap()
        .status
        .success());
    let env = [
        (
            "GIT_CONFIG_GLOBAL",
            d.join(".gitconfig").to_str().unwrap().to_string(),
        ),
        ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
    ];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let run = oxidemerge_with_env(
        d,
        &[
            "--lang",
            "en",
            "--cli",
            "-r",
            "--rev-left",
            "HEAD~1",
            "--rev-right",
            "HEAD",
            "--revision-scope",
            "changed",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(
        !run.stdout.contains("not a regular file")
            && !run.stdout.contains("Left only")
            && !run.stdout.contains("Right only"),
        "{}",
        run.stdout
    );

    std::fs::create_dir(d.join("sub")).unwrap();
    std::fs::remove_file(d.join("rel.txt")).unwrap();
    std::os::unix::fs::symlink("../a.txt", d.join("sub/rel.txt")).unwrap();
    assert!(git(&["add", "-A"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "nested"]).unwrap().status.success());
    std::fs::remove_file(d.join("sub/rel.txt")).unwrap();
    std::os::unix::fs::symlink("../b.txt", d.join("sub/rel.txt")).unwrap();
    assert!(git(&["add", "sub/rel.txt"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "nested-retarget"])
        .unwrap()
        .status
        .success());
    let run = oxidemerge_with_env(
        d,
        &[
            "--lang",
            "en",
            "--cli",
            "-r",
            "--rev-left",
            "HEAD~1",
            "--rev-right",
            "HEAD",
            "--revision-scope",
            "changed",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(!run.stdout.contains("not a regular file"), "{}", run.stdout);
}

#[cfg(unix)]
#[test]
fn changed_folder_compare_does_not_fail_on_a_dangling_symlink() {
    let d = tmp();
    let d = d.path();
    let git = |args: &[&str]| {
        Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(d)
            .env("GIT_CONFIG_GLOBAL", d.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
    };
    if git(&["init", "-q"]).is_err() {
        eprintln!("git is not installed; skipped");
        return;
    }
    files(d, &[("keep.txt", "same\n")]);
    assert!(git(&["add", "-A"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "first"]).unwrap().status.success());
    std::os::unix::fs::symlink("missing.txt", d.join("dangling.txt")).unwrap();
    assert!(git(&["add", "dangling.txt"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "dangling"])
        .unwrap()
        .status
        .success());
    let env = [
        (
            "GIT_CONFIG_GLOBAL",
            d.join(".gitconfig").to_str().unwrap().to_string(),
        ),
        ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
    ];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let run = oxidemerge_with_env(
        d,
        &[
            "--lang",
            "en",
            "--cli",
            "-r",
            "--rev-left",
            "HEAD~1",
            "--rev-right",
            "HEAD",
            "--revision-scope",
            "changed",
        ],
        &env,
    );
    assert_ne!(run.code, 2, "{}{}", run.stdout, run.stderr);
    assert!(!run.stdout.contains("not a regular file"), "{}", run.stdout);
}

#[cfg(unix)]
#[test]
fn index_folder_compare_does_not_fail_on_a_dangling_symlink() {
    let d = tmp();
    let d = d.path();
    let git = |args: &[&str]| {
        Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(d)
            .env("GIT_CONFIG_GLOBAL", d.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
    };
    if git(&["init", "-q"]).is_err() {
        eprintln!("git is not installed; skipped");
        return;
    }
    files(d, &[("secret.txt", "secret\n")]);
    std::os::unix::fs::symlink("missing.txt", d.join("dangling.txt")).unwrap();
    assert!(git(&["add", "-A"]).unwrap().status.success());
    assert!(git(&["commit", "-qm", "first"]).unwrap().status.success());
    let env = [
        (
            "GIT_CONFIG_GLOBAL",
            d.join(".gitconfig").to_str().unwrap().to_string(),
        ),
        ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
    ];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let run = oxidemerge_with_env(
        d,
        &[
            "--lang",
            "en",
            "--cli",
            "-r",
            "--rev-left",
            "INDEX",
            "--rev-right",
            "HEAD",
        ],
        &env,
    );
    assert_ne!(run.code, 2, "{}{}", run.stdout, run.stderr);
    assert!(!run.stdout.contains("not a regular file"), "{}", run.stdout);
}

#[test]
fn merge_recovery_with_nothing_to_undo_succeeds() {
    let d = tmp();
    let run = oxidemerge(d.path(), &["--merge-recover"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("\"recovered\""), "{}", run.stdout);
    let run = oxidemerge(d.path(), &["--merge-recover", "x"]);
    assert_eq!(run.code, 2);
}

/// What starts version control tools with settings of their own, and a merge tool that writes
/// what it is told and exits with the code it is told.
struct MergeTools {
    dir: tempfile::TempDir,
    /// `$1` is the file to write, `$2` what to write, `$3` the exit code.
    tool: String,
}

impl MergeTools {
    fn new() -> MergeTools {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("tool.sh");
        script(&tool, "printf '%s\\n' \"$2\" > \"$1\"\nexit \"$3\"\n");
        MergeTools {
            // The shell of Git for Windows takes it with `/`.
            tool: tool.display().to_string().replace('\\', "/"),
            dir,
        }
    }

    fn run(&self, cwd: &Path, program: &str, args: &[&str]) -> std::io::Result<Output> {
        let d = self.dir.path();
        Command::new(program)
            .args(args)
            .current_dir(cwd)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", d.join("gitconfig"))
            .env("HGRCPATH", d.join("hgrc"))
            .env("HGUSER", "test")
            .stdin(std::process::Stdio::null())
            .output()
    }

    fn ok(&self, cwd: &Path, program: &str, args: &[&str]) -> String {
        let out = self.run(cwd, program, args).unwrap();
        assert!(
            out.status.success(),
            "{program} {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

/// Writes a shell script that can be run, on Windows by the shell that Git brings.
fn script(path: &Path, text: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{text}")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// With the settings the user guide gives, each version-control tool takes a merge tool's exit
/// code 1 (a draft, or closed without finishing) as unresolved, even when the merged file was
/// written to; 0 resolves it. A stand-in for OxideMerge writes a draft or a finished result and
/// exits as OxideMerge would.
#[test]
fn git_keeps_a_draft_unresolved_and_takes_a_finished_merge() {
    let tools = MergeTools::new();
    let (d, tool) = (tools.dir.path(), &tools.tool);
    let run = |cwd: &Path, program: &str, args: &[&str]| tools.run(cwd, program, args);
    let ok = |cwd: &Path, program: &str, args: &[&str]| tools.ok(cwd, program, args);
    // Git: trustExitCode true
    if run(d, "git", &["--version"]).is_ok() {
        for (code, resolved) in [("1", false), ("0", true)] {
            let repo = d.join(format!("git{code}"));
            std::fs::create_dir(&repo).unwrap();
            ok(&repo, "git", &["init", "-q"]);
            for (k, v) in [
                ("user.name", "t"),
                ("user.email", "t@example.invalid"),
                ("commit.gpgsign", "false"),
                ("mergetool.keepBackup", "false"),
                ("mergetool.oxm.trustExitCode", "true"),
            ] {
                ok(&repo, "git", &["config", k, v]);
            }
            let cmd = format!("'{tool}' \"$MERGED\" merged {code}");
            ok(&repo, "git", &["config", "mergetool.oxm.cmd", &cmd]);
            std::fs::write(repo.join("f.txt"), "base\n").unwrap();
            ok(&repo, "git", &["add", "."]);
            ok(&repo, "git", &["commit", "-qm", "base"]);
            ok(&repo, "git", &["checkout", "-qb", "other"]);
            std::fs::write(repo.join("f.txt"), "theirs\n").unwrap();
            ok(&repo, "git", &["commit", "-qam", "theirs"]);
            ok(&repo, "git", &["checkout", "-q", "-"]);
            std::fs::write(repo.join("f.txt"), "ours\n").unwrap();
            ok(&repo, "git", &["commit", "-qam", "ours"]);
            let _ = run(&repo, "git", &["merge", "-q", "other"]);
            let _ = run(&repo, "git", &["mergetool", "--tool=oxm", "--no-prompt"]);
            let unmerged = ok(&repo, "git", &["diff", "--name-only", "--diff-filter=U"]);
            assert_eq!(
                unmerged.trim().is_empty(),
                resolved,
                "git, exit {code}: {unmerged}"
            );
        }
    }
}

/// With the settings the user guide gives, each version-control tool takes a merge tool's exit
/// code 1 (a draft, or closed without finishing) as unresolved, even when the merged file was
/// written to; 0 resolves it. A stand-in for OxideMerge writes a draft or a finished result and
/// exits as OxideMerge would.
#[cfg(unix)]
#[test]
fn mercurial_keeps_a_draft_unresolved_and_takes_a_finished_merge() {
    let tools = MergeTools::new();
    let (d, tool) = (tools.dir.path(), &tools.tool);
    let run = |cwd: &Path, program: &str, args: &[&str]| tools.run(cwd, program, args);
    let ok = |cwd: &Path, program: &str, args: &[&str]| tools.ok(cwd, program, args);
    // Mercurial: the merge-tools settings of the guide
    if run(d, "hg", &["--version"]).is_ok() {
        for (code, resolved) in [("1", false), ("0", true)] {
            let repo = d.join(format!("hg{code}"));
            std::fs::create_dir(&repo).unwrap();
            std::fs::write(
                d.join("hgrc"),
                format!(
                    "[ui]\nmerge = oxm\n[merge-tools]\noxm.executable = {tool}\n\
                     oxm.args = $output merged {code}\noxm.checkchanged = true\n\
                     oxm.premerge = False\n"
                ),
            )
            .unwrap();
            ok(&repo, "hg", &["init"]);
            std::fs::write(repo.join("f.txt"), "base\n").unwrap();
            ok(&repo, "hg", &["commit", "-q", "-A", "-m", "base"]);
            std::fs::write(repo.join("f.txt"), "theirs\n").unwrap();
            ok(&repo, "hg", &["commit", "-q", "-m", "theirs"]);
            ok(&repo, "hg", &["update", "-q", "0"]);
            std::fs::write(repo.join("f.txt"), "ours\n").unwrap();
            ok(&repo, "hg", &["commit", "-q", "-m", "ours"]);
            let _ = run(&repo, "hg", &["merge", "-q", "--noninteractive"]);
            let list = ok(&repo, "hg", &["resolve", "--list"]);
            let unresolved = list.lines().any(|l| l.starts_with("U "));
            assert_eq!(!unresolved, resolved, "hg, exit {code}: {list}");
        }
    }
}

/// With the settings the user guide gives, each version-control tool takes a merge tool's exit
/// code 1 (a draft, or closed without finishing) as unresolved, even when the merged file was
/// written to; 0 resolves it. A stand-in for OxideMerge writes a draft or a finished result and
/// exits as OxideMerge would.
#[cfg(unix)]
#[test]
fn subversion_keeps_a_draft_unresolved_and_takes_a_finished_merge() {
    let tools = MergeTools::new();
    let (d, tool) = (tools.dir.path(), &tools.tool);
    let run = |cwd: &Path, program: &str, args: &[&str]| tools.run(cwd, program, args);
    let ok = |cwd: &Path, program: &str, args: &[&str]| tools.ok(cwd, program, args);
    // Subversion: merge-tool-cmd, with --accept launch
    let svnadmin = run(d, "svnadmin", &["--version", "--quiet"]);
    if svnadmin.as_ref().is_ok_and(|o| o.status.success()) {
        for (code, resolved) in [("1", false), ("0", true)] {
            let root = d.join(format!("svn{code}"));
            std::fs::create_dir(&root).unwrap();
            let repo = root.join("repo");
            ok(&root, "svnadmin", &["create", &repo.display().to_string()]);
            let url = format!("file://{}", repo.display());
            let conf = root.join("conf");
            std::fs::create_dir(&conf).unwrap();
            // svn passes: base theirs mine merged wcpath
            let wrapper = root.join("merge.sh");
            script(&wrapper, &format!("exec '{tool}' \"$4\" merged {code}\n"));
            std::fs::write(
                conf.join("config"),
                format!("[helpers]\nmerge-tool-cmd = {}\n", wrapper.display()),
            )
            .unwrap();
            let c = conf.display().to_string();
            let svn = |cwd: &Path, args: &[&str]| {
                let mut all = vec!["--config-dir", c.as_str(), "--non-interactive"];
                all.extend_from_slice(args);
                ok(cwd, "svn", &all)
            };
            let (a, b) = (root.join("a"), root.join("b"));
            svn(&root, &["checkout", "-q", &url, &a.display().to_string()]);
            std::fs::write(a.join("f.txt"), "base\n").unwrap();
            svn(&a, &["add", "-q", "f.txt"]);
            svn(&a, &["commit", "-q", "-m", "base"]);
            svn(&root, &["checkout", "-q", &url, &b.display().to_string()]);
            std::fs::write(a.join("f.txt"), "theirs\n").unwrap();
            svn(&a, &["commit", "-q", "-m", "theirs"]);
            std::fs::write(b.join("f.txt"), "ours\n").unwrap();
            // stdin is not a terminal here, which svn would take as --non-interactive. After
            // the tool, svn asks whether to mark the file resolved, only when it exited 0:
            // answered yes, as a person would.
            let mut update = Command::new("svn")
                .args(["--config-dir", c.as_str(), "update", "--force-interactive"])
                .args(["--accept", "launch"])
                .current_dir(&b)
                .env("LC_ALL", "C")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            {
                use std::io::Write;
                let _ = update.stdin.take().unwrap().write_all(b"r\n");
            }
            let _ = update.wait();
            let status = svn(&b, &["status"]);
            let conflicted = status.lines().any(|l| l.starts_with('C'));
            assert_eq!(!conflicted, resolved, "svn, exit {code}: {status}");
        }
    }
}

/// With the settings the user guide gives, each version-control tool takes a merge tool's exit
/// code 1 (a draft, or closed without finishing) as unresolved, even when the merged file was
/// written to; 0 resolves it. A stand-in for OxideMerge writes a draft or a finished result and
/// exits as OxideMerge would.
#[cfg(unix)]
#[test]
fn perforce_keeps_a_draft_unresolved_and_takes_a_finished_merge() {
    // P4MERGE, with a server that `p4` runs by itself
    let tools = MergeTools::new();
    for (code, resolved) in [("1", false), ("0", true)] {
        let root = tools.dir.path().join(format!("p4{code}"));
        // p4 passes: base theirs yours merged
        let wrapper = tools.dir.path().join(format!("merge{code}.sh"));
        let tool = &tools.tool;
        script(
            &wrapper,
            &format!("test $# -eq 4 || exit 9\nexec '{tool}' \"$4\" merged {code}\n"),
        );
        let Some(server) = Perforce::new(&root, &wrapper) else {
            return;
        };
        let (ws, ok) = (&server.ws, |args: &[&str]| server.ok(args, ""));
        let write = |text: &str| std::fs::write(ws.join("f.txt"), text).unwrap();
        write("base\n");
        ok(&["add", "f.txt"]);
        ok(&["submit", "-d", "base"]);
        ok(&["edit", "f.txt"]);
        write("theirs\n");
        ok(&["submit", "-d", "theirs"]);
        ok(&["sync", "f.txt#1"]);
        ok(&["edit", "f.txt"]);
        write("ours\n");
        ok(&["sync"]);
        // *m* runs the tool, and an empty answer takes what `p4` then proposes: to accept the
        // result only when the tool exited with 0.
        let (_, told) = server.run(&["resolve"], "m\n\n");
        let (_, left) = server.run(&["resolve", "-n"], "");
        let unresolved = left.contains("f.txt");
        assert_eq!(!unresolved, resolved, "p4, exit {code}: {told}{left}");
        let now = read(ws.join("f.txt"));
        assert_eq!(now == "merged\n", resolved, "p4, exit {code}: {now}");
    }
}

/// A Perforce server of its own that `p4` runs for each command, and a workspace of it.
#[cfg(unix)]
struct Perforce {
    root: std::path::PathBuf,
    ws: std::path::PathBuf,
    merge_tool: std::path::PathBuf,
}

#[cfg(unix)]
impl Perforce {
    /// None where Perforce is not installed.
    fn new(root: &Path, merge_tool: &Path) -> Option<Perforce> {
        let there = |program: &str| Command::new(program).arg("-V").output().is_ok();
        if !["p4", "p4d"].into_iter().all(there) {
            eprintln!("Perforce is not installed; skipped");
            return None;
        }
        std::fs::create_dir_all(root.join("server")).unwrap();
        std::fs::create_dir_all(root.join("ws")).unwrap();
        // As `p4` itself names it, without links.
        let root = root.canonicalize().unwrap();
        let server = Perforce {
            ws: root.join("ws"),
            merge_tool: merge_tool.to_owned(),
            root,
        };
        // What to type at the password prompts of a server that is gone with the test.
        let word = "Only-for-this-test-1\n";
        server.ok(&["passwd"], &word.repeat(2));
        server.ok(&["login"], word);
        let ws = server.ws.display();
        let spec = format!("Client: ws\nOwner: tester\nRoot: {ws}\nView:\n");
        server.ok(&["client", "-i"], &(spec + "\t//depot/... //ws/...\n"));
        Some(server)
    }

    /// How `p4` finds the server and signs in.
    fn settings(&self) -> [(&'static str, String); 5] {
        let at = |name: &str| self.root.join(name).display().to_string();
        let port = format!("rsh:p4d -r {} -L {} -i", at("server"), at("log"));
        [
            ("P4PORT", port),
            ("P4TICKETS", at("tickets")),
            ("P4TRUST", at("trust")),
            ("P4USER", "tester".into()),
            ("P4CLIENT", "ws".into()),
        ]
    }

    /// Whether `p4` did it, and what it said, with `typed` as its input.
    fn run(&self, args: &[&str], typed: &str) -> (bool, String) {
        use std::io::Write;
        let mut run = Command::new("p4")
            .args(args)
            .current_dir(&self.ws)
            .env("PWD", &self.ws)
            .envs(self.settings())
            .envs([("P4CONFIG", ""), ("P4ENVIRO", "/dev/null")])
            .env("P4EDITOR", "/usr/bin/true")
            .env("P4MERGE", &self.merge_tool)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let _ = run.stdin.take().unwrap().write_all(typed.as_bytes());
        let out = run.wait_with_output().unwrap();
        let told = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        (out.status.success(), told.into_owned())
    }

    fn ok(&self, args: &[&str], typed: &str) {
        let (done, told) = self.run(args, typed);
        assert!(done, "p4 {args:?}: {told}");
    }
}

/// Programs that are started for the first time at once all save the settings.
#[test]
fn first_starts_at_the_same_time_all_save_the_settings() {
    for _ in 0..3 {
        let d = tmp();
        files(d.path(), &[("a.txt", "a\n"), ("b.txt", "b\n")]);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let run = oxidemerge(d.path(), &["--cli", "a.txt", "b.txt"]);
                    assert_eq!((run.code, &run.stderr[..]), (1, ""));
                });
            }
        });
    }
}

/// A path of a depot can end as Perforce writes all that is in a folder, and can be in capitals
/// where the server takes them for the same. What cannot be written here counts when it changed,
/// and no report replaces a compared file, by whatever path.
#[cfg(unix)]
#[test]
fn perforce_paths_mean_what_they_mean_to_the_server() {
    let d = tmp();
    let d = d.path();
    let Some(server) = Perforce::new(&d.join("p4"), Path::new("/usr/bin/false")) else {
        return;
    };
    let ws = &server.ws;
    let (keep, odd) = ("proj/keep.txt", "proj/a:b.txt");
    files(ws, &[(keep, "one\n"), (odd, "one\n")]);
    server.ok(&["add", keep, odd], "");
    server.ok(&["submit", "-d", "1"], "");
    server.ok(&["edit", keep], "");
    files(ws, &[(keep, "two\n")]);
    server.ok(&["submit", "-d", "2"], "");
    server.ok(&["edit", odd], "");
    files(ws, &[(odd, "two\n")]);
    server.ok(&["submit", "-d", "3"], "");
    // Another revision of the same content.
    server.ok(&["edit", odd], "");
    server.ok(&["submit", "-f", "submitunchanged", "-d", "4"], "");
    // A link that holds the same text.
    server.ok(&["edit", "-t", "symlink", odd], "");
    std::fs::remove_file(ws.join(odd)).unwrap();
    std::os::unix::fs::symlink("two\n", ws.join(odd)).unwrap();
    server.ok(&["submit", "-d", "5"], "");

    let settings = server.settings();
    let mut env: Vec<_> = settings.iter().map(|(k, v)| (*k, &v[..])).collect();
    env.extend([("P4CONFIG", ""), ("P4ENVIRO", "/dev/null")]);
    let run = |path: &str, sides: [&str; 2], more: &[&str]| {
        let args = ["--cli", "--lang", "en", "-r", "--vcs", "p4", path];
        let sides = ["--rev-left", sides[0], "--rev-right", sides[1]];
        oxidemerge_with_env(ws, &[&args[..], &sides, more].concat(), &env)
    };
    let lead = d.join("lead.txt");
    std::os::unix::fs::symlink(ws.join(keep), &lead).unwrap();
    let mut paths = vec!["//depot/proj", "//depot/proj/...", "//depot/proj/"];
    paths.extend(["proj", "proj/..."]);
    let (_, about) = server.run(&["-ztag", "info"], "");
    if about.contains("caseHandling insensitive") {
        paths.extend(["//depot/PROJ", "//Depot/Proj/..."]);
    }
    let test = |path: &str| {
        let changed = run(path, ["1", "2"], &[]);
        let told = format!("{path}: {}{}", changed.stdout, changed.stderr);
        assert_eq!(changed.code, 1, "{told}");
        assert!(changed.stdout.contains("keep.txt"), "{told}");
        assert!(!changed.stderr.contains("not the same on both"), "{told}");
        for revs in [["2", "3"], ["4", "5"]] {
            let odd = run(path, revs, &[]);
            assert_eq!(odd.code, 1, "{path}: {}", odd.stderr);
            let note = "not the same on both sides: a:b.txt";
            assert!(odd.stderr.contains(note), "{path}: {}", odd.stderr);
        }
        let same = run(path, ["3", "4"], &[]);
        assert_eq!(same.code, 0, "{path}: {}{}", same.stdout, same.stderr);
        for out in [ws.join(keep), lead.clone()] {
            let out = out.display().to_string();
            let refused = run(path, ["1", "2"], &["--report", &out]);
            assert_eq!(refused.code, 2, "{path} {out}: {}", refused.stderr);
            assert!(refused.stderr.contains("cannot replace"), "{path} {out}");
        }
        // A file is not a folder of its own.
        let file = format!("{}/keep.txt", path.trim_end_matches(['.', '/']));
        assert_eq!(run(&file, ["1", "2"], &[]).code, 1, "{file}");
    };
    std::thread::scope(|s| {
        for path in &paths {
            s.spawn(|| test(path));
        }
    });
    assert_eq!(read(ws.join(keep)), "two\n");
    for path in ["//...", "//depot/.../keep.txt", "//"] {
        assert_eq!(run(path, ["1", "2"], &[]).code, 2, "{path}");
    }
}

/// The settings of a workspace are in a file in it, that `p4` looks for from the folder it is
/// run in: the one compared, wherever OxideMerge was started.
#[cfg(unix)]
#[test]
fn a_perforce_workspace_is_found_by_its_settings_file() {
    let d = tmp();
    let d = d.path();
    let Some(server) = Perforce::new(&d.join("p4"), Path::new("/usr/bin/false")) else {
        return;
    };
    files(
        &server.ws,
        &[("proj/a.txt", "one\n"), ("proj/same.txt", "same\n")],
    );
    server.ok(&["add", "proj/a.txt", "proj/same.txt"], "");
    server.ok(&["submit", "-d", "first"], "");
    server.ok(&["edit", "proj/a.txt"], "");
    files(&server.ws, &[("proj/a.txt", "two\n")]);
    server.ok(&["submit", "-d", "second"], "");
    let settings = server
        .settings()
        .map(|(name, value)| format!("{name}={value}\n"));
    files(&server.ws, &[(".p4settings", &settings.concat())]);

    let env = [("P4CONFIG", ".p4settings"), ("P4ENVIRO", "/dev/null")];
    let run = |path: &str, more: &[&str]| {
        let sides = ["--cli", "--lang", "en", "--vcs", "p4", "--rev-left", "1"];
        let args = [&sides[..], &["--rev-right", "2", path], more].concat();
        oxidemerge_with_env(d, &args, &env)
    };
    for path in ["p4/ws/proj", "p4/ws/proj/a.txt"] {
        let run = run(path, &["--patch", "out.patch"]);
        assert_eq!(run.code, 1, "{path}: {}{}", run.stdout, run.stderr);
        let patch = read(d.join("out.patch"));
        assert!(patch.contains("\n-one\n+two\n"), "{path}: {patch}");
    }
    assert_eq!(run("p4/ws/proj/same.txt", &[]).code, 0);
}

/// The samples compare as `samples/README.md` says, for the results that the command line can
/// give: each sentence below stands there, and its result is checked with the files themselves.
/// Change the sentence, the sample and the result here together. Tests of the window check the
/// table, rules and folder samples (`src/ui/guide_workflow_tests.rs`).
#[test]
fn samples_compare_as_their_readme_says() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let page = read(samples.join("README.md"))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let d = tmp();
    // The exit code, and the lines removed and added.
    let compare = |file: &str, options: &[&str]| {
        let sides = ["left", "right"].map(|s| samples.join(s).join(file).display().to_string());
        let mut args = vec!["--cli", &sides[0], &sides[1]];
        args.extend(options);
        let run = oxidemerge(d.path(), &args);
        assert!(run.code < 2, "{file}: {}", run.stderr);
        let lines = |mark: char, header: &str| -> Vec<String> {
            run.stdout
                .lines()
                .filter(|l| l.starts_with(mark) && !l.starts_with(header))
                .map(|l| l[1..].trim().to_string())
                .collect()
        };
        (run.code, lines('-', "--- "), lines('+', "+++ "))
    };
    let says = |sentence: &str| {
        assert!(
            page.contains(sentence),
            "samples/README.md no longer says: {sentence}"
        );
    };
    let differ =
        |file: &str| assert_eq!(compare(file, &[]).0, 1, "{file} is the same on both sides");
    let equal = |file: &str, options: &[&str]| {
        let (code, removed, added) = compare(file, options);
        assert_eq!(code, 0, "{file} {options:?}: {removed:?} {added:?}");
    };

    says("With **Ignore comment changes** and **Whitespace: Ignore all** the files compare equal.");
    differ("src/queue.c");
    equal("src/queue.c", &["--ignore-comments", "--ignore-ws", "all"]);

    says("With **Format JSON and XML before comparing** (`--prettify`) only the two changed values remain.");
    let (_, removed, added) = compare("config/app.json", &["--prettify"]);
    assert_eq!(removed, [r#""export": false,"#, r#""timeout_s": 30"#]);
    assert_eq!(added, [r#""export": true,"#, r#""timeout_s": 45"#]);

    says("The same for XML: formatted, only the added `<column>` remains.");
    let (_, removed, added) = compare("config/layout.xml", &["--prettify"]);
    assert_eq!(
        (removed.len(), added.len()),
        (0, 1),
        "{removed:?} {added:?}"
    );
    assert!(added[0].starts_with("<column "), "{added:?}");

    says("2,000 lines with a few scattered changes");
    assert_eq!(
        read(samples.join("left/logs/large.log")).lines().count(),
        2000
    );
    let (_, removed, added) = compare("logs/large.log", &[]);
    assert!(
        (3..=20).contains(&removed.len().max(added.len())),
        "{removed:?} {added:?}"
    );

    says("equal with **Ignore case**, **Ignore numbers** and **Ignore blank lines**");
    differ("text/case-and-numbers.txt");
    equal(
        "text/case-and-numbers.txt",
        &["--ignore-case", "--ignore-numbers", "--ignore-blank"],
    );

    says("The same text with Windows (CRLF) and Unix (LF) line endings. It compares equal by default");
    says("The same text in ISO-8859-1 and in UTF-8 with a byte order mark. It compares equal by default");
    for file in ["text/line-endings.txt", "text/encoding.txt"] {
        let [a, b] = ["left", "right"].map(|s| std::fs::read(samples.join(s).join(file)).unwrap());
        assert_ne!(a, b, "{file} has the same bytes on both sides");
        equal(file, &[]);
    }

    says("`left_conflict.txt` and `right_conflict.txt` change the same line of `base.txt` in two ways");
    let three = ["left_conflict.txt", "base.txt", "right_conflict.txt"]
        .map(|f| samples.join("three").join(f).display().to_string());
    let run = oxidemerge(d.path(), &["--cli", &three[0], &three[1], &three[2]]);
    assert_eq!(
        (run.code, run.stdout.lines().count()),
        (1, 1),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("4-4"), "{}", run.stdout);
}

/// The samples in the `formats` and `programs` folders of each side compare as
/// `samples/README.md` says: whatever the format, the change is the same.
#[test]
fn samples_of_each_format_show_the_same_change() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let page = read(samples.join("README.md"))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let says = |sentence: &str| {
        assert!(
            page.contains(sentence),
            "samples/README.md no longer says: {sentence}"
        );
    };
    let d = tmp();
    let d = d.path();
    let sides = |folder: &str, name: &str| {
        ["left", "right"].map(|s| {
            let path = samples.join(s).join(folder).join(name);
            path.display().to_string()
        })
    };
    let settings = |threshold: u8| {
        let text = format!(r#"{{"language": "en", "image_threshold": {threshold}}}"#);
        files(d, &[(".config/config.json", &text)]);
    };
    let compare = |name: &str, env: &[(&str, &str)]| {
        let [a, b] = sides("formats", name);
        oxidemerge_with_env(d, &["--cli", &a, &b], env)
    };

    says("Two records changed and one is new.");
    settings(0);
    let run = compare("events.jsonl", &[]);
    let marked = |mark: &str| {
        let lines = run.stdout.lines();
        lines
            .filter(|l| l.starts_with(&format!("{mark}{{")))
            .count()
    };
    assert_eq!((run.code, marked("-"), marked("+")), (1, 2, 3));

    says("so each has two changed regions");
    let picture = |kind: &str| {
        let run = compare(&format!("gauge.{kind}"), &[]);
        assert_eq!(run.code, 1, "{kind}: {}", run.stderr);
        let first = run.stdout.lines().next().unwrap().to_string();
        assert!(first.ends_with(", 2 regions"), "{kind}: {first}");
        first
    };
    let kinds = ["gif", "bmp", "tif", "webp", "tga", "pgm"];
    let pictures = kinds.map(picture);
    assert!(pictures.iter().all(|p| *p == pictures[0]), "{pictures:?}");
    picture("ico");
    assert_ne!(picture("jpg"), pictures[0]);
    says("with a **Color distance threshold** of 32");
    settings(32);
    assert_eq!(picture("jpg"), pictures[0]);

    says("two files changed and one is new");
    says("The password is `sample`.");
    let password = [("OXIDEMERGE_ARCHIVE_PASSWORD", "sample")];
    for kind in [
        "bundle.tar.gz",
        "bundle.tar",
        "bundle.tar.bz2",
        "bundle.tar.xz",
        "bundle.tar.zst",
        "bundle.7z",
        "locked.zip",
    ] {
        let run = compare(kind, &password);
        assert_eq!(run.code, 1, "{kind}: {}", run.stderr);
        let row = |file: &str| run.stdout.lines().find(|l| l.starts_with(file));
        for (file, result) in [
            ("changes.md", "different"),
            ("version.txt", "different"),
            ("upgrade.md", "Right only"),
        ] {
            let found = row(file).unwrap_or_else(|| panic!("{kind}: {}", run.stdout));
            assert!(found.contains(result), "{kind}: {found}");
        }
        assert_eq!(row("install.md"), None, "{kind}");
    }
    let locked = compare("locked.zip", &[]);
    assert_eq!(locked.code, 2, "{}", locked.stdout);

    says("in each pair the function `to_kpa` and the text `kpa_end` are new");
    for (name, format, mark, code) in [
        ("units.exe", "pe", "", ".text"),
        ("units.obj", "coff", "", ".text"),
        ("units", "mach_o", "_", "__TEXT,__text"),
    ] {
        let [a, b] = sides("programs", name);
        let run = oxidemerge(d, &["--firmware", &a, &b]);
        assert_eq!(run.code, 1, "{name}: {}", run.stderr);
        let report: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
        assert_eq!(report["sides"][0]["format"], format);
        let mut added = Vec::new();
        for symbol in report["program"]["symbols"].as_array().unwrap() {
            match symbol["status"].as_str().unwrap() {
                "added" => added.push(symbol["name"].as_str().unwrap().to_string()),
                other => assert_eq!(other, "moved", "{name}: {symbol}"),
            }
            if symbol["name"].as_str().unwrap().ends_with("to_kpa") {
                assert_eq!(symbol["after"]["section"], code, "{name}");
            }
        }
        added.sort();
        assert_eq!(added, ["kpa_end", "to_kpa"].map(|s| format!("{mark}{s}")));
    }
}

/// Runs `--firmware` on two files of the samples, `left/board.elf` for the one in
/// `samples/left/firmware`, and gives the exit code and the report.
fn firmware(args: &[&str]) -> (i32, serde_json::Value) {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let d = tmp();
    let args: Vec<String> = ["--firmware"]
        .iter()
        .chain(args)
        .map(|a| match a.split_once('/') {
            Some((side @ ("left" | "right"), name)) => {
                let path = samples.join(side).join("firmware").join(name);
                path.display().to_string()
            }
            _ => (*a).to_string(),
        })
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let run = oxidemerge(d.path(), &args);
    let report = serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}{}", run.stdout, run.stderr));
    (run.code, report)
}

/// One firmware as an ELF, HEX, S-record and raw file is the same memory, and two versions of it
/// differ by what the toolchain's own `size` and `nm` say of them.
#[test]
fn firmware_files_are_compared_by_address_section_and_symbol() {
    for (a, b) in [
        ("left/board.hex", "left/board.srec"),
        ("left/board.elf", "left/board.hex"),
        ("right/board.srec", "right/board.elf"),
    ] {
        let (code, report) = firmware(&[a, b]);
        assert_eq!(
            (code, &report["outcome"]),
            (0, &"identical".into()),
            "{a} {b}"
        );
        assert_eq!(report["version"], 1);
    }
    let regions = [
        "--region",
        "FLASH:0x08000000:64K",
        "--region",
        "RAM:0x20000000:16K",
    ];
    // `size -A`: .text 336 and 396, .rodata 20, .data 8, .bss 72 and 136.
    let used = |report: &serde_json::Value| {
        report["program"]["usage"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| {
                (
                    u["used"][0].as_u64().unwrap(),
                    u["used"][1].as_u64().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    let (code, elf) = firmware(&[&regions[..], &["left/board.elf", "right/board.elf"]].concat());
    assert_eq!((code, used(&elf)), (1, vec![(364, 424), (80, 144)]));
    let symbol = |name: &str| {
        let all = elf["program"]["symbols"].as_array().unwrap();
        all.iter().find(|s| s["name"] == name).unwrap().clone()
    };
    assert_eq!(symbol("sensor_peak")["status"], "added");
    assert_eq!(symbol("samples")["size_delta"], 64);
    assert_eq!(symbol("main")["size_delta"], 24);
    assert_eq!(symbol("sensor_mean")["status"], "moved");

    // The linker's map says the same, with the memory regions of its own linker script.
    let (code, map) = firmware(&["left/board.map", "right/board.map"]);
    assert_eq!((code, used(&map)), (1, vec![(364, 424), (80, 144)]));
    let objects = map["program"]["objects"].as_array().unwrap();
    assert!(objects
        .iter()
        .any(|o| o["object"] == "sensor.o" && o["size_delta"] == 64));

    // The map of another linker has no memory regions, so they are given.
    let maps = ["left/board-lld.map", "right/board-lld.map"];
    let (code, map) = firmware(&[&regions[..], &maps].concat());
    assert_eq!((code, used(&map)), (1, vec![(344, 392), (80, 144)]));
}

#[test]
fn firmware_comparison_fails_safely_and_writes_only_its_report() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[
            ("a.hex", ":0100000001FE\n:00000001FF\n"),
            ("cut.hex", ":0100000001FE\n"),
            ("bad.hex", ":0100000001FF\n:00000001FF\n"),
            ("raw.bin", "\u{1}"),
        ],
    );
    let run = |args: &[&str]| oxidemerge(d, &[&["--firmware"], args].concat());
    // A file cut short and one with a wrong checksum are never the same as anything.
    let cut = run(&["a.hex", "cut.hex"]);
    assert_eq!(cut.code, 2);
    assert!(cut.stdout.contains("\"incomplete\""), "{}", cut.stdout);
    let bad = run(&["a.hex", "bad.hex"]);
    assert_eq!((bad.code, bad.stdout.as_str()), (2, ""));
    assert!(
        bad.stderr.contains("line 1") && bad.stderr.contains("checksum"),
        "{}",
        bad.stderr
    );
    // A raw image has the address that is given, and none that is guessed.
    let raw = run(&["a.hex", "raw.bin"]);
    assert_eq!(raw.code, 2);
    assert!(raw.stderr.contains("--address-right"), "{}", raw.stderr);
    assert_eq!(run(&["--address-right", "0", "a.hex", "raw.bin"]).code, 0);
    assert_eq!(
        run(&["--address-right", "0x10", "a.hex", "raw.bin"]).code,
        1
    );
    assert_eq!(run(&["--erased", "256", "a.hex", "a.hex"]).code, 2);
    assert_eq!(run(&["a.hex", "a.hex", "a.hex"]).code, 2);
    assert_eq!(
        oxidemerge(d, &["--erased", "0xff", "a.hex", "a.hex"]).code,
        2
    );
    // The report never takes the place of an input.
    assert_eq!(
        run(&[
            "a.hex",
            "raw.bin",
            "--address-right",
            "0",
            "--report",
            "a.hex"
        ])
        .code,
        2
    );
    assert_eq!(read(d.join("a.hex")), ":0100000001FE\n:00000001FF\n");
    for name in ["r.json", "r.html"] {
        let r = run(&["a.hex", "a.hex", "--report", name]);
        assert_eq!((r.code, r.stdout.as_str()), (0, ""), "{}", r.stderr);
        assert!(read(d.join(name)).contains("a.hex"));
    }
}

/// The script for continuous integration in both user guides, run as they say, with
/// `oxidemerge` on `PATH` the program built for these tests: `0` for identical folders, `1` with
/// the report written for different ones, and `2` when a folder is missing. On Windows, the one
/// for PowerShell, in the PowerShell 5.1 every Windows has. A debug build has a console there, so
/// this does not see a missing pipe: PowerShell waits for such a program anyway.
#[test]
fn the_user_guides_ci_script_tells_identical_different_and_failed_apart() {
    let (open, first, name) = if cfg!(windows) {
        ("[source,powershell]\n----\n", "param(", "ci.ps1")
    } else {
        ("[source,sh]\n----\n", "#!/bin/sh\n", "ci.sh")
    };
    for guide in ["docs/user-guide.adoc", "docs/user-guide.zh-TW.adoc"] {
        let text = read(Path::new(env!("CARGO_MANIFEST_DIR")).join(guide)).replace("\r\n", "\n");
        let start = text
            .find(&format!("{open}{first}"))
            .unwrap_or_else(|| panic!("{guide} has no script that starts with {first}"))
            + open.len();
        let end = text[start..].find("\n----\n").unwrap() + 1;
        let script = &text[start..start + end];
        let d = tmp();
        let d = d.path();
        let bin = Path::new(env!("CARGO_BIN_EXE_oxidemerge"))
            .parent()
            .unwrap();
        // The byte order mark is for PowerShell 5.1, as the guides say.
        let mark = if cfg!(windows) { "\u{feff}" } else { "" };
        std::fs::write(d.join(name), format!("{mark}{script}")).unwrap();
        files(
            d,
            &[
                ("expected/a.txt", "one\n"),
                ("same/a.txt", "one\n"),
                ("changed/a.txt", "two\n"),
            ],
        );
        let old = std::env::var_os("PATH").unwrap_or_default();
        let path = [bin.to_path_buf()]
            .into_iter()
            .chain(std::env::split_paths(&old));
        let path = std::env::join_paths(path).unwrap();
        let run = |folder: &str| {
            let _ = std::fs::remove_file(d.join("diff.html"));
            let (shell, options): (_, &[&str]) = if cfg!(windows) {
                (
                    "powershell.exe",
                    &["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"],
                )
            } else {
                ("/bin/sh", &[])
            };
            let out = Command::new(shell)
                .args(options)
                .args([name, folder])
                .current_dir(d)
                .env("PATH", &path)
                .env_remove("OXIDEMERGE_CONFIG_DIR")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr);
            (out.status.code(), said)
        };
        let (code, said) = run("same");
        assert_eq!(code, Some(0), "{guide}: {said}");
        let (code, said) = run("changed");
        assert_eq!(code, Some(1), "{guide}: {said}");
        assert!(
            read(d.join("diff.html")).contains("a.txt"),
            "{guide}: the report"
        );
        let (code, said) = run("missing");
        assert_eq!(code, Some(2), "{guide}: {said}");
    }
}

/// The samples of `samples/measurements` compare as `samples/README.md` says.
#[test]
fn tables_and_workbooks_compare_with_a_profile_from_the_command_line() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/measurements");
    let page = read(samples.join("../README.md"));
    assert!(page.contains("Two stations agree") && page.contains("`D3`"));
    let dir = tmp();
    let d = dir.path();
    for file in std::fs::read_dir(&samples).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), d.join(file.file_name())).unwrap();
    }
    let json = |run: &Run| -> serde_json::Value {
        serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("{e}: {}", run.stderr))
    };
    let rules = ["--table", "--table-profile", "readings.profile.json"];
    let run = oxidemerge(d, &[&rules[..], &["left.csv", "right.csv"]].concat());
    assert_eq!(run.code, 1, "{}", run.stderr);
    let report = json(&run);
    let values = &report["sheets"][0]["values"];
    let counts = ["identical", "modified", "added", "removed", "ambiguous"];
    assert_eq!(counts.map(|c| values[c].as_u64().unwrap()), [2, 3, 1, 1, 0]);
    let column = |name: &str| {
        let columns = values["columns"].as_array().unwrap();
        columns.iter().find(|c| c["name"] == name).unwrap().clone()
    };
    // Station A6 is exactly 0.1 warmer, which its rule allows.
    let temp = column("temp");
    assert_eq!(
        (&temp["within"], &temp["outside"], &temp["missing"]),
        (&2.into(), &1.into(), &1.into())
    );
    assert_eq!(temp["absolute"]["median"], "0.07");
    assert_eq!(column("width_mm")["absolute"]["max"], "0.6");
    assert!(!values["columns"].to_string().contains("operator"));

    // By key alone the headers have nothing in common but in the same file.
    let keyed = oxidemerge(d, &["--table", "--key", "station", "left.csv", "left.csv"]);
    assert_eq!(keyed.code, 0, "{}", keyed.stderr);
    let missing = oxidemerge(d, &["--table", "--key", "station", "left.csv", "right.csv"]);
    assert_eq!(missing.code, 2);
    assert!(
        missing.stdout.contains("no key column"),
        "{}",
        missing.stdout
    );

    let page = [
        "--table",
        "--table-profile",
        "lab.profile.json",
        "--report",
        "lab.html",
    ];
    let run = oxidemerge(
        d,
        &[&page[..], &["lab-left.xlsx", "lab-right.xlsx"]].concat(),
    );
    assert_eq!(run.code, 1, "{}", run.stderr);
    let html = read(d.join("lab.html"));
    for part in [
        "AVERAGE(B4:C4)",
        "A4:B4",
        "0.00%",
        "no stored result",
        "only on the left",
    ] {
        assert!(html.contains(part), "{part}");
    }
    // A report never takes the place of what it was made from.
    let over = [
        "--table",
        "--table-profile",
        "lab.profile.json",
        "--report",
        "lab.profile.json",
    ];
    let run = oxidemerge(
        d,
        &[&over[..], &["lab-left.xlsx", "lab-right.xlsx"]].concat(),
    );
    assert_eq!(run.code, 2, "{}", run.stdout);
    assert!(read(d.join("lab.profile.json")).contains("\"Limits\""));
    let alone = oxidemerge(d, &["--key", "a", "left.csv", "right.csv"]);
    assert_eq!(alone.code, 2);
}

const POLICY_FILES: [(&str, &str); 9] = [
    ("old/src/a.c", "int a;\n"),
    ("new/src/a.c", "int a = 1;\n"),
    (
        "old/limits.json",
        "{\n  \"speed\": 100,\n  \"db_password\": 1\n}\n",
    ),
    (
        "new/limits.json",
        "{\n  \"speed\": 150,\n  \"db_password\": 9\n}\n",
    ),
    ("old/設定 `x`!y.json", "{\"speed\": 1}\n"),
    ("new/設定 `x`!y.json", "{\"speed\": 90}\n"),
    ("old/broken.json", "{}\n"),
    ("new/broken.json", "{\n"),
    ("new/notes.txt", "new\n"),
];

/// Writes [`POLICY_FILES`] below `dir`.
fn policy_files(dir: &Path) {
    files(dir, &POLICY_FILES);
}

/// Policies with every outcome: a name, the checks, and the exit code.
const POLICIES: [(&str, &str, i32); 4] = [
    (
        "pass",
        r#"[{"check": "no_conflicts"}, {"check": "max_changed_files", "max": 5}]"#,
        0,
    ),
    (
        "warn",
        r#"[{"check": "no_conflicts"},
            {"check": "max_changed_files", "max": 1, "level": "warn", "name": "Small steps"}]"#,
        0,
    ),
    (
        "fail",
        r#"[{"check": "no_deletions", "paths": ["src/**"]},
            {"check": "field_limits", "paths": ["*.json"], "except": ["broken.json"],
             "fields": [{"path": "$.speed", "max": 120, "max_change_percent": 60},
                        {"path": "$.db_password", "max": 5}]}]"#,
        1,
    ),
    (
        "not-evaluated",
        r#"[{"check": "complete"},
            {"check": "field_limits", "paths": ["*.json", "gone/*.json"],
             "fields": [{"path": "$.speed", "max": 1000}]},
            {"check": "reviewed"}, {"check": "merge_verified", "level": "warn"}]"#,
        1,
    ),
];

/// The reports for each outcome of a policy match those under `tests/fixtures/reports`, on every
/// system and with any settings. `OXIDEMERGE_UPDATE_REPORTS=1` saves new ones.
#[test]
fn policy_reports_match_the_saved_reference_reports() {
    let d = tmp();
    let d = d.path();
    policy_files(d);
    let saved = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reports");
    let update = std::env::var_os("OXIDEMERGE_UPDATE_REPORTS").is_some();
    let version = concat!("OxideMerge ", env!("CARGO_PKG_VERSION"));
    let mut differing = Vec::new();
    for (name, checks, code) in POLICIES {
        let policy = format!("{{\"version\": 1, \"name\": \"{name}\", \"checks\": {checks}}}\n");
        files(d, &[("policy.json", &policy)]);
        for ext in ["json", "md", "xml", "html"] {
            let report = format!("policy-{name}.{ext}");
            let mut args = vec!["--check-policy", "policy.json", "old", "new"];
            args.extend(["--report", &report]);
            // Settings that change what other comparisons say are not looked at.
            let settings = r#"{"diff":{"ignore_case":true,"ignore_numbers":true},"filter":"*.c"}"#;
            files(d, &[(".config/config.json", settings)]);
            let run = oxidemerge(d, &args);
            assert_eq!(run.code, code, "{report}: {}{}", run.stdout, run.stderr);
            let text = read(d.join(&report));
            std::fs::remove_dir_all(d.join(".config")).unwrap();
            let again = oxidemerge(d, &args);
            assert_eq!(run.stdout, again.stdout, "{report}");
            assert_eq!(text, read(d.join(&report)), "{report}");
            if ext == "json" {
                assert_eq!(run.stdout.trim_end(), text.trim_end());
            }
            assert!(!text.contains(&d.display().to_string()), "{report}");
            let text = text.replace(version, "OxideMerge VERSION");
            if update {
                std::fs::write(saved.join(&report), &text).unwrap();
            } else if text != read(saved.join(&report)) {
                differing.push(report);
            }
        }
    }
    assert!(
        differing.is_empty(),
        "{differing:?} differ from tests/fixtures/reports; after an intended change, rerun with \
         OXIDEMERGE_UPDATE_REPORTS=1 and review the diff"
    );
}

/// How a shell takes an argument whole, whatever is in it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Quotes {
    Posix,
    #[cfg_attr(not(windows), allow(dead_code))]
    Cmd,
    PowerShell,
}

/// A shell that is installed here: its program, how it is asked to run a line, and its quotes.
struct Shell {
    program: std::path::PathBuf,
    options: &'static [&'static str],
    quotes: Quotes,
}

impl Shell {
    fn found() -> Vec<Shell> {
        let posix = |program: &Path| Shell {
            program: program.to_path_buf(),
            options: &["-c"],
            quotes: Quotes::Posix,
        };
        let power_shell = |program: &str| Shell {
            program: program.into(),
            options: &["-NoProfile", "-NonInteractive", "-Command"],
            quotes: Quotes::PowerShell,
        };
        let mut shells = vec![power_shell("pwsh")];
        if cfg!(windows) {
            shells.push(power_shell("powershell"));
            shells.push(Shell {
                program: "cmd".into(),
                options: &["/D", "/V:OFF", "/S", "/C"],
                quotes: Quotes::Cmd,
            });
            shells.extend(git_bash().as_deref().map(posix));
        } else {
            shells.extend(["sh", "bash", "zsh", "dash"].map(|name| posix(Path::new(name))));
        }
        shells.retain(|shell| {
            let mut run = Command::new(&shell.program);
            let run = run.args(shell.options).arg("exit 0");
            run.output().is_ok_and(|out| out.status.success())
        });
        shells
    }

    fn quoted(&self, arg: &str) -> String {
        match self.quotes {
            Quotes::Posix => format!("'{}'", arg.replace('\'', r"'\''")),
            Quotes::Cmd => format!("\"{arg}\""),
            Quotes::PowerShell => format!("'{}'", arg.replace('\'', "''")),
        }
    }

    /// Runs OxideMerge in `dir` with `args`, which the shell reads as they would be typed.
    fn run(&self, dir: &Path, args: &[&str]) -> Run {
        let words: Vec<String> = std::iter::once(env!("CARGO_BIN_EXE_oxidemerge"))
            .chain(args.iter().copied())
            .map(|word| self.quoted(word))
            .collect();
        let mut line = words.join(" ");
        if self.quotes == Quotes::PowerShell {
            line = format!("& {line} | Out-Host; exit $LASTEXITCODE");
        }
        let mut run = Command::new(&self.program);
        run.args(self.options);
        #[cfg(windows)]
        if self.quotes == Quotes::Cmd {
            use std::os::windows::process::CommandExt;
            // `cmd` takes the line as it is, without the outer quotes.
            run.raw_arg(format!("\"{line}\""));
            line.clear();
        }
        if !line.is_empty() {
            run.arg(line);
        }
        let out = run
            .current_dir(dir)
            .env("OXIDEMERGE_CONFIG_DIR", dir.join(".config"))
            .output()
            .unwrap();
        Run {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

/// The Bash that Git for Windows brings. A `bash` in the `PATH` can be the one of WSL.
fn git_bash() -> Option<std::path::PathBuf> {
    let out = Command::new("git").arg("--exec-path").output().ok()?;
    let at = String::from_utf8(out.stdout).ok()?;
    let mut above = Path::new(at.trim()).ancestors();
    above.find_map(|dir| Some(dir.join("bin/bash.exe")).filter(|bash| bash.is_file()))
}

/// Paths and revisions arrive as they were typed, in quotes, in each shell that is installed: on
/// Windows PowerShell, `cmd` and Git Bash.
#[test]
fn odd_names_arrive_whole_from_every_shell() {
    let d = tmp();
    let d = &std::fs::canonicalize(d.path()).unwrap();
    let d = &std::path::PathBuf::from(d.to_str().unwrap().trim_start_matches(r"\\?\"));
    let (old, new) = (
        "old & (1) %x% !y! ^z $HOME ~/'q' `w`;#,=[a] é",
        "new @(1) %PATHX% {b} $(c) 100% 設定 +1",
    );
    let repo = d.join("a repo's & co");
    let (old, new) = (old.replace('/', "-"), new.to_owned());
    let (left, right) = (format!("{old}.txt"), format!("sub dir/{new}.txt"));
    files(
        &repo,
        &[(&left, "one\n"), (&right, "two\n"), ("-l a.txt", "one\n")],
    );
    let branch = "b&c%d$e'f!g`h,i;j(k)=l+m";
    let git = git_in(&repo, &["init", "-q"]).is_some();
    if git {
        let ok = |args: &[&str]| assert_eq!(git_in(&repo, args), Some(true), "{args:?}");
        files(&repo, &[("t.txt", "one\n")]);
        ok(&["add", "-A"]);
        ok(&["commit", "-q", "-m", "1"]);
        ok(&["branch", branch]);
        ok(&["tag", "-a", "-m", "v", "v1"]);
        files(&repo, &[("t.txt", "two\n")]);
        ok(&["commit", "-q", "-a", "-m", "2"]);
    }
    let shells = Shell::found();
    assert!(!shells.is_empty());
    let try_one = |n: usize, shell: &Shell| {
        let name = shell.program.display();
        let check = |args: &[&str], code: i32| {
            let run = shell.run(&repo, args);
            let told = format!("{name} {args:?}: {}{}", run.stdout, run.stderr);
            assert_eq!(run.code, code, "{told}");
        };
        check(&["--cli", &left, &right], 1);
        check(&["--cli", &left, "./-l a.txt"], 0);
        check(&["--cli", "--", &left, "-l a.txt"], 0);
        // A report with such a name, and paths from the root.
        let report = format!("{n} {old}.html");
        let full = |name: &str| repo.join(name).display().to_string();
        let (from, to) = (full(&left), full(&right));
        check(&["--cli", "--report", &full(&report), &from, &to], 1);
        let text = read(repo.join(&report));
        let text = text.replace("&#39;", "'").replace("&amp;", "&");
        assert!(text.contains(&old) && text.contains(&new), "{name}");
        std::fs::remove_file(repo.join(&report)).unwrap();
        // Git Bash makes a path of Windows from one of its own.
        if cfg!(windows) && shell.quotes == Quotes::Posix {
            let own = |path: &str| {
                let (drive, rest) = path.split_once(':').unwrap();
                format!("/{}{}", drive.to_lowercase(), rest.replace('\\', "/"))
            };
            check(&["--cli", &own(&from), &own(&to)], 1);
        }
        if git {
            for (rev, code) in [
                (branch, 1),
                ("HEAD^", 1),
                ("HEAD~1", 1),
                ("v1^{}", 1),
                ("v1^{commit}", 1),
                ("HEAD^0", 0),
                ("@{0}", 0),
            ] {
                let sides = ["--rev-left", rev, "--rev-right", "HEAD"];
                check(&[&["--cli"], &sides[..], &["t.txt"]].concat(), code);
            }
        }
    };
    std::thread::scope(|s| {
        let try_one = &try_one;
        for (n, shell) in shells.iter().enumerate() {
            s.spawn(move || try_one(n, shell));
        }
    });
    println!("{} shells", shells.len());
}

/// However a path is spelled on Windows it is compared, and what it names is not replaced: with
/// other capitals, slashes, without a drive or a folder, in its extended form, as the stream that a
/// file's contents are, by its short name, through a link or junction, and on a network share.
/// `OXIDEMERGE_TEST_SHARE` names a folder on a share that can be written to.
#[cfg(windows)]
#[test]
fn every_spelling_of_a_windows_path_is_compared_and_kept() {
    let mut bases = vec![tmp()];
    match std::env::var_os("OXIDEMERGE_TEST_SHARE") {
        Some(share) => bases.push(tempfile::tempdir_in(share).unwrap()),
        None => println!("OXIDEMERGE_TEST_SHARE is not set: no network share was used"),
    }
    for base in &bases {
        let extended = std::fs::canonicalize(base.path()).unwrap();
        let extended = extended.to_str().unwrap().to_owned();
        let on_share = extended.starts_with(r"\\?\UNC\");
        let d = match extended.strip_prefix(r"\\?\UNC\") {
            Some(rest) => format!(r"\\{rest}"),
            None => extended.strip_prefix(r"\\?\").unwrap().to_owned(),
        };
        let folder = Path::new(&d);
        files(
            folder,
            &[
                ("Left Folder/A long name.txt", "one\n"),
                ("Right Folder/A long name.txt", "two\n"),
            ],
        );
        let rest = r"Left Folder\A long name.txt";
        let full = format!(r"{d}\{rest}");
        let mut spellings = vec![
            rest.to_owned(),
            full.clone(),
            full.to_lowercase(),
            full.to_uppercase(),
            full.replace('\\', "/"),
            format!(r"{extended}\{rest}"),
            format!(r"{d}\Right Folder\..\.\{rest}"),
            format!("{full}."),
            format!("{full} "),
            format!("{full}::$DATA"),
        ];
        if !on_share {
            spellings.push(d.split_once(':').unwrap().1.to_owned() + r"\" + rest);
            spellings.push(format!("{}:{rest}", &d[..1]));
            // The share of the drive, which only an administrator may use.
            let share = format!(r"\\localhost\{}${}", &d[..1], &full[2..]);
            if Path::new(&share).is_file() {
                spellings.push(share.clone());
                spellings.push(share.replacen(r"\\", r"\\?\UNC\", 1));
            } else {
                println!("{share} cannot be opened: left out");
            }
        }
        spellings.extend(short_name(&full).filter(|short| *short != full));
        let make = |options: &[&str], link: &str, to: &str| {
            let mut run = Command::new("cmd");
            run.args(["/D", "/C", "mklink"]).args(options);
            let run = run.arg(link).arg(to).current_dir(std::env::temp_dir());
            run.output().is_ok_and(|out| out.status.success())
        };
        let (link, junction) = (format!(r"{d}\link.txt"), format!(r"{d}\junction"));
        for (options, link, to, spelling) in [
            (&[][..], &link, full.clone(), link.clone()),
            (
                &["/J"],
                &junction,
                format!(r"{d}\Left Folder"),
                format!(r"{junction}\A long name.txt"),
            ),
        ] {
            if make(options, link, &to) {
                spellings.push(spelling);
            } else {
                println!("{link} cannot be made: left out");
            }
        }
        let right = r"Right Folder\A long name.txt";
        for path in &spellings {
            let run = oxidemerge(folder, &["--cli", path, right]);
            assert_eq!(run.code, 1, "{path}: {}{}", run.stdout, run.stderr);
            let run = oxidemerge(folder, &["--cli", path, &full]);
            assert_eq!(run.code, 0, "{path}: {}{}", run.stdout, run.stderr);
            for option in ["--report", "--patch"] {
                // As one of two files, and as one that both folders have.
                for sides in [[rest, right], ["Left Folder", "Right Folder"]] {
                    let args = [&["--cli", option, path], &sides[..]].concat();
                    let run = oxidemerge(folder, &args);
                    assert_eq!(run.code, 2, "{args:?}: {}{}", run.stdout, run.stderr);
                    assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
                    assert_eq!(read(&full), "one\n", "{args:?}");
                }
            }
        }
        // Folders are the same ones however they are spelled.
        let mut left = vec![
            format!(r"{extended}\Left Folder"),
            format!("{}/left folder/", d.replace('\\', "/")),
            format!(r"{d}\Left Folder\."),
        ];
        let share = spellings
            .iter()
            .find(|path| path.starts_with(r"\\localhost\"));
        left.extend(share.map(|path| path.replace(r"\A long name.txt", "")));
        for path in left {
            let run = oxidemerge(folder, &["--cli", "-r", &path, "Right Folder"]);
            assert_eq!(run.code, 1, "{path}: {}{}", run.stdout, run.stderr);
            let run = oxidemerge(folder, &["--cli", "-r", &path, "Left Folder"]);
            assert_eq!(run.code, 0, "{path}: {}{}", run.stdout, run.stderr);
        }
    }
}

/// The short name of a file, where the volume makes them.
#[cfg(windows)]
fn short_name(path: &str) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut short = [0u16; 1024];
    // SAFETY: `wide` is NUL-terminated, and `short` has room for the length given.
    let len = unsafe { GetShortPathNameW(wide.as_ptr(), short.as_mut_ptr(), short.len() as u32) };
    let len = usize::try_from(len)
        .ok()
        .filter(|n| (1..1024).contains(n))?;
    String::from_utf16(&short[..len]).ok()
}

/// Folders whose paths are longer than the 260 characters Windows once allowed are compared,
/// reported on and synchronized like others.
#[test]
fn folders_with_very_long_paths_are_compared_and_synchronized() {
    let d = tmp();
    let d = &std::fs::canonicalize(d.path()).unwrap();
    let deep = ["a folder with a rather long name of its own"; 7].join("/");
    let name = format!("{deep}/file.txt");
    // As the extended form, which takes no `/`.
    let at = |root: &str| {
        d.join(root)
            .join(name.replace('/', std::path::MAIN_SEPARATOR_STR))
    };
    for (root, text) in [("left", "one\n"), ("right", "two\n")] {
        std::fs::create_dir_all(at(root).parent().unwrap()).unwrap();
        std::fs::write(at(root), text).unwrap();
        std::fs::write(at(root).with_file_name("same.txt"), "same\n").unwrap();
    }
    std::fs::write(at("left").with_file_name("new.txt"), "new\n").unwrap();
    let plain = std::path::PathBuf::from(d.to_str().unwrap().trim_start_matches(r"\\?\"));
    let ran = |args: &[&str], code: i32| {
        let run = oxidemerge(&plain, args);
        assert_eq!(run.code, code, "{args:?}: {}{}", run.stdout, run.stderr);
        run
    };
    ran(&["--cli", "-r", "left", "right"], 1);
    let (left, right) = (format!("left/{name}"), format!("right/{name}"));
    ran(&["--cli", &left, &right], 1);
    let report = format!("left/{deep}/report.html");
    ran(&["--cli", "--report", &report, &left, &right], 1);
    let report = at("left").with_file_name("report.html");
    assert!(read(&report).contains("two"));
    std::fs::remove_file(report).unwrap();
    // An input is not replaced here either.
    let run = ran(&["--cli", "--report", &left, &left, &right], 2);
    assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
    assert_eq!(read(at("left")), "one\n");

    let plan = [
        "--sync-plan",
        "mirror",
        "left",
        "right",
        "--report",
        "plan.json",
    ];
    ran(&plan, 1);
    ran(&["--sync-apply", "plan.json", "--yes", "left", "right"], 0);
    assert_eq!(read(at("right")), "one\n");
    assert_eq!(read(at("right").with_file_name("new.txt")), "new\n");
    ran(&["--cli", "-r", "left", "right"], 0);
}

/// Every file and folder below `dir`, each file with what it holds.
fn tree(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(dir).unwrap().display().to_string();
            if path.is_dir() {
                out.insert(name, Vec::new());
                open.push(path);
            } else {
                out.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

#[test]
fn a_policy_check_has_exit_codes_of_its_own_and_changes_nothing() {
    let d = tmp();
    let d = d.path();
    policy_files(d);
    let not_seen = r#"[{"check": "no_deletions", "paths": ["nowhere/**"]}]"#;
    let mut policies = POLICIES.to_vec();
    policies.push(("unknown", not_seen, 3));
    for (name, checks, _) in &policies {
        let policy = format!("{{\"version\": 1, \"checks\": {checks}}}\n");
        files(d, &[(&format!("{name}.json"), &policy)]);
    }
    let wrong = r#"{"version": 1, "checks": [{"check": "complete", "levle": "warn"}]}"#;
    files(d, &[("wrong.json", wrong)]);
    let before = tree(d);
    for (name, _, code) in policies {
        let run = oxidemerge(
            d,
            &["--check-policy", &format!("{name}.json"), "old", "new"],
        );
        assert_eq!(run.code, code, "{name}: {}", run.stderr);
        let report: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
        // Whether the sides are the same is said apart from whether the policy is met.
        assert_eq!(report["comparison"]["outcome"], "different", "{name}");
    }
    // What a merge of folders left undecided is a conflict, whose file can be hidden.
    for (side, text) in [("l", "L\n"), ("b", "B\n"), ("r", "R\n"), ("out", "B\n")] {
        files(d, &[(&format!("merge/{side}/plan.txt"), text)]);
    }
    let conflicts = r#"{"version": 1, "checks": [{"check": "no_conflicts"}],
        "report": {"hide_paths": ["*.txt"]}}"#;
    files(d, &[("merge/policy.json", conflicts)]);
    let merge = d.join("merge");
    let merge_check = [
        "--check-policy",
        "policy.json",
        "--validate-merge",
        "out",
        "l",
        "b",
        "r",
    ];
    let run = oxidemerge(&merge, &merge_check);
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("conflict_open"), "{}", run.stdout);
    assert!(!run.stdout.contains("plan.txt"), "{}", run.stdout);
    std::fs::remove_dir_all(&merge).unwrap();

    let same = oxidemerge(d, &["--check-policy", "unknown.json", "old", "old"]);
    assert_eq!(same.code, 3);
    assert!(same.stdout.contains("\"identical\""), "{}", same.stdout);

    // A policy that cannot be read decides nothing and leaves no report.
    let run = oxidemerge(
        d,
        &[
            "--check-policy",
            "wrong.json",
            "old",
            "new",
            "--report",
            "r.md",
        ],
    );
    assert_eq!((run.code, &run.stdout[..]), (2, ""));
    assert!(
        run.stderr.contains("wrong.json") && run.stderr.contains("levle"),
        "{}",
        run.stderr
    );

    // Nothing but the policy says how things are compared, and no input is written over.
    let refused: [&[&str]; 9] = [
        &["old", "new", "--ignore-case"],
        &["old", "new", "--rules", "Team"],
        &["old", "new", "--filter", "*.c"],
        &["old", "new", "--patch", "x.diff"],
        &["old", "new", "--report", "pass.json"],
        &["old", "new", "--report", "report.pdf"],
        &["old"],
        &["old/src/a.c", "new"],
        &["https://example.com/a", "new"],
    ];
    for args in refused {
        let run = oxidemerge(d, &[&["--check-policy", "pass.json"], args].concat());
        assert_eq!(
            (run.code, &run.stdout[..]),
            (2, ""),
            "{args:?}: {}",
            run.stderr
        );
    }
    let run = oxidemerge(d, &["--review", "r.oxmreview", "old", "new"]);
    assert_eq!(run.code, 2, "{}", run.stderr);
    // Two files, under the name of the right one.
    let run = oxidemerge(
        d,
        &[
            "--check-policy",
            "pass.json",
            "old/limits.json",
            "new/limits.json",
        ],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    let names = |tree: &std::collections::BTreeMap<String, Vec<u8>>| -> Vec<String> {
        tree.keys().cloned().collect()
    };
    let after = tree(d);
    assert_eq!(names(&before), names(&after));
    assert!(before == after, "a file is not as it was");
}

/// An error of `svn` is not an answer: nobody knows whether the file is in that revision.
#[cfg(unix)]
#[test]
fn a_subversion_error_is_not_taken_for_a_file_that_is_not_there() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmp();
    let d = d.path();
    let stand_in = r#"#!/bin/sh
case "$*" in
  *repos-root-url*) echo "https://h.invalid/r" ;;
  *"--show-item revision"*) echo 7 ;;
  *) echo "svn: E${CODE}: what svn says" >&2; exit 1 ;;
esac
"#;
    files(
        d,
        &[
            ("bin/svn", stand_in),
            ("wc/a.txt", "one\n"),
            ("wc/.svn/entries", "12\n"),
        ],
    );
    let svn = d.join("bin/svn");
    std::fs::set_permissions(&svn, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", d.join("bin").display());
    let run = |code: &str, sides: &[&str]| {
        let env = [("PATH", path.as_str()), ("CODE", code)];
        oxidemerge_with_env(d, sides, &env)
    };
    let two = [
        "--cli",
        "--rev-left",
        "5",
        "--rev-right",
        "^/tags/1",
        "wc/a.txt",
    ];
    let r = run("170013", &two);
    assert_eq!(r.code, 2, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("E170013"), "{}", r.stderr);
    let r = run("160013", &two);
    assert_eq!(r.code, 2);
    assert!(!r.stderr.contains("E160013"), "{}", r.stderr);
}

/// A baseline of a commit has the folder as it was in it, and says what of it was left out.
#[cfg(unix)]
#[test]
fn a_git_baseline_tells_what_it_leaves_out() {
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[
            ("repo/sub/a.txt", "one\n"),
            ("out.txt", "outside\n"),
            (
                "policy.json",
                r#"{"version": 1, "checks": [{"check": "complete"}]}"#,
            ),
        ],
    );
    let repo = d.join("repo");
    std::os::unix::fs::symlink("../../out.txt", repo.join("sub/link")).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "one"]);
    let side = "git:HEAD:repo/sub";
    let baselines = |left: &str| {
        let sides = ["--baseline-left", left, "--baseline-right", side];
        sides.map(str::to_owned)
    };
    let check = |left: &str, more: &[&str]| {
        let sides = baselines(left);
        let sides: Vec<&str> = sides.iter().map(String::as_str).collect();
        oxidemerge(
            d,
            &[&["--check-policy", "policy.json"][..], &sides, more].concat(),
        )
    };
    let r = check(side, &[]);
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("\"link\""), "{}", r.stdout);
    // Two baselines compared on their own are not said to be the same, and why is told.
    let alone = baselines(side);
    let alone: Vec<&str> = alone.iter().map(String::as_str).collect();
    let r = oxidemerge(d, &alone);
    assert_eq!(r.code, 2, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("not assessed"), "{}", r.stderr);
    assert!(r.stderr.contains("  left: link ("), "{}", r.stderr);
    // A report in the checkout does not touch what is compared, which is a copy of the commit.
    let r = check(side, &["--report", "repo/sub/policy.xml"]);
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
    assert!(repo.join("sub/policy.xml").exists());
    // Nor does it take the place of a file of the repository, which may hold work not committed.
    let tracked = std::fs::read_dir(repo.join("sub")).unwrap();
    let tracked = tracked.filter_map(|e| e.ok()?.file_name().into_string().ok());
    let tracked = tracked
        .filter(|name| name.ends_with(".txt"))
        .min()
        .expect("a file");
    git(&["mv", &format!("sub/{tracked}"), "sub/kept.json"]);
    git(&["commit", "-qm", "two"]);
    files(d, &[("repo/sub/kept.json", "work")]);
    let kept = ["--report", "repo/sub/kept.json"];
    let sides = baselines(side);
    let sides: Vec<&str> = sides.iter().map(String::as_str).collect();
    for run in [
        check(side, &kept),
        oxidemerge(d, &[&sides[..], &kept].concat()),
        oxidemerge(
            d,
            &[&sides[..], &["--cli", "--release-report", kept[1]]].concat(),
        ),
        oxidemerge(d, &[&sides[..], &["--impact"], &kept].concat()),
        oxidemerge(d, &[&sides[..], &["--filter", "*.txt"], &kept].concat()),
    ] {
        assert_eq!(run.code, 2, "{}{}", run.stdout, run.stderr);
        assert!(run.stderr.contains("cannot replace"), "{}", run.stderr);
        assert_eq!(read(repo.join("sub/kept.json")), "work");
    }
    // A folder that the filter leaves out has files of the repository and others.
    files(d, &[("repo/sub/ci/build.json", "work")]);
    git(&["add", "sub/ci"]);
    git(&["commit", "-qm", "three"]);
    for (name, refused) in [
        ("report.json", false),
        ("report.json", false),
        ("build.json", true),
    ] {
        let to = format!("repo/sub/ci/{name}");
        let args = ["--filter", "*.*;!ci/", "--report", &to];
        let run = oxidemerge(d, &[&sides[..], &["--impact"], &args].concat());
        let told = run.stderr.contains("cannot replace");
        assert_eq!(told, refused, "{name} {}{}", run.stdout, run.stderr);
        assert!(repo.join("sub/ci").join(name).exists(), "{name}");
    }
    assert_eq!(read(repo.join("sub/ci/build.json")), "work");
    git(&["checkout", "-q", "-f", "HEAD~2"]);
    git(&["checkout", "-q", "-B", "back"]);
    // What the filter leaves out is not missed.
    let all =
        r#"{"version": 1, "compare": {"filter": "*.txt"}, "checks": [{"check": "complete"}]}"#;
    files(d, &[("text.json", all)]);
    let sides = baselines(side);
    let sides: Vec<&str> = sides.iter().map(String::as_str).collect();
    let r = oxidemerge(d, &[&["--check-policy", "text.json"][..], &sides].concat());
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    // A folder that the commit does not have is no empty one.
    std::fs::create_dir(repo.join("later")).unwrap();
    let r = check("git:HEAD:repo/later", &[]);
    assert_eq!(r.code, 2, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("not a folder in HEAD"), "{}", r.stderr);
    // With a merge there is one thing to check, and no baselines.
    let r = check(side, &["--validate-merge", "out.txt"]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("not baselines"), "{}", r.stderr);
    // Two revisions compared say what was left out too.
    let args = [
        "--cli",
        "--rev-left",
        "HEAD",
        "--rev-right",
        "HEAD",
        "repo/sub",
    ];
    let r = oxidemerge(d, &args);
    assert!(r.stderr.contains("link"), "{}{}", r.stdout, r.stderr);
    for right in ["INDEX", "WORKTREE"] {
        let args = [
            "--cli",
            "--rev-left",
            "HEAD",
            "--rev-right",
            right,
            "repo/sub",
        ];
        let r = oxidemerge(d, &args);
        assert!(
            r.stderr.contains("link"),
            "{right}: {}{}",
            r.stdout,
            r.stderr
        );
    }
    // The file that two revisions are compared of is not written over by the report.
    std::fs::write(repo.join("sub/a.txt"), "edited\n").unwrap();
    let file = "repo/sub/a.txt";
    let args = [
        "--rev-left",
        "HEAD",
        "--rev-right",
        "HEAD",
        "--report",
        file,
        file,
    ];
    let r = oxidemerge(d, &args);
    assert_eq!(r.code, 2, "{}{}", r.stdout, r.stderr);
    assert_eq!(read(repo.join("sub/a.txt")), "edited\n");
    // A submodule that is not checked out was not looked into.
    let id = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&repo)
        .output();
    let id = String::from_utf8(id.unwrap().stdout).unwrap();
    git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{},sub/lib", id.trim()),
    ]);
    git(&["rm", "-q", "--cached", "sub/link"]);
    git(&["commit", "-qm", "two"]);
    let r = check(side, &[]);
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("\"lib\""), "{}", r.stdout);
}

#[test]
fn a_policy_is_checked_on_commits_a_review_and_a_merge() {
    use std::io::Write;
    let d = tmp();
    let d = d.path();
    files(
        d,
        &[
            ("repo/a.txt", "1\n2\n3\n4\n5\n"),
            (
                "policy.json",
                r#"{"version": 1, "checks": [{"check": "max_changed_files", "max": 0}]}"#,
            ),
            (
                "review.json",
                r#"{"version": 1, "checks": [{"check": "reviewed"}]}"#,
            ),
            (
                "merge.json",
                r#"{"version": 1, "checks": [{"check": "merge_verified"}]}"#,
            ),
            ("left.txt", "one\n2\n3\n4\n5\n"),
            ("right.txt", "1\n2\n3\n4\nfive\n"),
            ("merged.txt", "one\n2\n3\n4\nfive\n"),
            ("lost.txt", "one\n2\n3\n4\n5\n"),
        ],
    );
    let repo = d.join("repo");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "one"]);
    std::fs::write(repo.join("a.txt"), "1\n2\nthree\n4\n5\n").unwrap();
    git(&["commit", "-qam", "two"]);
    let sides = |left: &str, right: &str| {
        let run = oxidemerge(
            d,
            &[
                "--check-policy",
                "policy.json",
                "--baseline-left",
                &format!("git:{left}:repo"),
                "--baseline-right",
                &format!("git:{right}:repo"),
            ],
        );
        let report: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
        (run.code, report)
    };
    let (code, report) = sides("HEAD~1", "HEAD");
    assert_eq!(code, 1, "{report}");
    assert_eq!(
        report["comparison"]["right"]["commit"],
        git(&["rev-parse", "HEAD"])
    );
    assert_eq!(sides("HEAD", "HEAD").0, 0);

    // A review of other contents than those compared: accepted there, open here.
    let mut writer = zip::ZipWriter::new(std::fs::File::create(d.join("r.oxmreview")).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("manifest.json", options).unwrap();
    writer.write_all(br#"{"version":2,"saved":"then","labels":["left","right"],"options":{},"folder":{},"filter":"*","notes":{},"entries":[{"side":0,"path":"merged.txt","directory":false,"modified":null,"converted":false},{"side":1,"path":"merged.txt","directory":false,"modified":null,"converted":false}],"workspace":{"entries":{"merged.txt":{"fingerprint":"0","state":"accepted"}}}}"#).unwrap();
    for (path, content) in [("data/0/merged.txt", b"old"), ("data/1/merged.txt", b"new")] {
        writer.start_file(path, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap();
    let policy = ["--check-policy", "review.json"];
    let run = oxidemerge(
        d,
        &[
            &policy[..],
            &["--review", "r.oxmreview", "left.txt", "merged.txt"],
        ]
        .concat(),
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("review_outdated"), "{}", run.stdout);
    let run = oxidemerge(d, &[&policy[..], &["left.txt", "merged.txt"]].concat());
    assert_eq!(run.code, 3, "{}{}", run.stdout, run.stderr);

    let merge = |result: &str| {
        let args = [
            "--check-policy",
            "merge.json",
            "left.txt",
            "repo/base.txt",
            "right.txt",
        ];
        files(d, &[("repo/base.txt", "1\n2\n3\n4\n5\n")]);
        oxidemerge(d, &[&args[..], &["--validate-merge", result]].concat())
    };
    let run = merge("merged.txt");
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let run = merge("lost.txt");
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
}

#[test]
fn a_job_checks_a_policy_and_tells_what_came_of_it() {
    let d = tmp();
    let d = d.path();
    policy_files(d);
    for (name, checks, _) in POLICIES {
        let policy = format!("{{\"version\": 1, \"checks\": {checks}}}\n");
        files(d, &[(&format!("{name}.json"), &policy)]);
    }
    let job = |policy: &str| {
        format!(
            r#"{{"name": "{policy}", "kind": "check_policy", "policy": "{policy}.json",
                "left": "old", "right": "new", "report": "{policy}.xml"}}"#
        )
    };
    let compare = r#"{"name": "compare", "left": "old", "right": "new", "report": "c.html"}"#;
    let jobs = [&job("pass"), compare, &job("fail")].join(",");
    files(
        d,
        &[("j.oxjob", &format!(r#"{{"version": 1, "jobs": [{jobs}]}}"#))],
    );
    let run = oxidemerge(d, &["--job", "j.oxjob"]);
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    let summary: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
    let codes: Vec<_> = summary["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|job| {
            (
                job["kind"].as_str().unwrap(),
                job["exit_code"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        codes,
        [("check_policy", 0), ("compare", 1), ("check_policy", 1)]
    );
    assert!(read(d.join("fail.xml")).contains("<failure"));
    let run = oxidemerge(d, &["--job", "j.oxjob", "--dry-run"]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("policy: "), "{}", run.stdout);
}

/// The policy in `samples/policy` gives what the README says, and the CI examples use options
/// that there are.
#[test]
fn the_policy_samples_do_as_their_readme_says() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/policy");
    let page = read(samples.join("../README.md"));
    assert!(page.contains("raised by 25 %") && page.contains("exits with `1`"));
    let d = tmp();
    let run = |options: &[&str]| {
        let path = |name: &str| samples.join(name).display().to_string();
        let [policy, left, right] =
            ["release.policy.json", "../left/policy", "../right/policy"].map(path);
        let args = [&["--check-policy", &policy], options, &[&left, &right]].concat();
        oxidemerge(d.path(), &args)
    };
    let first = run(&[]);
    assert_eq!(first.code, 1, "{}", first.stderr);
    let report: serde_json::Value = serde_json::from_str(&first.stdout).unwrap();
    let failed: Vec<_> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|check| check["status"] != "pass")
        .map(|check| check["name"].as_str().unwrap())
        .collect();
    assert_eq!(failed, ["Limits move in small steps"]);

    let help = oxidemerge(d.path(), &["--help"]).stdout;
    let mut seen = 0;
    for entry in std::fs::read_dir(samples.join("ci")).unwrap() {
        let text = read(entry.unwrap().path());
        let lines = text.split("oxidemerge --check-policy").skip(1);
        for word in lines.flat_map(|rest| {
            rest.split("\n\n")
                .next()
                .unwrap_or_default()
                .split_whitespace()
        }) {
            let option = word.split('=').next().unwrap_or_default();
            if option.starts_with("--") {
                assert!(help.contains(option), "{option}");
                seen += 1;
            }
        }
    }
    assert!(seen >= 9, "{seen}");
}
