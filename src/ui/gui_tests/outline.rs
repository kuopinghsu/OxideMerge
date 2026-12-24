//! The Outline and the Change inspector beside every kind of comparison.
use super::*;
use crate::config::PanelLayout;
use crate::core::outline::Only;
use crate::core::semantic::profile::Profile;
use crate::core::table_match::{KeyColumn, TableMatch};
use crate::ui::commands::Cmd;
use accesskit::Role;

fn both() -> PanelLayout {
    PanelLayout {
        outline: true,
        inspector: true,
        ..Default::default()
    }
}

/// Settings with both panels open beside every kind of comparison.
fn with_panels() -> Config {
    let kinds = [
        "text",
        "table",
        "structure",
        "binary",
        "large",
        "image",
        "folder",
        "differences",
    ];
    Config {
        panels: kinds.map(|kind| (kind.to_owned(), both())).into(),
        ..config()
    }
}

/// The lines of the Outline of the tab shown, by name, place and indent.
fn listed(gui: &Gui) -> Vec<String> {
    gui.app.tabs[gui.app.active].panels.listed()
}

/// What the Change inspector tells, as lines of text.
fn told(gui: &Gui) -> String {
    let Some(d) = gui.app.tabs[gui.app.active].panels.told() else {
        return String::new();
    };
    let mut out: Vec<String> = d.facts.iter().map(|(n, v)| format!("{n}: {v}")).collect();
    out.extend(d.excerpts.iter().map(|(p, text)| format!("{p}> {text}")));
    for v in &d.values {
        let sides = v.sides.iter().map(|s| s.as_deref().unwrap_or("-"));
        let sides: Vec<&str> = sides.collect();
        out.push(format!("{} = {} | {}", v.name, sides.join(" / "), v.note));
    }
    out.extend(d.why.iter().map(|w| format!("* {w}")));
    out.join("\n")
}

/// Clicks the line of the Outline whose name starts with `name`.
fn pick(gui: &mut Gui, name: &str) {
    let row = gui
        .widgets
        .iter()
        .find(|w| w.role == Role::TreeItem && w.label.starts_with(name))
        .unwrap_or_else(|| panic!("{}: no line {name:?} in {:#?}", gui.name, listed(gui)));
    let at = row.rect.center();
    gui.click_at(at);
    gui.settle();
}

fn right_click_at(gui: &mut Gui, pos: Pos2) {
    gui.events.push(Event::PointerMoved(pos));
    gui.frame();
    for pressed in [true, false] {
        gui.events.push(Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        gui.frame();
    }
    gui.settle();
}

fn only(gui: &mut Gui, only: Only) {
    let active = gui.app.active;
    gui.app.tabs[active].panels.only = only;
    gui.frames(3);
}

#[test]
fn the_outline_and_the_comparison_select_the_same_difference() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let common: String = (0..80).map(|i| format!("line {i}\n")).collect();
    let moved = "alpha one\nalpha two\nalpha three\n";
    write(
        d,
        &[
            (
                "a.txt",
                &format!("{moved}{common}price 10.0\nend\n\nlast\n"),
            ),
            ("b.txt", &format!("{common}price 12.5\nend\nlast\n{moved}")),
        ],
    );
    let mut cfg = with_panels();
    cfg.diff.ignore_blank_lines = true;
    cfg.diff.detect_moved = true;
    let mut gui = Gui::with_config(
        "outline_text",
        cfg,
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    assert_eq!(
        listed(&gui),
        [
            "alpha one | 1–3 ↔ —",
            "price 12.5 | 84 ↔ 81",
            "Blank lines | 86 ↔ —",
            "alpha one | — ↔ 84–86",
        ]
    );
    // From the list to the comparison.
    pick(&mut gui, "price 12.5");
    let b = gui.text_view().cur_block.expect("a difference");
    assert_eq!(gui.text_view().diff.blocks[b].ranges[1], 80..81);
    let text = told(&gui);
    assert!(text.contains("Line: 84 ↔ 81"), "{text}");
    assert!(text.contains("0> price 10.0\n1> price 12.5"), "{text}");
    assert!(text.contains("* Largest numeric difference: 2.5"), "{text}");
    assert!(
        text.contains("* It would not count with: Ignore numbers"),
        "{text}"
    );
    assert!(text.contains("* Compare options in use: "), "{text}");
    // From the comparison to the list, which tells of the difference stepped to.
    press(&mut gui, Cmd::NextDiff);
    let text = told(&gui);
    assert!(text.contains("Line: — ↔ 84–86"), "{text}");
    assert!(
        text.contains("* Its lines are also on Left, from line 1"),
        "{text}"
    );
    assert!(gui.shows(tr("inspector.why")));

    // Each filter lists what it says. What is selected stays, marked as outside.
    only(&mut gui, Only::Ignored);
    assert_eq!(
        listed(&gui),
        ["Blank lines | 86 ↔ —", "alpha one | — ↔ 84–86"]
    );
    assert!(gui.shows_text(tr("outline.outside")));
    pick(&mut gui, tr("outline.blank_lines"));
    assert_eq!(listed(&gui), ["Blank lines | 86 ↔ —"]);
    assert!(gui.shows(tr("inspector.why_not")), "{}", gui.describe());
    let text = told(&gui);
    assert!(text.contains("* Left out by: Ignore blank lines"), "{text}");
    only(&mut gui, Only::Changed);
    assert_eq!(listed(&gui).len(), 4, "three changes and the one selected");

    // An edit that takes a difference away takes it off the list, and an undo brings it back.
    only(&mut gui, Only::All);
    pick(&mut gui, "price 12.5");
    press(&mut gui, Cmd::CopyRight);
    gui.settle();
    assert_eq!(listed(&gui).len(), 3, "{:?}", listed(&gui));
    press(&mut gui, Cmd::Undo);
    gui.settle();
    assert_eq!(listed(&gui).len(), 4, "{:?}", listed(&gui));

    // Other options, other differences: nothing of the old ones stays selected.
    gui.app.cfg.diff.ignore_numbers = true;
    gui.settle();
    assert!(listed(&gui)
        .iter()
        .all(|l| !l.starts_with("price") || l.contains("84")));
    only(&mut gui, Only::Changed);
    assert!(
        listed(&gui).iter().all(|l| l.starts_with("alpha")),
        "{:?}",
        listed(&gui)
    );
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn the_context_menu_of_a_difference_tells_why_it_differs() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\nTwo\n"), ("b.txt", "one\ntwo\n")]);
    let open = compare(&[d.join("a.txt"), d.join("b.txt")]);
    let mut gui = Gui::start("outline_explain", open);
    assert!(!gui.shows(tr("inspector.title")) || !gui.shows(tr("inspector.close")));
    gui.app.run(Cmd::ExplainDifference, &gui.ctx);
    gui.settle();
    let text = told(&gui);
    assert!(
        text.contains("* It would not count with: Ignore case"),
        "{text}"
    );
    press(&mut gui, Cmd::ToggleInspector);
    assert!(!gui.shows(tr("inspector.close")));
    let block = gui.widgets.iter().rev().find(|w| w.role == Role::Document);
    let at = block.expect("a pane").rect.min + egui::vec2(120.0, 28.0);
    right_click_at(&mut gui, at);
    gui.click(tr("cmd.explain_difference"));
    gui.settle();
    assert!(gui.shows(tr("inspector.close")), "{}", gui.describe());
    assert!(told(&gui).contains("Ignore case"));
}

#[test]
fn the_outline_of_three_files_tells_conflicts_from_changes() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left.txt", "one\nLEFT\nthree\nfour\nfive\n"),
            ("base.txt", "one\ntwo\nthree\nfour\nfive\n"),
            ("right.txt", "one\nRIGHT\nthree\nfour\nFIVE\n"),
        ],
    );
    let files = ["left.txt", "base.txt", "right.txt"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_merge", with_panels(), compare(&files));
    assert_eq!(listed(&gui), ["RIGHT | 2 ↔ 2 ↔ 2", "FIVE | 5 ↔ 5 ↔ 5"]);
    only(&mut gui, Only::Conflicts);
    assert_eq!(listed(&gui), ["RIGHT | 2 ↔ 2 ↔ 2"]);
    assert!(gui.shows_text(&format!("RIGHT, 2 ↔ 2 ↔ 2, {}", tr("changes.conflict"))));
    pick(&mut gui, "RIGHT");
    let text = told(&gui);
    assert!(text.contains("Change: Conflict"), "{text}");
    assert!(text.contains("0> LEFT\n1> two\n2> RIGHT"), "{text}");
    // Settled, it is a change like the others; undone, a conflict again.
    press(&mut gui, Cmd::CopyLeft);
    gui.settle();
    assert!(!listed(&gui).iter().any(|l| l.contains("Conflict")));
    assert!(gui.app.tabs[0].panels.counts_of(Only::Conflicts) == 0);
    press(&mut gui, Cmd::Undo);
    gui.settle();
    assert_eq!(gui.app.tabs[0].panels.counts_of(Only::Conflicts), 1);
    // Marked as resolved without a change of the text, it is none either.
    let b = gui.text_view().cur_block.unwrap();
    text_view_mut(&mut gui).mark_resolved(b);
    gui.settle();
    assert_eq!(gui.app.tabs[0].panels.counts_of(Only::Conflicts), 0);
}

#[test]
fn tables_list_records_by_key_and_tell_of_each_value() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.csv", "id,name,limit\n1,Ada,10\n2,Bob,20\n3,Cy,30\n"),
            (
                "b.csv",
                "id,name,limit\n1,Ada,10\n3,Cy,33\n2,Rob,20\n4,Di,1\n",
            ),
        ],
    );
    let files = [d.join("a.csv"), d.join("b.csv")];
    let mut gui = Gui::with_config("outline_table", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Table), &gui.ctx);
    gui.settle();
    text_view_mut(&mut gui).set_table_match(TableMatch {
        header: true,
        keys: vec![KeyColumn::Name("id".into())],
        ..Default::default()
    });
    gui.settle();
    let lines = listed(&gui);
    let named = |name: &str| lines.iter().any(|l| l.contains(name));
    assert!(named("limit") && named("name") && named("4"), "{lines:?}");
    let row = lines.iter().position(|l| l.contains("limit")).unwrap();
    let name = lines[row].split(" | ").next().unwrap().trim().to_owned();
    pick(&mut gui, &name);
    let text = told(&gui);
    assert!(text.contains("limit = 30 / 33"), "{text}");
    assert!(text.contains("* The rows are paired by id"), "{text}");
    // Asked for in the menu of a cell, which selects its record; not for one that is the same.
    let menu_of = |gui: &mut Gui, cell: &str| {
        let at = |w: &&Widget| w.role == Role::Label && w.label == cell && w.rect.left() > 300.0;
        let cell = gui.widgets.iter().find(at).expect("a cell").rect.center();
        right_click_at(gui, cell);
        gui.widget(tr("cmd.explain_difference")).enabled
    };
    press(&mut gui, Cmd::ToggleInspector);
    assert!(!menu_of(&mut gui, "Ada"));
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(menu_of(&mut gui, "Rob"));
    gui.click(tr("cmd.explain_difference"));
    gui.settle();
    assert!(gui.shows(tr("inspector.close")));
    assert!(told(&gui).contains("name = Bob / Rob"), "{}", told(&gui));
    // The lines of the record, in the Text view.
    gui.click(tr("inspector.source"));
    gui.settle();
    assert_eq!(gui.text_view().view_mode(), ViewMode::Text);
    assert_eq!(gui.text_view().cursor_row.map(|_| ()), Some(()));
}

#[test]
fn structured_views_list_the_way_to_each_change() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let left = r#"{"net": {"ports": [80, 443], "host": "a"}, "limit": 10, "x": 1}"#;
    let right = r#"{"net": {"ports": [80, 8443], "host": "b"}, "limit": 12, "x": 1}"#;
    write(d, &[("a.json", left), ("b.json", right)]);
    let files = [d.join("a.json"), d.join("b.json")];
    let mut gui = Gui::with_config("outline_structure", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    let lines = listed(&gui);
    assert_eq!(
        lines
            .iter()
            .map(|l| l.split(" | ").next().unwrap())
            .collect::<Vec<_>>(),
        ["limit", "net", "  host", "  ports", "    [1]"]
    );
    // On a heading, the keyboard stays there when the list is made again, as it is when what
    // is found in the background goes into it.
    gui.key(Modifiers::NONE, Key::Tab);
    // The second click unfolds what the first one folded.
    pick(&mut gui, "net");
    pick(&mut gui, "net");
    let row = |gui: &Gui| gui.focus.clone().unwrap().label;
    assert!(row(&gui).ends_with("net"), "{}", row(&gui));
    gui.app.tabs[0].panels.make_again();
    gui.frames(3);
    gui.key(Modifiers::NONE, Key::ArrowDown);
    assert!(row(&gui).ends_with("host"), "{}", row(&gui));
    pick(&mut gui, "host");
    let text = told(&gui);
    assert!(text.contains(r#"= "a" / "b""#), "{text}");
    assert!(gui.shows("Difference 2 of 3"));
    // Next goes on from there, and not through the text behind the view.
    press(&mut gui, Cmd::NextDiff);
    assert!(told(&gui).contains("443 / 8443"), "{}", told(&gui));
    press(&mut gui, Cmd::FirstDiff);
    let text = told(&gui);
    assert!(
        text.contains("10 / 12") && text.contains("numeric difference: 2"),
        "{text}"
    );

    gui.app.run(Cmd::ShowView(ViewMode::Tree), &gui.ctx);
    gui.settle();
    assert!(
        listed(&gui).iter().any(|l| l.contains("host")),
        "{:?}",
        listed(&gui)
    );
    pick(&mut gui, "host");
    let text = told(&gui);
    assert!(
        text.contains("Value = a / b") || text.contains(r#"Value = "a" / "b""#),
        "{text}"
    );
    gui.click(tr("inspector.source"));
    gui.settle();
    assert_eq!(gui.text_view().view_mode(), ViewMode::Text);
}

/// The lines of code of a Markdown file are no headings, and those after it are, though the
/// block starts at another row on each side.
#[test]
fn headings_follow_a_block_of_code_that_each_side_opens_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let text = |opened: &str, end: &str| {
        format!("# One\n\n{opened}\n# a comment\nx = 1\n```\n\n# Two\n\n{end}\n")
    };
    let left = text("```", "old");
    let right = text("Read this first.\n\nThen this.\n\n```python", "new");
    write(d, &[("a.md", &left), ("b.md", &right)]);
    let files = [d.join("a.md"), d.join("b.md")];
    let mut gui = Gui::with_config("outline_code", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Text), &gui.ctx);
    gui.settle();
    let lines = listed(&gui);
    let has = |name: &str| lines.iter().any(|l| l == name);
    assert!(has("One") && has("Two"), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("a comment")), "{lines:?}");
}

/// What one side took out of a structured file is shown where the base has it.
#[test]
fn a_value_that_a_side_removed_is_shown_in_the_base() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let base = "{\n  \"a\": 1,\n  \"gone\": 2,\n  \"z\": 3\n}\n";
    let left = base.replace("  \"gone\": 2,\n", "");
    write(d, &[("l.json", &left), ("b.json", base), ("r.json", base)]);
    let files = ["l.json", "b.json", "r.json"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_removed", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    pick(&mut gui, "gone");
    gui.click(tr("inspector.source"));
    gui.settle();
    let view = gui.text_view();
    assert_eq!(view.view_mode(), ViewMode::Text);
    let row = view.diff.rows[view.cursor_row.unwrap()];
    assert_eq!((view.active_pane, row.line(1)), (1, Some(2)));
}

/// The commands for the current difference leave the text alone while the Semantic view steps
/// through changes of its own, and what is told of the current difference is of that change.
#[test]
fn the_semantic_view_does_not_change_a_difference_it_hides() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let of = |a: u32, z: u32| format!("{{\n  \"a\": {a},\n  \"m\": 0,\n  \"z\": {z}\n}}\n");
    write(d, &[("l.json", &of(1, 1)), ("r.json", &of(2, 2))]);
    let files = ["l.json", "r.json"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_semantic_copy", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    gui.app.run(Cmd::LastDiff, &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().diff_position(), (Some(1), 2));
    let shown = gui.text_view().current_difference().expect("a difference");
    assert_eq!(gui.text_view().diff.blocks[shown].ranges[1], 3..4);
    let before = gui.text_view().panes[1].doc.text();
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().panes[1].doc.text(), before);
    // In the Text view it copies again.
    gui.app.run(Cmd::ShowView(ViewMode::Text), &gui.ctx);
    gui.settle();
    gui.app.run(Cmd::LastDiff, &gui.ctx);
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().panes[1].doc.text(), of(2, 1));
}

/// A column is named also when the record on the left ends before it.
#[test]
fn a_value_after_the_end_of_the_record_on_the_left_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let [long, short] = ["id,v,w\n1,2,x\n", "id,v,w\n1,2\n"];
    for (name, left, right) in [
        ("outline_right_longer", short, long),
        ("outline_left_longer", long, short),
    ] {
        write(d, &[("a.csv", left), ("b.csv", right)]);
        let files = [d.join("a.csv"), d.join("b.csv")];
        let config = with_panels();
        let mut gui = Gui::with_config(name, config, compare(&files));
        gui.app.run(Cmd::ShowView(ViewMode::Table), &gui.ctx);
        gui.settle();
        text_view_mut(&mut gui).set_table_match(TableMatch {
            header: true,
            keys: vec![KeyColumn::Name("id".into())],
            ..Default::default()
        });
        gui.settle();
        gui.app.run(Cmd::FirstDiff, &gui.ctx);
        gui.settle();
        let text = told(&gui);
        let row = text.lines().find(|l| l.starts_with("w = "));
        assert!(row.is_some_and(|l| l.contains('x')), "{name}: {text}");
    }
}

/// A word that nothing matches is corrected where it was typed, not in the files: Enter leaves the
/// keyboard in the field when there is no list to go to.
#[test]
fn a_word_that_nothing_matches_is_not_typed_into_the_files() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let of = |last: &str| format!("one\ntwo\nthree\nfour\n{last}\n");
    write(d, &[("l", &of("x")), ("r", &of("y"))]);
    let files = ["l", "r"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_no_match", with_panels(), compare(&files));
    text_view_mut(&mut gui).place_caret(1, (1, 2), false);
    gui.settle();
    assert_eq!(gui.text_view().cur_block, None);
    let of = |w: &&Widget| w.role == Role::TextInput && w.label == tr("outline.search");
    let at = gui
        .widgets
        .iter()
        .find(of)
        .expect("the field")
        .rect
        .center();
    gui.click_at(at);
    gui.type_text("qq");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.settle();
    gui.key(Modifiers::NONE, Key::Backspace);
    gui.type_text("z");
    assert_eq!(gui.app.tabs[0].panels.search, "qz");
    for pane in &gui.text_view().panes {
        assert!(!pane.doc.modified);
    }
}

/// A step after a value was copied goes on from there.
#[test]
fn a_step_after_a_copied_value_goes_on_from_there() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let of = |v: u32| {
        let members = (0..6).map(|n| format!("  \"k{n}\": {v}"));
        format!("{{\n{}\n}}\n", members.collect::<Vec<_>>().join(",\n"))
    };
    write(d, &[("l.json", &of(1)), ("r.json", &of(2))]);
    let files = ["l.json", "r.json"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_semantic_step", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    let at = |gui: &Gui| gui.text_view().diff_position();
    for _ in 0..3 {
        gui.app.run(Cmd::NextDiff, &gui.ctx);
    }
    assert_eq!(at(&gui), (Some(2), 6));
    let text = of(2).replace("\"k2\": 2", "\"k2\": 1");
    text_view_mut(&mut gui).replace_source(1, text);
    gui.settle();
    assert_eq!(at(&gui), (None, 5));
    gui.app.run(Cmd::NextDiff, &gui.ctx);
    assert_eq!(at(&gui), (Some(2), 5));
    // The same change is still selected when something else is done to the file.
    let text = of(2)
        .replace("\"k2\": 2", "\"k2\": 1")
        .replace("{\n", "{\n\n");
    text_view_mut(&mut gui).replace_source(1, text);
    gui.settle();
    assert_eq!(at(&gui), (Some(2), 5));
    // A step taken before the new report is there keeps its change.
    let text = of(2).replace("\"k2\": 2", "\"k2\": 1");
    let text = text.replace("\"k3\": 2", "\"k3\": 1");
    text_view_mut(&mut gui).replace_source(1, text);
    gui.app.run(Cmd::NextDiff, &gui.ctx);
    gui.settle();
    assert_eq!(at(&gui), (Some(2), 4));
    gui.app.run(Cmd::NextDiff, &gui.ctx);
    assert_eq!(at(&gui), (Some(3), 4));
}

/// A change taken into the middle file is still selected as one of the other side, and the next
/// step goes on from it. So it does when the changes before it are gone, too.
#[test]
fn a_step_goes_on_after_a_side_was_taken_or_several_changes_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let of = |values: [u32; 6]| {
        let members = values.iter().zip("abcdef".chars());
        let members = members.map(|(value, name)| format!("  \"{name}\": {value}"));
        format!("{{\n{}\n}}\n", members.collect::<Vec<_>>().join(",\n"))
    };
    let (none, all) = (of([0; 6]), of([1; 6]));
    write(d, &[("l.json", &all), ("b.json", &none), ("r.json", &none)]);
    let at = |gui: &Gui| gui.text_view().diff_position();
    let step = |gui: &mut Gui| {
        gui.app.run(Cmd::NextDiff, &gui.ctx);
        at(gui)
    };
    let start = |name: &'static str, files: &[&str]| {
        let files: Vec<_> = files.iter().map(|f| d.join(f)).collect();
        let mut gui = Gui::with_config(name, with_panels(), compare(&files));
        gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
        gui.settle();
        gui
    };
    let mut gui = start("outline_semantic_taken", &["l.json", "b.json", "r.json"]);
    assert_eq!(step(&mut gui), (Some(0), 6));
    text_view_mut(&mut gui).replace_source(1, of([1, 0, 0, 0, 0, 0]));
    gui.settle();
    assert_eq!(at(&gui), (Some(0), 6));
    assert_eq!(step(&mut gui), (Some(1), 6));

    let mut gui = start("outline_semantic_gone", &["l.json", "r.json"]);
    for _ in 0..3 {
        step(&mut gui);
    }
    assert_eq!(at(&gui), (Some(2), 6));
    // The selected one and those before it, then another one.
    text_view_mut(&mut gui).replace_source(1, of([1, 1, 1, 0, 0, 0]));
    gui.settle();
    assert_eq!(at(&gui), (None, 3));
    assert_eq!(step(&mut gui), (Some(0), 3));
    assert_eq!(step(&mut gui), (Some(1), 3));
    text_view_mut(&mut gui).replace_source(1, of([1, 1, 1, 0, 1, 0]));
    gui.settle();
    assert_eq!(at(&gui), (None, 2));
    text_view_mut(&mut gui).replace_source(1, of([1, 1, 1, 1, 1, 0]));
    gui.settle();
    assert_eq!(step(&mut gui), (Some(0), 1));
}

/// When a new element of a list is copied, the next one has its path, and is the next change.
#[test]
fn a_step_after_a_copied_element_does_not_skip_the_next_one() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let of = |ids: &[u32]| {
        let items = ids.iter().map(|n| format!("  {{\"id\": {n}}}"));
        let items = items.collect::<Vec<_>>().join(",\n");
        format!("{{\"u\": [\n{items}\n]}}\n")
    };
    write(
        d,
        &[("l.json", &of(&[1, 9])), ("r.json", &of(&[1, 2, 3, 4, 9]))],
    );
    let files = ["l.json", "r.json"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_semantic_element", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    gui.click(tr("analysis.array_key"));
    gui.type_text("id");
    gui.wait_until("the key", |gui| gui.shows(tr("analysis.paired_by_key")));
    let at = |gui: &Gui| gui.text_view().diff_position();
    gui.app.run(Cmd::NextDiff, &gui.ctx);
    assert_eq!(at(&gui), (Some(0), 3));
    text_view_mut(&mut gui).replace_source(1, of(&[1, 3, 4, 9]));
    gui.settle();
    assert_eq!(at(&gui), (None, 2));
    gui.app.run(Cmd::NextDiff, &gui.ctx);
    assert_eq!(at(&gui), (Some(0), 2));
}

/// In a list of more than ten, the next step after an element was copied is the one after it.
#[test]
fn a_step_in_a_long_list_goes_on_from_the_copied_element() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let of = |ids: &mut dyn Iterator<Item = u32>| {
        let items = ids.map(|n| format!("  \"pkg{n}\"")).collect::<Vec<_>>();
        format!("{{\"u\": [\n{}\n]}}\n", items.join(",\n"))
    };
    write(
        d,
        &[
            ("l.json", &of(&mut (1..=3))),
            ("r.json", &of(&mut (1..=15))),
        ],
    );
    let files = ["l.json", "r.json"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_semantic_long", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    let at = |gui: &Gui| gui.text_view().diff_position();
    for _ in 0..3 {
        gui.app.run(Cmd::NextDiff, &gui.ctx);
    }
    assert_eq!(at(&gui), (Some(2), 12));
    // `pkg6` is gone, and `pkg7` is where it was.
    text_view_mut(&mut gui).replace_source(1, of(&mut (1..=15).filter(|n| *n != 6)));
    gui.settle();
    assert_eq!(at(&gui), (None, 11));
    gui.app.run(Cmd::NextDiff, &gui.ctx);
    assert_eq!(at(&gui), (Some(2), 11));
    gui.app.run(Cmd::PrevDiff, &gui.ctx);
    assert_eq!(at(&gui), (Some(1), 11));
}

/// An element that was removed is copied back, and those after it move down: the next step does not
/// go back to one of them, though the same changed in all of them.
#[test]
fn a_step_after_an_element_is_back_does_not_repeat_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let of = |ids: &[u32], on: &dyn Fn(u32) -> bool| {
        let items = ids
            .iter()
            .map(|n| format!("  {{\"id\": {n}, \"on\": {}}}", on(*n)));
        let items = items.collect::<Vec<_>>().join(",\n");
        format!("{{\"u\": [\n{items}\n]}}\n")
    };
    let all = [1, 2, 3, 4, 5];
    write(
        d,
        &[
            ("l.json", &of(&all, &|_| false)),
            ("r.json", &of(&[1, 3, 4, 5], &|_| true)),
        ],
    );
    let files = ["l.json", "r.json"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_semantic_back", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    gui.click(tr("analysis.array_key"));
    gui.type_text("id");
    gui.wait_until("the key", |gui| gui.shows(tr("analysis.paired_by_key")));
    let at = |gui: &Gui| gui.text_view().diff_position();
    for _ in 0..5 {
        gui.app.run(Cmd::NextDiff, &gui.ctx);
    }
    assert_eq!(at(&gui), (Some(4), 5));
    text_view_mut(&mut gui).replace_source(1, of(&all, &|n| n != 2));
    gui.settle();
    assert_eq!(at(&gui), (None, 4));
    gui.app.run(Cmd::NextDiff, &gui.ctx);
    assert_eq!(at(&gui), (None, 4));
    gui.app.run(Cmd::PrevDiff, &gui.ctx);
    assert_eq!(at(&gui), (Some(3), 4));
}

/// Files that are no data any more, as under another name, are shown and stepped through as text.
#[test]
fn files_saved_under_a_name_of_no_format_are_text_again() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("l.yaml", "a: 1\nb: 1\n"), ("r.yaml", "a: 2\nb: 1\n")]);
    let files = ["l.yaml", "r.yaml"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_semantic_name", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().view_mode(), ViewMode::Semantic);
    for pane in &mut text_view_mut(&mut gui).panes {
        pane.doc.path = pane.doc.path.take().map(|p| p.with_extension("txt"));
    }
    gui.settle();
    assert_eq!(gui.text_view().view_mode(), ViewMode::Text);
    gui.app.run(Cmd::NextDiff, &gui.ctx);
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().panes[1].doc.text(), "a: 1\nb: 1\n");
}

/// Files that the Semantic view cannot read are not called identical.
#[test]
fn a_file_with_a_mistake_is_not_the_same_in_the_semantic_view() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let files = [("l.json", "{\"a\": 1}\n"), ("r.json", "{\"a\": \n")];
    write(d, &files);
    let files = files.map(|(name, _)| d.join(name));
    let mut gui = Gui::with_config("outline_semantic_error", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().outcome(), Outcome::Error);
    let listed = listed(&gui);
    assert!(listed[0].starts_with(tr("status.error")), "{listed:?}");
    // There is nothing to step through, so a step leaves the file.
    let view = gui.text_view();
    assert!(view.view_failed() && !view.difference_navigation_available());
}

/// The next conflict is in the next file when this one cannot be shown.
#[test]
fn the_next_conflict_leaves_a_file_with_a_mistake() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    for (side, value) in [("l", 1), ("m", 2), ("r", 3)] {
        let good = format!("{{\"a\": {value}}}\n");
        let bad = format!("{{\"a\": {value}\n");
        let names = ["a.json", "b.json"].map(|name| format!("{side}/{name}"));
        write(d, &[(&*names[0], &*bad), (&*names[1], &*good)]);
    }
    let roots = ["l", "m", "r"].map(|side| d.join(side));
    let mut gui = Gui::with_config("outline_next_conflict", config(), compare_folders(&roots));
    gui.click("a.json");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.settle();
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    assert!(gui.text_view().view_failed());
    let shown = |gui: &Gui, name: &str| gui.text_view().titles()[0].contains(name);
    assert!(shown(&gui, "a.json"));
    gui.key(ALT, Key::PageDown);
    gui.settle();
    assert!(shown(&gui, "b.json"), "{:?}", gui.text_view().titles());
}

/// Where there is no result and none is to come, the Outline says why.
#[test]
fn the_outline_tells_why_there_is_nothing_to_list() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let files = [("l.xml", "<a><b>1</b></a>\n"), ("r.xml", "<a><b>1</a>\n")];
    write(d, &files);
    let files = files.map(|(name, _)| d.join(name));
    let mut gui = Gui::with_config("outline_tree_error", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Tree), &gui.ctx);
    gui.settle();
    let first = listed(&gui).first().cloned().unwrap_or_default();
    assert!(first.starts_with(tr("status.error")), "{first:?}");
    assert!(!gui.shows(tr("msg.comparing")));

    write(d, &[("a.log", "1\n"), ("b.log", "2\n")]);
    let files = ["a.log", "b.log"].map(|f| d.join(f));
    let config = Config {
        large_files: large_file::Mode::Always,
        ..with_panels()
    };
    let mut gui = Gui::with_config("outline_large_stopped", config, compare(&files));
    gui.settle();
    assert_eq!(listed(&gui).len(), 1);
    let _go = large_view(&mut gui, 0).compare_slowly();
    gui.frames(3);
    assert!(gui.shows(tr("msg.comparing")));
    large_view(&mut gui, 0).cancel();
    gui.settle();
    assert_eq!(listed(&gui), [tr("large.stopped")]);
}

/// The list gets the keyboard once it is there, unless the user went elsewhere meanwhile.
#[test]
fn the_outline_leaves_the_keyboard_to_what_was_clicked_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let bytes = "\0".repeat(4096);
    write(d, &[("a", &*bytes), ("b", &bytes.replacen('\0', "1", 1))]);
    let files = ["a", "b"].map(|f| d.join(f));
    for (name, elsewhere) in [("outline_keys_wait", false), ("outline_keys_left", true)] {
        let config = Config {
            large_files: large_file::Mode::Always,
            ..config()
        };
        let mut gui = Gui::with_config(name, config, compare(&files));
        gui.settle();
        let go = large_view(&mut gui, 0).compare_slowly();
        gui.app.run(Cmd::ToggleOutline, &gui.ctx);
        gui.frames(3);
        assert!(gui.shows(tr("msg.comparing")));
        if elsewhere {
            let pos = egui::pos2(gui.screen.x * 0.7, gui.screen.y * 0.5);
            gui.events.push(Event::PointerMoved(pos));
            for pressed in [true, false] {
                gui.events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
                gui.frame();
            }
        }
        go.send(()).unwrap();
        gui.settle();
        gui.key(Modifiers::NONE, Key::ArrowDown);
        gui.settle();
        let place = large_view(&mut gui, 0).place();
        assert_eq!(place.is_none(), elsewhere, "{name}: {place:?}");
    }
}

/// Lines selected before a difference is chosen are not copied with it.
#[test]
fn a_difference_chosen_in_the_outline_is_copied_alone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let of = |a: &str, b: &str| format!("{a}\n1\n2\n3\n4\n5\n{b}\n");
    write(d, &[("l", &of("a", "b")), ("r", &of("x", "y"))]);
    let files = ["l", "r"].map(|f| d.join(f));
    let mut gui = Gui::with_config("outline_copy_alone", with_panels(), compare(&files));
    let view = text_view_mut(&mut gui);
    (view.sel_anchor, view.cursor_row) = (Some(0), Some(2));
    pick(&mut gui, "y");
    assert_eq!(gui.text_view().selection(), None);
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().panes[1].doc.text(), of("x", "b"));
}

/// Escape and Enter are for the field that the words are typed in, not for the comparison.
#[test]
fn keys_in_the_search_of_the_outline_stay_there() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let files = [
        ("l/a.txt", "1"),
        ("r/a.txt", "2"),
        ("l/b.txt", "1"),
        ("r/b.txt", "2"),
    ];
    write(d, &files);
    let open = compare_folders(&[d.join("l"), d.join("r")]);
    let mut gui = Gui::with_config("outline_search_keys", with_panels(), open);
    pick(&mut gui, "a.txt");
    let field = |gui: &Gui| {
        let of = |w: &&Widget| w.role == Role::TextInput && w.label == tr("outline.search");
        gui.widgets
            .iter()
            .find(of)
            .expect("the field")
            .rect
            .center()
    };
    let at = field(&gui);
    gui.click_at(at);
    gui.type_text("b");
    assert!(listed(&gui).last().unwrap().starts_with("b.txt"));
    gui.key(Modifiers::NONE, Key::Enter);
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 1, "Enter opened a file");
    let row = gui.focus.clone().unwrap().label;
    assert!(
        row.starts_with(tr("outline.title")),
        "the list has the keyboard: {row}"
    );
    let at = field(&gui);
    gui.click_at(at);
    gui.key(Modifiers::NONE, Key::Escape);
    assert_eq!(gui.app.tabs[0].panels.search, "");
    assert_eq!(gui.focus.clone().unwrap().label, tr("outline.search"));
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui
        .focus
        .as_ref()
        .is_none_or(|w| w.label != tr("outline.search")));
    assert_eq!(gui.app.tabs.len(), 1, "Escape closed the comparison");
}

#[test]
fn a_profile_changes_what_the_outline_lists() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let profile = r#"{"version": 1, "ignore": ["$.stamp"], "schema": {"file": "s.json"},
        "tolerances": [{"path": "$.limit", "absolute": 0.5, "relative": 0.07}]}"#;
    write(
        d,
        &[
            ("a.json", r#"{"stamp": 1, "limit": 10}"#),
            ("b.json", r#"{"stamp": 2, "limit": 12}"#),
            ("p.json", profile),
            ("s.json", r#"{"properties": {"limit": {"maximum": 11}}}"#),
        ],
    );
    let files = [d.join("a.json"), d.join("b.json")];
    let mut gui = Gui::with_config("outline_profile", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Semantic), &gui.ctx);
    gui.settle();
    pick(&mut gui, "stamp");
    let loaded = Profile::load(&d.join("p.json")).unwrap();
    gui.app.cfg.diff.semantic = Some(Box::new(loaded));
    gui.settle();
    let lines = listed(&gui);
    assert_eq!(lines[0].split(" | ").next(), Some("limit"), "{lines:?}");
    assert!(lines
        .iter()
        .any(|l| l.contains("stamp") && l.contains(tr("analysis.ignored_path"))));
    assert_eq!(gui.app.tabs[0].panels.counts_of(Only::Ignored), 1);
    // What was selected is gone, and nothing else took its place.
    assert_eq!(told(&gui), "");
    pick(&mut gui, "limit");
    let text = told(&gui);
    assert!(text.contains("profile with 2 rules"), "{text}");
    let rule = "* Path rule $.limit: Tolerance ±0.5, ±7%";
    assert!(text.contains(rule), "{text}");
    assert!(text.contains("* Schema, Right: $[\"limit\"]"), "{text}");
}

#[test]
fn folders_list_what_differs_whatever_the_list_hides() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("l/same.txt", "x\n"),
            ("r/same.txt", "x\n"),
            ("l/sub/a.txt", "one\n"),
            ("r/sub/a.txt", "two\n"),
            ("l/gone.txt", "x\n"),
            ("r/new.txt", "xyz\n"),
        ],
    );
    let folders = compare_folders(&[d.join("l"), d.join("r")]);
    let mut gui = Gui::with_config("outline_folder", with_panels(), folders);
    let names: Vec<String> = listed(&gui)
        .iter()
        .map(|l| l.split(" | ").next().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["sub", "  a.txt", "gone.txt", "new.txt"]);
    pick(&mut gui, "a.txt");
    let text = told(&gui);
    assert!(
        text.contains("Path: sub/a.txt") || text.contains(r"Path: sub\a.txt"),
        "{text}"
    );
    assert!(text.contains("* Compared by: Full contents"), "{text}");
    let folder = |gui: &Gui| match &gui.app.tabs[0].content {
        Content::Folder(v) => v.cursor_position().map(|p| p.0),
        _ => None,
    };
    assert!(folder(&gui).is_some_and(|p| p.ends_with("a.txt")));
    press(&mut gui, Cmd::ToggleInspector);
    let row = gui.widgets.iter().rev().find(|w| w.label == "new.txt");
    let at = row.expect("a row").rect.center();
    right_click_at(&mut gui, at);
    gui.click(tr("cmd.explain_difference"));
    gui.settle();
    assert!(gui.shows(tr("inspector.close")) && told(&gui).contains("new.txt"));
    // Hidden in the list: it says so, and the list stays where it was.
    gui.app.cfg.show_unique[0] = false;
    gui.settle();
    pick(&mut gui, "gone.txt");
    let hidden = trf("outline.hidden", &[("name", "gone.txt".into())]);
    assert!(
        gui.app.tabs[0].status_line().contains(&hidden),
        "{}",
        gui.describe()
    );
    // Reviewing: what is left to do has a filter of its own.
    gui.app.cfg.show_unique[0] = true;
    gui.settle();
    pick(&mut gui, "new.txt");
    gui.click(tr("cmd.review_comment"));
    gui.settle();
    assert_eq!(gui.app.tabs[0].panels.counts_of(Only::Unreviewed), 3);
}

#[test]
fn programs_list_their_sections_and_symbols() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let files = [
        samples.join("left/firmware/board.elf"),
        samples.join("right/firmware/board.elf"),
    ];
    let mut request = compare(&files);
    request.as_mut().unwrap().kind = Some(FileKind::Binary);
    let mut gui = Gui::with_config("outline_program", with_panels(), request);
    gui.wait_until("the sections", |gui| {
        listed(gui).iter().any(|l| l == tr("outline.sections"))
    });
    let lines = listed(&gui);
    assert!(
        lines.iter().any(|l| l.starts_with("  .text | +60 B")),
        "{lines:#?}"
    );
    let main = lines
        .iter()
        .position(|l| l.trim_start().starts_with("main | 0x8"));
    assert!(main.is_some(), "{lines:#?}");
    pick(&mut gui, "main");
    let text = told(&gui);
    assert!(
        text.contains("Name: main") && text.contains(".text"),
        "{text}"
    );
    // The cursor is on its first byte, in the section the symbol table says it is in.
    let Content::Binary(v) = &gui.app.tabs[0].content else {
        panic!("not a binary compare")
    };
    assert_eq!(v.cursor, Some(0x107c));
    // A section and what is first in it are at one place, and the keyboard goes past both.
    let keyboard = |gui: &Gui| gui.focus.clone().unwrap().label;
    gui.key(Modifiers::NONE, Key::Home);
    for line in &lines[1..] {
        gui.key(Modifiers::NONE, Key::ArrowDown);
        let name = line.split(" | ").next().unwrap().trim();
        assert!(keyboard(&gui).ends_with(name), "{line}: {}", keyboard(&gui));
    }
    // A byte that differs says which section it is in.
    let place = lines.iter().find(|l| l.contains("0x0000100E")).unwrap();
    assert!(place.contains(".text"), "{place}");
    // Each item of one place tells of itself: the section, not what is first in it.
    let first = lines.iter().position(|l| l.starts_with("  .text")).unwrap() + 1;
    let first = lines[first].split(" | ").next().unwrap().trim().to_owned();
    gui.key(Modifiers::NONE, Key::Home);
    gui.settle();
    pick(&mut gui, ".text");
    assert!(told(&gui).contains("Name: .text"), "{}", told(&gui));
    pick(&mut gui, &first);
    let text = told(&gui);
    assert!(text.contains(&format!("Name: {first}")), "{text}");
}

/// The small program of the samples opens as bytes, and lists the function that is new, as
/// `samples/README.md` says: as a program for Windows, its object file and a program for macOS.
#[test]
fn programs_of_other_systems_list_what_was_added() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    for (name, added) in [
        ("units.exe", "to_kpa"),
        ("units.obj", "to_kpa"),
        ("units", "_to_kpa"),
    ] {
        let files = ["left", "right"].map(|side| samples.join(side).join("programs").join(name));
        let mut gui = Gui::with_config("outline_systems", with_panels(), compare(&files));
        assert!(
            matches!(gui.app.tabs[0].content, Content::Binary(_)),
            "{name}"
        );
        gui.wait_until("the sections", |gui| {
            listed(gui).iter().any(|l| l == tr("outline.sections"))
        });
        let lines = listed(&gui);
        let named = |name: &str| {
            let mut names = lines.iter().map(|l| l.split(" | ").next().unwrap().trim());
            names.any(|l| l == name)
        };
        assert!(named(added), "{name}: {lines:#?}");
        assert!(!named("puts") && !named("to_psi"), "{name}: {lines:#?}");
    }
}

/// What was added stands only in the right file, which is then the side shown and edited. The
/// sections of an edited program are listed again once it is saved.
#[test]
fn added_symbols_lead_into_the_right_file_and_saving_lists_the_sections_again() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let dir = tempfile::tempdir().unwrap();
    let files = ["left", "right"].map(|side| {
        let to = dir.path().join(format!("{side}.elf"));
        std::fs::copy(samples.join(side).join("firmware/board.elf"), &to).unwrap();
        to
    });
    let mut request = compare(&files);
    request.as_mut().unwrap().kind = Some(FileKind::Binary);
    let mut gui = Gui::with_config("outline_program_saved", with_panels(), request);
    let sections = |gui: &Gui| listed(gui).iter().any(|l| l == tr("outline.sections"));
    gui.wait_until("the sections", sections);
    let Content::Binary(v) = &mut gui.app.tabs[0].content else {
        panic!("not a binary compare")
    };
    let added = v.added_symbol().expect("a symbol that was added");
    v.pane = Some(0);
    v.go_to_place(added);
    assert_eq!((v.scroll_side, v.pane), (Some(1), Some(1)));

    // The last byte is not of a section.
    let end = v.data[0].len();
    v.pane = Some(0);
    v.move_cursor(end);
    v.type_char('0');
    v.type_char('0');
    gui.settle();
    assert!(!sections(&gui), "{:#?}", listed(&gui));
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.wait_until("the sections again", sections);
}

/// Pages loaded again are other pages, also when as much of them differs as before.
#[test]
fn an_outline_follows_pages_that_are_loaded_again() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let page = |word: &str| format!("<html><body><h1>Title</h1><p>{word}</p></body></html>\n");
    write(d, &[("a.html", &page("one")), ("b.html", &page("two"))]);
    let open = compare(&[d.join("a.html"), d.join("b.html")]);
    let mut gui = Gui::with_config("outline_pages", with_panels(), open);
    let has = |word: &'static str| move |gui: &Gui| listed(gui).iter().any(|l| l.contains(word));
    gui.wait_until("the pages", has("two"));
    write(d, &[("b.html", &page("six"))]);
    gui.app.run(Cmd::Refresh, &gui.ctx);
    gui.wait_until("the pages as they are now", has("six"));
    assert!(!has("two")(&gui), "{:#?}", listed(&gui));
}

/// The records of a workbook are counted in the sheet they are in.
#[test]
fn records_of_a_workbook_are_counted_by_sheet() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let files = ["left/docs/budget.xlsx", "right/docs/budget.xlsx"].map(|f| samples.join(f));
    let mut gui = Gui::with_config("outline_sheets", with_panels(), compare(&files));
    gui.app.run(Cmd::ShowView(ViewMode::Table), &gui.ctx);
    gui.settle();
    let lines = listed(&gui);
    let sheet = lines.iter().position(|l| l == "Sheet Expenses").unwrap();
    assert_eq!(lines[1], "  Record 4 | B");
    assert_eq!(lines[sheet + 1], "  Record 5 | E, F");
}

#[test]
fn images_and_all_differences_are_listed_too() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let mut picture = image::RgbaImage::from_pixel(64, 64, image::Rgba([255; 4]));
    picture.save(d.join("a.png")).unwrap();
    for (x, y) in (10..20).flat_map(|x| (10..18).map(move |y| (x, y))) {
        // Within its edge, a little.
        let edge = x == 10 || x == 19 || y == 10 || y == 17;
        let light = if edge { 0 } else { 235 };
        picture.put_pixel(x, y, image::Rgba([255, light, light, 255]));
    }
    picture.save(d.join("b.png")).unwrap();
    let files = [d.join("a.png"), d.join("b.png")];
    let mut gui = Gui::with_config("outline_image", with_panels(), compare(&files));
    assert_eq!(listed(&gui), ["Region 1 | 10×8 @ 10, 10"]);
    pick(&mut gui, "Region 1");
    assert!(
        told(&gui).contains("* 80 pixels differ, 100.0% of the region"),
        "{}",
        told(&gui)
    );
    assert!(
        told(&gui).contains("Largest color difference: 255 of 255"),
        "{}",
        told(&gui)
    );
    // With another threshold the region is as large, but fewer pixels of it differ.
    let cfg = Config {
        image_threshold: 40,
        ..gui.app.cfg.clone()
    };
    match &mut gui.app.tabs[0].content {
        Content::Image(v) => v.apply_settings(&cfg),
        _ => panic!("not an image compare"),
    }
    gui.settle();
    assert_eq!(listed(&gui), ["Region 1 | 10×8 @ 10, 10"]);
    pick(&mut gui, "Region 1");
    assert!(told(&gui).contains("* 32 pixels differ"), "{}", told(&gui));

    write(
        d,
        &[
            (
                "l/a.txt",
                "one\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\ntwo\n",
            ),
            (
                "r/a.txt",
                "ONE\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\nTWO\n",
            ),
            ("l/b.txt", "x\n"),
            ("r/b.txt", "y\n"),
        ],
    );
    let folders = compare_folders(&[d.join("l"), d.join("r")]);
    let mut gui = Gui::with_config("outline_differences", with_panels(), folders);
    gui.app.run(Cmd::AllDiffs, &gui.ctx);
    gui.settle();
    assert_eq!(
        listed(&gui),
        [
            "a.txt",
            "  ONE | 1 ↔ 1",
            "  TWO | 9 ↔ 9",
            "b.txt",
            "  y | 1 ↔ 1"
        ]
    );
    pick(&mut gui, "TWO");
    let text = told(&gui);
    assert!(
        text.contains("Path: a.txt") && text.contains("Ignore case"),
        "{text}"
    );
    press(&mut gui, Cmd::NextDiff);
    assert!(told(&gui).contains("Path: b.txt"), "{}", told(&gui));
}

#[test]
fn each_kind_of_comparison_keeps_its_own_panels_and_a_workspace_keeps_them_all() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    std::fs::write(d.join("a.bin"), [0u8, 1, 2, 255]).unwrap();
    std::fs::write(d.join("b.bin"), [0u8, 9, 2, 255]).unwrap();
    let open = compare(&[d.join("a.txt"), d.join("b.txt")]);
    let mut gui = Gui::start("outline_layouts", open);
    press(&mut gui, Cmd::ToggleOutline);
    assert!(gui.shows(tr("outline.close")));
    gui.drop_files(&[d.join("a.bin"), d.join("b.bin")]);
    assert_eq!(gui.app.tabs.len(), 2);
    assert!(
        !gui.shows(tr("outline.close")),
        "the binary compare has none open"
    );
    press(&mut gui, Cmd::ToggleInspector);
    gui.click(tr("inspector.to_bottom"));
    gui.settle();
    assert!(gui.app.cfg.panels["binary"].inspector_below);
    assert!(gui.app.cfg.panels["text"].outline && !gui.app.cfg.panels["text"].inspector);
    // Back in the first tab, its list is as it was, and so is its place.
    gui.app.activate_tab(0);
    gui.settle();
    assert!(gui.shows(tr("outline.close")) && !gui.shows(tr("inspector.close")));

    gui.app.save_workspace("Panels".into(), &gui.ctx);
    let saved = gui.app.cfg.workspaces[0].panels.clone();
    assert!(saved["text"].sizes[0] >= 200.0, "{saved:?}");
    gui.app.run(Cmd::ResetPanels, &gui.ctx);
    gui.settle();
    assert!(gui.app.cfg.panels.is_empty());
    assert!(!gui.shows(tr("outline.close")));
    gui.app.run(Cmd::OpenWorkspace(0), &gui.ctx);
    gui.settle();
    assert!(gui.app.cfg.panels["text"].outline);
    assert!(gui.app.cfg.panels["binary"].inspector_below);
    // Written to the settings and read back, the layouts are the same.
    let text = serde_json::to_string(&gui.app.cfg).unwrap();
    let read: Config = serde_json::from_str(&text).unwrap();
    assert_eq!(read.panels, gui.app.cfg.panels);
    assert_eq!(read.workspaces, gui.app.cfg.workspaces);
}

#[test]
fn the_keyboard_alone_opens_walks_and_folds_the_outline() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            (
                "a.md",
                "# One\n\nalpha\n\n## Two\n\nbeta\n\n# Three\n\ngamma\n",
            ),
            (
                "b.md",
                "# One\n\nALPHA\n\n## Two\n\nBETA\n\n# Three\n\nGAMMA\n",
            ),
        ],
    );
    let open = compare(&[d.join("a.md"), d.join("b.md")]);
    let mut gui = Gui::start("outline_keyboard", open);
    gui.app.run(Cmd::ShowView(ViewMode::Text), &gui.ctx);
    gui.settle();
    press(&mut gui, Cmd::ToggleOutline);
    assert_eq!(
        listed(&gui),
        [
            "One",
            "  ALPHA | 3 ↔ 3",
            "  Two",
            "    BETA | 7 ↔ 7",
            "Three",
            "  GAMMA | 11 ↔ 11"
        ]
    );
    assert_eq!(gui.focus.as_ref().map(|f| f.role), Some(Role::Tree));
    // Down through a heading to the first difference, which the comparison then shows.
    let current = |gui: &Gui| gui.focus.clone().unwrap().label;
    let before = current(&gui);
    gui.key(Modifiers::NONE, Key::Home);
    gui.key(Modifiers::NONE, Key::ArrowDown);
    assert!(
        current(&gui).ends_with("ALPHA"),
        "{before} → {}",
        current(&gui)
    );
    let b = gui.text_view().cur_block.unwrap();
    assert_eq!(gui.text_view().diff.blocks[b].ranges[1], 2..3);
    // Left goes to the heading above, and once more folds it.
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    assert!(current(&gui).ends_with("One"), "{}", current(&gui));
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    assert_eq!(listed(&gui).len(), 3, "{:?}", listed(&gui));
    gui.key(Modifiers::NONE, Key::ArrowRight);
    assert_eq!(listed(&gui).len(), 6);
    gui.key(Modifiers::NONE, Key::End);
    assert!(current(&gui).ends_with("GAMMA"), "{}", current(&gui));
    // Folded away or not, a step in the comparison shows where it went.
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    assert!(!listed(&gui).iter().any(|l| l.contains("BETA")) || listed(&gui).len() >= 5);
    press(&mut gui, Cmd::PrevDiff);
    assert!(
        listed(&gui).iter().any(|l| l.contains("BETA")),
        "{:?}",
        listed(&gui)
    );
    // Tab leaves the list again.
    gui.tab_to("another control", |w| w.role != Role::Tree);
}

#[test]
fn panels_lie_over_a_narrow_comparison_and_close_beside_them_or_with_escape() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\nTWO\n")]);
    let open = compare(&[d.join("a.txt"), d.join("b.txt")]);
    let mut gui = Gui::start("outline_narrow", open);
    let panes = |gui: &Gui| -> f32 {
        let panes = gui.widgets.iter().filter(|w| w.role == Role::Document);
        panes.map(|w| w.rect.width()).sum()
    };
    gui.screen = egui::vec2(640.0, 480.0);
    gui.frames(6);
    let all = panes(&gui);
    let cursor = gui.text_view().cursor_row;
    press(&mut gui, Cmd::ToggleOutline);
    gui.frames(6);
    assert!(gui.shows(tr("outline.close")));
    assert!(
        (panes(&gui) - all).abs() < 1.0,
        "the comparison keeps its width"
    );
    // Of the two, the one opened last has the room.
    press(&mut gui, Cmd::ToggleInspector);
    gui.frames(6);
    assert!(gui.shows(tr("inspector.close")) && !gui.shows(tr("outline.close")));
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.shows(tr("outline.close")) && !gui.shows(tr("inspector.close")));
    assert_eq!(
        gui.app.tabs.len(),
        1,
        "Escape closed the panel, not the tab"
    );
    // A click beside it closes it, and does nothing in the comparison.
    gui.click_at(egui::pos2(600.0, 300.0));
    gui.settle();
    assert!(!gui.shows(tr("outline.close")));
    assert_eq!(gui.text_view().cursor_row, cursor);
}

#[test]
fn the_panels_fit_in_every_language_size_and_theme() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let long = "a very long line of text ".repeat(20);
    write(
        d,
        &[
            ("a.txt", &format!("one\n{long}1\nthree\n\nfive\n")),
            ("b.txt", &format!("one\n{long}2\nthree\nfive\n")),
        ],
    );
    let sizes = [
        (egui::vec2(1280.0, 820.0), 1.0),
        (egui::vec2(1280.0, 820.0), 2.0),
        (egui::vec2(900.0, 640.0), 1.5),
        (egui::vec2(640.0, 400.0), 2.0),
    ];
    let mut found = Vec::new();
    for (i, language) in i18n::languages().iter().enumerate() {
        let mut cfg = with_panels();
        cfg.language = language.code.clone();
        cfg.theme = [ThemeMode::Light, ThemeMode::Dark][i % 2];
        cfg.high_contrast = i % 3 == 0;
        cfg.diff.ignore_blank_lines = true;
        // The largest letters the settings give.
        cfg.ui_font.size = if i % 2 == 0 { 0.0 } else { 18.0 };
        let files = compare(&[d.join("a.txt"), d.join("b.txt")]);
        let mut gui = Gui::with_config("outline_fit", cfg, files);
        press(&mut gui, Cmd::NextDiff);
        for (size, scale) in sizes {
            gui.screen = size;
            gui.ctx.set_pixels_per_point(scale);
            gui.frames(4);
            let view = format!("{} {}x{} at {scale}", language.code, size.x, size.y);
            // The panels alone: what is beside them has tests of its own.
            let title = [tr("inspector.close"), tr("outline.close")];
            for close in title.into_iter().filter(|t| gui.shows(t)) {
                let bar = gui.widget(close).rect;
                assert!(
                    bar.right() <= size.x && bar.left() >= 0.0,
                    "{view}: {bar:?}"
                );
            }
            let panel = |w: &&Widget| match w.role {
                Role::TreeItem | Role::Tree => false,
                _ => w.rect.right() <= 200.0 || w.rect.left() >= size.x - 240.0,
            };
            let wide = size.x >= 900.0;
            let controls = gui.controls.iter().filter(panel).filter(|_| wide);
            crowded_among(controls, size.x, &view, &mut found);
            unnamed_controls(&gui, &view, &mut found);
        }
    }
    i18n::set_language("en");
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_very_long_outline_is_made_once_and_drawn_in_parts() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let side = |changed: &str| -> String {
        (0..60_000)
            .map(|i| match i % 2 {
                0 => format!("same line {i}\n"),
                _ => format!("{changed} {i}\n"),
            })
            .collect()
    };
    write(d, &[("a.txt", &side("old")), ("b.txt", &side("new"))]);
    let files = [d.join("a.txt"), d.join("b.txt")];
    let mut gui = Gui::with_config("outline_long", with_panels(), compare(&files));
    assert_eq!(gui.app.tabs[0].panels.counts_of(Only::Changed), 30_000);
    let rows = gui.widgets.iter().filter(|w| w.role == Role::TreeItem);
    assert!(rows.count() < 60, "only the lines in sight are drawn");
    press(&mut gui, Cmd::LastDiff);
    assert!(told(&gui).contains("Line: 60000 ↔ 60000"), "{}", told(&gui));
    assert!(gui.shows_text("new 59999"));
    let made = gui.app.tabs[0].panels.made();
    // The quickest of them: what else the machine does at the time holds up some.
    let frames = (0..20).map(|_| {
        let start = Instant::now();
        gui.frames(1);
        start.elapsed()
    });
    let drawn = frames.min().unwrap();
    assert_eq!(
        gui.app.tabs[0].panels.made(),
        made,
        "not made again to be drawn"
    );
    // Generous: a debug build on a busy machine. Making the list takes much longer.
    assert!(drawn < Duration::from_millis(150), "a frame took {drawn:?}");
}

#[test]
fn tabs_keep_their_selection_and_a_reload_drops_what_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let text = |changed: &dyn Fn(usize) -> bool| -> String {
        (0..400)
            .map(|i| match changed(i) {
                true => format!("new {i}\n"),
                false => format!("line {i}\n"),
            })
            .collect()
    };
    let every = |i: usize| i.is_multiple_of(4);
    write(
        d,
        &[
            ("a.txt", &text(&|_| false)),
            ("b.txt", &text(&every)),
            ("c.txt", "one\n"),
            ("d.txt", "two\n"),
        ],
    );
    let open = compare(&[d.join("a.txt"), d.join("b.txt")]);
    let mut gui = Gui::with_config("outline_tabs", with_panels(), open);
    gui.app.tabs[0].panels.search = "new 39".into();
    gui.frames(3);
    pick(&mut gui, "new 396");
    let block = gui.text_view().cur_block;
    let sight = |gui: &Gui| -> Vec<String> {
        let rows = gui.widgets.iter().filter(|w| w.role == Role::TreeItem);
        rows.map(|w| w.label.clone()).collect()
    };
    let before = sight(&gui);
    gui.drop_files(&[d.join("c.txt"), d.join("d.txt")]);
    assert_eq!(listed(&gui), ["two | 1 ↔ 1"]);
    gui.app.activate_tab(0);
    gui.settle();
    assert_eq!(gui.text_view().cur_block, block);
    assert_eq!(sight(&gui), before, "the list is where it was");
    assert!(told(&gui).contains("1> new 396"), "{}", told(&gui));

    // On the disk the difference is gone, and with it what the inspector told of it.
    let gone = |i: usize| i.is_multiple_of(4) && i < 200;
    write(d, &[("b.txt", &text(&gone))]);
    touch_later(&d.join("b.txt"), 5);
    gui.app.run(Cmd::Refresh, &gui.ctx);
    gui.settle();
    assert_eq!(gui.app.tabs[0].panels.counts_of(Only::Changed), 50);
    assert!(!told(&gui).contains("396"), "{}", told(&gui));
    assert!(!listed(&gui).iter().any(|l| l.contains("396")));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}
