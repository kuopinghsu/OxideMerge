//! The user guide's step-by-step workflows, walked through with copies of the sample files they
//! name: a change that makes a step or a stated result wrong fails here.

use super::*;

/// Copies of these files and folders of `samples`, at the same places below a folder of their own.
fn samples<const N: usize>(names: [&str; N]) -> (tempfile::TempDir, [PathBuf; N]) {
    let dir = tempfile::tempdir().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let copies = names.map(|name| {
        let to = dir.path().join(name);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        crate::core::folder::copy_recursive(&from.join(name), &to).unwrap();
        to
    });
    (dir, copies)
}

fn folder(gui: &Gui) -> &crate::ui::folder_view::FolderView {
    match gui.app.tabs[gui.app.active].content.view() {
        Content::Folder(v) => v,
        _ => panic!("{}: not a folder compare", gui.name),
    }
}

/// Puts `text` in the form field named `label`, as its caption is.
fn fill(gui: &mut Gui, label: &str, text: &str) {
    gui.resting_rect(label).unwrap();
    gui.click_a(accesskit::Role::TextInput, label);
    gui.key(CMD, Key::A);
    gui.type_text(text);
}

/// Every file below `root` with its contents, but not the copies an unfinished merge keeps.
fn contents(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(d) = folders.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(root).unwrap().to_path_buf();
            if rel.to_string_lossy().starts_with(".oxidemerge-undo-") {
                continue;
            }
            if p.is_dir() {
                folders.push(p);
            } else {
                found.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    found
}

/// Runs the test `name` of this file in a process of its own, whose settings folder (kept in the
/// folder for temporary files) no other test uses. True in that process.
fn in_own_process(name: &str) -> bool {
    const CHILD: &str = "OXIDEMERGE_TEST_WORKFLOW_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let temp = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("ui::app::gui_tests::guide_workflows::{name}"),
            "--exact",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .envs(["TMPDIR", "TMP", "TEMP"].map(|v| (v, temp.path())))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    false
}

#[test]
fn one_change_is_copied_to_the_right_file_and_saved() {
    let (_dir, files) = samples(["left/src/inventory.py", "right/src/inventory.py"]);
    let before = files.each_ref().map(|p| read(p));
    let mut gui = Gui::start("guide_text", compare(&files));
    assert_eq!(gui.text_view().diff_position(), (Some(0), 11));
    gui.key(ALT, Key::ArrowDown);
    gui.key(ALT, Key::ArrowRight);
    assert_eq!(read(&files[1]), before[1], "written before it was saved");
    gui.key(CMD, Key::S);
    gui.settle();
    let after = read(&files[1]);
    let without = before[1].replace("log = logging.getLogger(__name__)\n\n", "");
    assert_ne!(without, before[1]);
    assert_eq!(after, without);
    assert_eq!(read(&files[0]), before[0], "the left file was changed");
}

/// How many conflicts were resolved is only told, so it leaves the merge bar before any of the
/// bar's buttons does, at whatever width that is in the font in use.
#[test]
fn the_merge_bar_gives_up_its_progress_before_its_buttons() {
    let (dir, files) = samples([
        "three/settings/left.ini",
        "three/settings/base.ini",
        "three/settings/right.ini",
    ]);
    let mut gui = Gui::start(
        "merge_bar_width",
        Some(OpenRequest {
            paths: files.to_vec(),
            output: Some(dir.path().join("merged.ini")),
            ..Default::default()
        }),
    );
    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    let told = trf(
        "merge.progress_automatic",
        &[("n", gui.text_view().merge_progress().automatic.to_string())],
    );
    let buttons = [
        "merge.verify",
        "merge.next_conflict",
        "merge.take_left",
        "merge.take_both",
        "merge.take_right",
        "merge.mark_resolved",
    ];
    let (mut with_text, mut only_buttons) = (0, 0);
    for width in (640..=1700).rev().step_by(20) {
        gui.screen = egui::vec2(width as f32, 700.0);
        gui.settle();
        let shown = buttons.iter().filter(|key| gui.shows(tr(key))).count();
        let text = gui.shows_text(&told);
        assert!(
            !text || shown == buttons.len(),
            "{width}: {shown} buttons beside the progress\n{}",
            gui.describe()
        );
        with_text += usize::from(text);
        only_buttons += usize::from(!text && shown == buttons.len());
        assert!(gui.shows(tr("merge.save_draft")), "{width}");
    }
    assert!(
        with_text > 0 && only_buttons > 0,
        "{with_text} {only_buttons}"
    );
}

#[test]
fn a_draft_is_saved_and_a_changed_input_accepted_before_the_merge_is_finalized() {
    let (dir, files) = samples([
        "three/settings/left.ini",
        "three/settings/base.ini",
        "three/settings/right.ini",
    ]);
    let before = files.each_ref().map(|p| read(p));
    let merged = dir.path().join("merged.ini");
    let mut gui = Gui::start(
        "guide_merge",
        Some(OpenRequest {
            paths: files.to_vec(),
            output: Some(merged.clone()),
            ..Default::default()
        }),
    );
    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    assert_eq!(gui.text_view().conflicts_left(), 2);

    // Saved with conflicts open, the result is a draft, and only after the bar was answered.
    gui.click(tr("merge.save_draft"));
    assert!(!merged.exists(), "written without asking");
    gui.click(tr("merge.save_draft"));
    assert!(merged.exists());
    // The status line says so in any font; the bar says it beside the button where it has room.
    let draft = trf("merge.draft_status", &[("reasons", String::new())]);
    assert!(gui.shows_text(draft.trim_end()), "{}", gui.describe());

    // The merge went to the first conflict by itself.
    gui.click(tr("merge.take_right"));
    gui.click(tr("merge.next_conflict"));
    gui.click(tr("merge.take_left"));
    assert_eq!(gui.text_view().conflicts_left(), 0);

    // Another program changes the left file: the result is a draft until that is accepted.
    write(
        dir.path(),
        &[(
            "three/settings/left.ini",
            &format!("{}; edited\n", before[0]),
        )],
    );
    touch_later(&files[0], 5);
    gui.refocus();
    gui.settle();
    assert!(gui.text_view().panes[0].doc.text().ends_with("; edited\n"));
    // The new line is in the conflict resolved last, which is open again.
    assert_eq!(gui.text_view().conflicts_left(), 1);
    gui.click(tr("merge.next_conflict"));
    gui.click(tr("merge.take_left"));
    assert_eq!(gui.text_view().conflicts_left(), 0);
    // The check for changed inputs is made every few seconds, and always when saving.
    let save = if gui.shows(tr("merge.finalize")) {
        tr("merge.finalize")
    } else {
        tr("merge.save_draft")
    };
    let draft = read(&merged);
    gui.click(save);
    assert_eq!(read(&merged), draft, "saved without asking");
    gui.click(tr("merge.use_changed_inputs"));
    gui.click(tr("merge.finalize"));
    let done = trf("merge.finalized_to", &[("file", "merged.ini".into())]);
    assert!(gui.shows(&done), "{}", gui.describe());
    let result = read(&merged);
    for line in [
        "port = 8443",
        "workers = 8",
        "size_mb = 1024",
        "rotate = weekly",
        "[metrics]",
        "; edited",
    ] {
        assert!(
            result.contains(line),
            "{line:?} is not in the result:\n{result}"
        );
    }
    assert!(
        !result.contains("size_mb = 512") && !result.contains("[tracing]"),
        "{result}"
    );
    assert_eq!(read(&files[1]), before[1], "the base was changed");
    assert_eq!(read(&files[2]), before[2], "the right file was changed");
}

#[test]
fn an_interrupted_folder_merge_is_undone_from_the_operation_history() {
    if !in_own_process("an_interrupted_folder_merge_is_undone_from_the_operation_history") {
        return;
    }
    let (_dir, roots) = samples([
        "three/folders/left",
        "three/folders/base",
        "three/folders/right",
    ]);
    let before = contents(&roots[1]);
    let gui = Gui::start("guide_merge_ended", compare_folders(&roots));
    let journals = crate::core::merge_journal::root().unwrap();
    let done = crate::core::folder_merge::end_partway(&folder(&gui).items, &roots, &journals, 3);
    assert_eq!(done, 3);
    drop(gui);
    assert_ne!(contents(&roots[1]), before);

    let mut gui = Gui::start("guide_merge_recovered", None);
    gui.menu(&[tr("menu.tools"), tr("menu.operation_history")]);
    gui.settle();
    let kind = tr("op_history.kind_merge");
    let row = gui.widgets.iter().find(|w| w.label.starts_with(kind));
    let row = row.unwrap_or_else(|| panic!("not listed: {}", gui.describe()));
    gui.click_at(row.rect.center());
    gui.click(tr("op_history.recover"));
    assert_ne!(contents(&roots[1]), before, "undone without asking");
    gui.click(tr("op_history.recover_merge_confirm"));
    gui.wait_until("the outcome", |g| {
        g.shows_text(tr("op_history.merge_recovered"))
    });
    assert_eq!(contents(&roots[1]), before);
    assert!(crate::core::merge_journal::unfinished(&journals).is_empty());
}

#[test]
fn two_tags_are_compared_with_only_the_files_that_differ() {
    let (dir, sides) = samples(["left", "right"]);
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", dir.path().join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q"]) {
        return; // git is not installed
    }
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.invalid"),
        ("core.autocrlf", "false"),
    ] {
        assert!(git(&["config", key, value]));
    }
    for (side, tag) in sides.iter().zip(["v1.0", "v1.1"]) {
        for e in std::fs::read_dir(&repo).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() && !p.ends_with(".git") {
                std::fs::remove_dir_all(p).unwrap();
            } else if p.is_file() {
                std::fs::remove_file(p).unwrap();
            }
        }
        for e in std::fs::read_dir(side).unwrap() {
            let p = e.unwrap().path();
            crate::core::folder::copy_recursive(&p, &repo.join(p.file_name().unwrap())).unwrap();
        }
        // The copies keep their times, and a fresh checkout gives both sides the same. Git
        // would then take a changed file of the same size, which can also get the inode of the
        // one it replaces, for the one it has in its index: start from an empty one.
        assert!(git(&["read-tree", "--empty"]));
        assert!(git(&["add", "-A"]));
        assert!(git(&["commit", "-qm", tag]));
        assert!(git(&["tag", tag]));
    }

    let mut gui = Gui::start("guide_releases", None);
    gui.click(tr("start.task_revisions"));
    fill(&mut gui, tr("label.path"), &repo.display().to_string());
    fill(&mut gui, tr("revisions.left"), "v1.0");
    fill(&mut gui, tr("revisions.right"), "v1.1");
    assert!(gui.widget(tr("revisions.changed_only")).toggled == Some(accesskit::Toggled::True));
    gui.click(tr("btn.compare"));
    gui.wait_until("the compare or a refusal", |g| {
        g.app.revisions_load.is_none() && !g.busy()
    });
    // The last wait can end between the result and the frame that shows its counts.
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 1, "{}", gui.describe());
    assert!(
        gui.shows_text("4 unchanged files left out"),
        "{}",
        gui.describe()
    );
    let view = folder(&gui);
    let same: Vec<_> = view
        .items
        .iter()
        .filter(|i| !i.is_dir && i.status == crate::core::folder::CmpStatus::Identical)
        .map(|i| i.rel_path())
        .collect();
    // Git lists these two as changed: only their encoding and line endings differ.
    assert_eq!(same, ["text/encoding.txt", "text/line-endings.txt"]);
    assert!(gui.shows("Different  (63)"), "{}", gui.describe());
}

#[test]
fn a_key_pairs_the_elements_of_an_array_in_the_semantic_view() {
    let (_dir, files) = samples(["left/config/service.toml", "right/config/service.toml"]);
    let mut gui = Gui::start("guide_semantic", compare(&files));
    gui.click(tr("view.mode_semantic"));
    gui.settle();
    assert!(gui.shows("All  (7)"));
    gui.click(tr("analysis.array_key"));
    gui.type_text("id");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.settle();
    for shown in [
        "All  (5)",
        "Added  (2)",
        "Modified  (2)",
        "Moved  (1)",
        "1 → 4",
    ] {
        assert!(gui.shows(shown), "no {shown:?}: {}", gui.describe());
    }
}

#[test]
fn records_matched_by_key_show_the_changes_within_a_tolerance() {
    let (_dir, files) = samples(["tables/orders-left.csv", "tables/orders-right.csv"]);
    let mut gui = Gui::start("guide_table", compare(&files));
    assert!(gui.shows("Changed  (8)"), "{}", gui.describe());
    gui.click("Match rows by order_id");
    gui.settle();
    for shown in [
        "Changed  (7)",
        "Added  (1)",
        "Removed  (1)",
        "Modified  (2)",
        "Reordered  (2)",
        "Ambiguous  (2)",
    ] {
        assert!(gui.shows(shown), "no {shown:?}: {}", gui.describe());
    }
    // 75.50 and 75.505 are the same within the tolerance given under Options.
    let options = gui.widgets.iter().rfind(|w| w.label == "Options").unwrap();
    gui.click_at(options.rect.center());
    gui.frames(3);
    fill(&mut gui, tr("table.tolerance"), "0.01");
    gui.settle();
    for shown in ["Changed  (7)", "Modified  (1)", "Reordered  (2)"] {
        assert!(gui.shows(shown), "no {shown:?}: {}", gui.describe());
    }
    // Moved records alone are then no differences.
    gui.click(tr("table.ignore_order"));
    gui.settle();
    // The ambiguous records stay listed, as they were matched with none.
    assert!(gui.shows("Changed  (5)"), "{}", gui.describe());
}

/// `samples/README.md` says what is left of these two with a tolerance and with a rules file.
#[test]
fn readings_within_the_tolerance_and_lines_a_rules_file_ignores_are_no_differences() {
    // The status line gives the lines added and removed.
    let counts = |gui: &Gui, shown: &str| {
        assert!(
            gui.describe().contains(shown),
            "no {shown:?}: {}",
            gui.describe()
        );
    };
    let (_dir, files) = samples(["left/data/measurements.tsv", "right/data/measurements.tsv"]);
    let gui = Gui::start("sample_readings", compare(&files));
    counts(&gui, "(+6 −5)");
    // The changed temperature, the edited note and the new sensor.
    let mut cfg = config();
    cfg.diff.numeric_tolerance_enabled = true;
    assert_eq!(cfg.diff.numeric_tolerance, 0.001);
    let gui = Gui::with_config("sample_readings_within", cfg, compare(&files));
    counts(&gui, "(+3 −2)");

    let (_dir, [rules, left, right]) = samples([
        "rules/Build logs.oxrules",
        "left/logs/build.log",
        "right/logs/build.log",
    ]);
    let log = |name, rules: Option<String>| {
        let paths = vec![left.clone(), right.clone()];
        let request = OpenRequest {
            paths,
            rules,
            ..Default::default()
        };
        Gui::start(name, Some(request))
    };
    assert_eq!(log("sample_log", None).text_view().diff_position().1, 2);
    // The test result alone.
    let gui = log("sample_log_rules", Some(rules.display().to_string()));
    assert_eq!(gui.text_view().diff_position().1, 1);
    counts(&gui, "(+1 −1)");
}

#[test]
fn the_sample_folders_differ_in_as_many_files_as_the_guide_says() {
    let (_dir, sides) = samples(["left", "right"]);
    let mut gui = Gui::start("guide_folders", compare(&sides));
    gui.wait_until("the comparison", |g| !g.busy());
    for shown in ["Different  (63)", "Only in Left  (2)", "Only in Right  (4)"] {
        assert!(gui.shows(shown), "no {shown:?}: {}", gui.describe());
    }
}

#[test]
fn blocks_that_an_extra_byte_moved_are_counted_in_the_firmware() {
    let (_dir, files) = samples(["left/bin/firmware.bin", "right/bin/firmware.bin"]);
    let mut gui = Gui::start("guide_firmware", compare(&files));
    // On from the start: the steps do not ask to turn it on. The number stands beside it.
    gui.wait_until("the 18 moved blocks", |g| g.shows("18"));
    assert!(gui.widget(tr("binary.moved_blocks")).toggled == Some(accesskit::Toggled::True));
}

#[test]
fn moved_rows_are_lined_up_when_the_option_is_on() {
    let (_dir, files) = samples(["moved-rows/left.png", "moved-rows/right.png"]);
    let mut gui = Gui::start("guide_moved_rows", compare(&files));
    assert!(gui.shows("Difference regions (23)"), "{}", gui.describe());
    gui.click(tr("img.advanced"));
    gui.click(tr("img.align_rows"));
    gui.settle();
    assert!(gui.shows("Difference regions (6)"), "{}", gui.describe());
}

#[test]
fn exported_settings_are_imported_over_others_with_a_backup() {
    use crate::settings_transfer::{export, Bundle};
    if !in_own_process("exported_settings_are_imported_over_others_with_a_backup") {
        return;
    }
    let (dir, [rules]) = samples(["rules/Build logs.oxrules"]);
    let settings = crate::config::config_dir().unwrap();
    let kept = crate::core::rules::dir()
        .unwrap()
        .join("Build logs.oxrules");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::copy(&rules, &kept).unwrap();
    let mut old = config();
    old.word_wrap = true;
    old.recent_paths = vec!["/work/old.txt".into()];
    let bundle = dir.path().join("mine.oxsettings");
    export(&bundle, old, false).unwrap();

    // The other computer: other preferences, a history of its own and other rules of that name.
    std::fs::write(&kept, "{}").unwrap();
    let mut new = config();
    new.recent_paths = vec!["/work/new.txt".into()];
    let installed = Bundle::open(&bundle).unwrap().install(&new).unwrap();
    assert!(installed.cfg.word_wrap);
    assert_eq!(installed.cfg.recent_paths, ["/work/new.txt"]);
    assert_eq!(read(&kept), read(&rules));
    assert_eq!(installed.backup.parent(), Some(settings.as_path()));
    assert!(read(&installed.backup.join("config.json")).contains("\"word_wrap\": false"));
    // Beside the settings, the rules the import replaced, and where they were.
    assert_eq!(read(&installed.backup.join("0")), "{}");
    let places = read(&installed.backup.join("files.json"));
    assert!(places.contains("Build logs.oxrules"), "{places}");
}
