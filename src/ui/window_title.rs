//! The window title: one pure formatter for every platform, from the active tab, the kind of
//! compare, the names of its sides, the language and whether it has unsaved changes.
//!
//! Names are made safe to show in a window switcher or a screen share: a file is named by its
//! filename, with only as many of its parent folders as tell it apart from another side of the
//! same name; a URL by its host and last path segment, never its credentials, query or
//! fragment. Full absolute paths are never shown.

use crate::i18n::tr;

/// The application's name, the whole title when no compare is shown.
pub const APP_NAME: &str = "OxideMerge";

/// One side of a compare as the title sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    /// The file, folder or URL, as opened or saved to; `None` for an unnamed buffer.
    pub path: Option<String>,
    /// A label the side was given (a revision, a description), used where the names alone
    /// do not tell the sides apart, or as the name of a side with no path.
    pub label: Option<String>,
    /// The path is a temporary copy (a revision, a staged remote file): its folders say nothing
    /// about it, so only its filename is shown.
    pub temporary: bool,
}

impl Side {
    pub fn path(path: impl Into<String>) -> Self {
        Self {
            path: Some(path.into()),
            ..Default::default()
        }
    }
}

/// What the active tab shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    pub sides: Vec<Side>,
    /// For a three-way merge that writes to a named output: that output.
    pub merge_output: Option<String>,
    /// Any editable side has unsaved changes.
    pub unsaved: bool,
}

/// Everything the title depends on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TitleState {
    /// The active comparison, or `None` on the start page and with no tab open.
    pub comparison: Option<Comparison>,
    /// The workspace last opened or saved, shown when no comparison is.
    pub workspace: Option<String>,
}

/// The localized words of the title.
#[derive(Clone, Debug)]
pub struct Strings {
    /// `{title}` followed by the application's name.
    pub pattern: String,
    /// The name of a three-way merge, after its output.
    pub merge: String,
    /// The names of sides with no path or label: two sides, then three.
    pub left: String,
    pub middle: String,
    pub right: String,
}

impl Strings {
    /// The words in the interface's language.
    pub fn current() -> Self {
        Self {
            pattern: tr("window_title.pattern").to_string(),
            merge: tr("window_title.three_way_merge").to_string(),
            left: tr("side.left").to_string(),
            middle: tr("side.middle").to_string(),
            right: tr("side.right").to_string(),
        }
    }

    fn pane(&self, i: usize, n: usize) -> &str {
        match (i, n) {
            (0, _) => &self.left,
            (1, 3) => &self.middle,
            _ => &self.right,
        }
    }

    fn with_app(&self, title: &str) -> String {
        if self.pattern.contains("{title}") {
            self.pattern.replace("{title}", title)
        } else {
            format!("{title} — {APP_NAME}")
        }
    }
}

/// Names longer than this are shortened in the middle.
const MAX_NAME: usize = 60;
/// Parent folders added at most to tell sides of the same filename apart.
const MAX_PARENTS: usize = 3;

/// The window title for `state`.
pub fn format(state: &TitleState, s: &Strings) -> String {
    let Some(c) = state.comparison.as_ref().filter(|c| !c.sides.is_empty()) else {
        return match state.workspace.as_deref().map(str::trim) {
            Some(w) if !w.is_empty() => s.with_app(&shorten(&single_line(w))),
            _ => APP_NAME.to_string(),
        };
    };
    let core = match c.merge_output.as_deref().and_then(safe_name) {
        Some(out) => format!("{out} — {}", s.merge),
        None => side_names(&c.sides, s).join(" ↔ "),
    };
    let title = s.with_app(&core);
    if c.unsaved {
        format!("*{title}")
    } else {
        title
    }
}

/// The names of `sides`, each told apart from the others where it can be.
fn side_names(sides: &[Side], s: &Strings) -> Vec<String> {
    let n = sides.len();
    let parts: Vec<Option<Vec<String>>> = sides
        .iter()
        .map(|side| {
            side.path.as_deref().and_then(components).map(|mut c| {
                if side.temporary {
                    c.drain(..c.len().saturating_sub(1));
                }
                c
            })
        })
        .collect();
    let labels: Vec<Option<String>> = sides
        .iter()
        .map(|side| side.label.as_deref().and_then(safe_label))
        .collect();
    // How many trailing components each side shows: one, and more for sides whose names
    // match another's, until they differ or there are no more folders to add.
    let mut depth = vec![1usize; n];
    let suffix = |p: &[String], d: usize| p[p.len().saturating_sub(d)..].join("/");
    for _ in 0..MAX_PARENTS {
        let shown: Vec<Option<String>> = (0..n)
            .map(|i| parts[i].as_ref().map(|p| suffix(p, depth[i])))
            .collect();
        let mut grew = false;
        for i in 0..n {
            let (Some(p), Some(name)) = (&parts[i], &shown[i]) else {
                continue;
            };
            // A side grows while its name matches that of another side it can be told apart
            // from by folders: not the same path, and not a temporary copy, whose label does.
            let clash = (0..n).any(|j| {
                j != i
                    && shown[j].as_ref() == Some(name)
                    && !sides[j].temporary
                    && parts[j].as_ref() != Some(p)
            });
            if clash && !sides[i].temporary && depth[i] < p.len() {
                depth[i] += 1;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    let names: Vec<String> = (0..n)
        .map(|i| match (&parts[i], &labels[i]) {
            (Some(p), _) => shorten(&suffix(p, depth[i])),
            (None, Some(label)) => shorten(label),
            (None, None) => s.pane(i, n).to_string(),
        })
        .collect();
    // Sides still named alike are told apart by their labels, else by their panes.
    (0..n)
        .map(|i| {
            let clash = (0..n).any(|j| j != i && names[j] == names[i]);
            if !clash || parts[i].is_none() {
                return names[i].clone();
            }
            let label = labels[i]
                .as_ref()
                .filter(|l| (0..n).all(|j| j == i || labels[j].as_ref() != Some(*l)))
                .filter(|l| **l != names[i]);
            match label {
                Some(l) => format!("{} ({})", names[i], shorten(l)),
                None => format!("{} ({})", names[i], s.pane(i, n)),
            }
        })
        .collect()
}

/// The parts of `path` worth showing, outermost first: the folders and filename of a local
/// path, without its root or drive; the host and path segments of a URL, without its scheme,
/// credentials, port, query or fragment. `None` when nothing is left.
fn components(path: &str) -> Option<Vec<String>> {
    let path = single_line(path.trim());
    let parts: Vec<String> = if let Some((_, rest)) = path.split_once("://") {
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let (authority, tail) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit('@').next().unwrap_or_default();
        // An IPv6 host keeps its brackets; a port after them, or after a name, is left out.
        let host = match host.strip_prefix('[') {
            Some(v6) => format!("[{}]", v6.split(']').next().unwrap_or_default()),
            None => host.split(':').next().unwrap_or_default().to_string(),
        };
        std::iter::once(host)
            .chain(tail.split('/').map(str::to_string))
            .collect()
    } else {
        path.split(['/', '\\']).map(str::to_string).collect()
    };
    // A drive is left out only where it is one: first in a local path.
    let local = !path.contains("://");
    let parts: Vec<String> = parts
        .into_iter()
        .enumerate()
        .filter(|(i, p)| !p.is_empty() && p != "." && !(local && *i == 0 && is_drive(p)))
        .map(|(_, p)| p)
        .collect();
    (!parts.is_empty()).then_some(parts)
}

/// `C:`, as the first part of a Windows path.
fn is_drive(part: &str) -> bool {
    let b = part.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// The last part of `path`, as [`components`] reads it.
fn safe_name(path: &str) -> Option<String> {
    components(path)
        .and_then(|mut c| c.pop())
        .map(|n| shorten(&n))
}

/// A label made safe: a label that is a path or URL is named as one would be, and a path in
/// it (as in `file → /home/me/out.c`) by its filename alone.
fn safe_label(label: &str) -> Option<String> {
    let label = single_line(label.trim());
    if label.is_empty() {
        return None;
    }
    let looks_like_path = |w: &str| {
        w.contains("://")
            || w.starts_with('/')
            || w.starts_with('\\')
            || w.starts_with("~/")
            || w.get(..2)
                .is_some_and(|d| is_drive(d) && w[2..].starts_with(['\\', '/']))
    };
    let all: Vec<&str> = label.split(' ').collect();
    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let w = all[i];
        i += 1;
        if !looks_like_path(w) {
            words.push(w.to_string());
            continue;
        }
        // A path may have spaces in it: it goes on to the last word with a folder separator
        // before the next path (`/home/me/My Big Docs/a.c`).
        let run = all[i..]
            .iter()
            .position(|n| looks_like_path(n))
            .map_or(all.len(), |k| i + k);
        let end = (i..run)
            .rev()
            .find(|&k| all[k].contains(['/', '\\']))
            .map_or(i, |k| k + 1);
        words.push(safe_name(&all[i - 1..end].join(" ")).unwrap_or_default());
        i = end;
    }
    let label = words.join(" ").trim().to_string();
    (!label.is_empty()).then_some(label)
}

/// `text` on one line: a title has no room for more.
fn single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// `name`, shortened in the middle to [`MAX_NAME`] characters.
fn shorten(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= MAX_NAME {
        return name.to_string();
    }
    let keep = MAX_NAME - 1;
    let head = keep / 2;
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// The last title sent to a window, so that a title is sent only when it changes.
#[derive(Default)]
pub struct TitleCache {
    last: Option<String>,
}

impl TitleCache {
    /// `title`, when it differs from the one sent last; it then counts as sent.
    pub fn update(&mut self, title: String) -> Option<String> {
        if self.last.as_ref() == Some(&title) {
            return None;
        }
        self.last = Some(title.clone());
        Some(title)
    }

    pub fn last(&self) -> Option<&str> {
        self.last.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en() -> Strings {
        Strings {
            pattern: "{title} — OxideMerge".into(),
            merge: "Three-Way Merge".into(),
            left: "Left".into(),
            middle: "Middle".into(),
            right: "Right".into(),
        }
    }

    fn compare(paths: &[&str]) -> TitleState {
        TitleState {
            comparison: Some(Comparison {
                sides: paths.iter().map(|p| Side::path(*p)).collect(),
                ..Default::default()
            }),
            workspace: None,
        }
    }

    /// winit draws the title bar on GNOME with Wayland. The copy of its library in `vendor/` finds
    /// a font for the characters that GNOME's title font lacks: the arrow, and Chinese, Japanese
    /// and Korean names. An update of winit can bring back the original without an error.
    #[test]
    fn the_title_bar_is_drawn_by_the_patched_library() {
        let lock = include_str!("../../Cargo.lock").replace("\r\n", "\n");
        let entry = lock
            .split("[[package]]")
            .find(|p| p.contains("name = \"sctk-adwaita\""))
            .expect("sctk-adwaita in Cargo.lock");
        assert!(
            !entry.contains("source = ") && lock.matches("name = \"sctk-adwaita\"").count() == 1,
            "winit no longer uses vendor/sctk-adwaita: see \"Patched title bar library\" in \
             docs/development.md\n{entry}"
        );
    }

    #[test]
    fn titles_of_the_proposed_examples() {
        let unsaved = {
            let mut s = compare(&["/src/a/old.c", "/src/b/new.c"]);
            s.comparison.as_mut().unwrap().unsaved = true;
            s
        };
        let merge = TitleState {
            comparison: Some(Comparison {
                sides: vec![
                    Side::path("/w/ours/main.rs"),
                    Side::path("/w/base/main.rs"),
                    Side::path("/w/theirs/main.rs"),
                ],
                merge_output: Some("/w/out/main.rs".into()),
                unsaved: false,
            }),
            workspace: None,
        };
        let workspace = TitleState {
            comparison: None,
            workspace: Some("Firmware Review".into()),
        };
        let cases: &[(&str, TitleState, &str)] = &[
            ("start page", TitleState::default(), "OxideMerge"),
            (
                "two files",
                compare(&["/home/me/old.c", "/home/me/new.c"]),
                "old.c ↔ new.c — OxideMerge",
            ),
            (
                "same filename in different folders",
                compare(&["/home/me/old/main.rs", "/home/me/new/main.rs"]),
                "old/main.rs ↔ new/main.rs — OxideMerge",
            ),
            (
                "folders",
                compare(&["/home/me/src-old", "/home/me/src-new/"]),
                "src-old ↔ src-new — OxideMerge",
            ),
            (
                "three-way merge with a named output",
                merge,
                "main.rs — Three-Way Merge — OxideMerge",
            ),
            ("unsaved", unsaved, "*old.c ↔ new.c — OxideMerge"),
            (
                "workspace without a comparison",
                workspace,
                "Firmware Review — OxideMerge",
            ),
        ];
        for (what, state, want) in cases {
            assert_eq!(format(state, &en()), *want, "{what}");
        }
    }

    #[test]
    fn the_comparison_comes_before_the_workspace() {
        let mut s = compare(&["/a/x.txt", "/a/y.txt"]);
        s.workspace = Some("Review".into());
        assert_eq!(format(&s, &en()), "x.txt ↔ y.txt — OxideMerge");
    }

    #[test]
    fn identical_basenames_get_the_shortest_distinguishing_suffix() {
        let cases: &[(&[&str], &str)] = &[
            (
                &["/r/v1/src/lib.rs", "/r/v2/src/lib.rs"],
                "v1/src/lib.rs ↔ v2/src/lib.rs",
            ),
            (&["C:\\a\\x\\f.c", "D:\\b\\x\\f.c"], "a/x/f.c ↔ b/x/f.c"),
            (&["/a/f.c", "/b/f.c", "/c/f.c"], "a/f.c ↔ b/f.c ↔ c/f.c"),
            // Only the sides that clash grow.
            (&["/a/f.c", "/b/f.c", "/c/g.c"], "a/f.c ↔ b/f.c ↔ g.c"),
            // A file at the root next to one in a folder.
            (&["/f.c", "/x/f.c"], "f.c ↔ x/f.c"),
            // Too deep to tell apart within the parents allowed: the panes do.
            (
                &["/p/a/b/c/d/f.c", "/q/a/b/c/d/f.c"],
                "b/c/d/f.c (Left) ↔ b/c/d/f.c (Right)",
            ),
        ];
        for (paths, want) in cases {
            assert_eq!(
                format(&compare(paths), &en()),
                format!("{want} — OxideMerge"),
                "{paths:?}"
            );
        }
    }

    #[test]
    fn identical_inputs_are_named_by_their_panes() {
        assert_eq!(
            format(&compare(&["/a/f.c", "/a/f.c"]), &en()),
            "f.c (Left) ↔ f.c (Right) — OxideMerge"
        );
    }

    #[test]
    fn temporary_copies_are_told_apart_by_their_labels() {
        let s = TitleState {
            comparison: Some(Comparison {
                sides: vec![
                    Side {
                        path: Some("/tmp/.tmpAbC/main.rs".into()),
                        label: Some("main.rs @ HEAD~1".into()),
                        temporary: true,
                    },
                    Side::path("/home/me/project/main.rs"),
                ],
                ..Default::default()
            }),
            workspace: None,
        };
        assert_eq!(
            format(&s, &en()),
            "main.rs (main.rs @ HEAD~1) ↔ main.rs (Right) — OxideMerge"
        );
    }

    #[test]
    fn unnamed_buffers_take_their_label_or_pane_name() {
        let s = TitleState {
            comparison: Some(Comparison {
                sides: vec![
                    Side {
                        label: Some("Clipboard".into()),
                        ..Default::default()
                    },
                    Side::default(),
                    Side::default(),
                ],
                ..Default::default()
            }),
            workspace: None,
        };
        assert_eq!(format(&s, &en()), "Clipboard ↔ Middle ↔ Right — OxideMerge");
    }

    #[test]
    fn unicode_names_are_kept_whole() {
        assert_eq!(
            format(
                &compare(&["/資料/舊版/報告.md", "/資料/新版/報告.md"]),
                &en()
            ),
            "舊版/報告.md ↔ 新版/報告.md — OxideMerge"
        );
        assert_eq!(
            format(&compare(&["/x/Ünïcödé 🦀.rs", "/x/naïve.rs"]), &en()),
            "Ünïcödé 🦀.rs ↔ naïve.rs — OxideMerge"
        );
    }

    #[test]
    fn long_names_are_shortened_and_absolute_paths_never_shown() {
        let long = format!("/very/long/{}.txt", "n".repeat(200));
        let title = format(&compare(&[&long, "/b.txt"]), &en());
        assert!(!title.contains("/very/long"), "{title}");
        let first = title.split(" ↔ ").next().unwrap();
        assert_eq!(first.chars().count(), MAX_NAME);
        assert!(first.contains('…'));
    }

    #[test]
    fn urls_lose_credentials_query_and_fragment() {
        let title = format(
            &compare(&[
                "https://alice:s3cret@example.com:8443/docs/page.html?token=abc#top",
                "sftp://bob@[::1]:22/home/bob/page.html",
            ]),
            &en(),
        );
        assert_eq!(
            title, "docs/page.html ↔ bob/page.html — OxideMerge",
            "{title}"
        );
        for secret in ["alice", "s3cret", "token", "abc", "8443", "top"] {
            assert!(!title.contains(secret), "{secret} in {title}");
        }
        assert_eq!(
            format(
                &compare(&["https://example.com/?q=1", "https://example.org"]),
                &en()
            ),
            "example.com ↔ example.org — OxideMerge"
        );
    }

    #[test]
    fn labels_with_paths_show_only_filenames() {
        let s = TitleState {
            comparison: Some(Comparison {
                sides: vec![Side {
                    label: Some("merged → /home/me/secret/out.c".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            workspace: None,
        };
        assert_eq!(format(&s, &en()), "merged → out.c — OxideMerge");
    }

    #[test]
    fn paths_with_spaces_in_labels_show_only_filenames() {
        for (label, shown) in [
            ("merged → /home/me/My Docs/secret/out.c", "merged → out.c"),
            (
                "merged → /home/me/My Big Docs/out.c (HEAD)",
                "merged → out.c (HEAD)",
            ),
            (
                "C:\\Users\\me\\My Files\\a.txt vs /b/c d/e.txt",
                "a.txt vs e.txt",
            ),
            ("/a/My File.txt", "My File.txt"),
        ] {
            assert_eq!(safe_label(label).as_deref(), Some(shown), "{label}");
        }
    }

    #[test]
    fn only_a_leading_drive_is_left_out() {
        assert_eq!(
            components("/srv/a:/x.txt"),
            Some(vec!["srv".into(), "a:".into(), "x.txt".into()])
        );
        assert_eq!(
            components("C:\\a\\f.c"),
            Some(vec!["a".into(), "f.c".into()])
        );
        assert_eq!(
            components("https://h/c:/f"),
            Some(vec!["h".into(), "c:".into(), "f".into()])
        );
    }

    #[test]
    fn three_way_merge_without_an_output_names_its_sides() {
        assert_eq!(
            format(&compare(&["/a/ours.c", "/a/base.c", "/a/theirs.c"]), &en()),
            "ours.c ↔ base.c ↔ theirs.c — OxideMerge"
        );
    }

    #[test]
    fn localized_pattern_and_names_are_used() {
        let zh = Strings {
            pattern: "{title} — OxideMerge".into(),
            merge: "三向合併".into(),
            left: "左".into(),
            middle: "中".into(),
            right: "右".into(),
        };
        let s = TitleState {
            comparison: Some(Comparison {
                sides: vec![Side::default(), Side::default()],
                merge_output: None,
                unsaved: true,
            }),
            workspace: None,
        };
        assert_eq!(format(&s, &zh), "*左 ↔ 右 — OxideMerge");
        // A pattern that lost its placeholder still names the app.
        let broken = Strings {
            pattern: "OxideMerge".into(),
            ..en()
        };
        assert_eq!(
            format(&compare(&["/a.c", "/b.c"]), &broken),
            "a.c ↔ b.c — OxideMerge"
        );
    }

    #[test]
    fn control_characters_do_not_break_the_title() {
        let title = format(&compare(&["/a/x\ny.c", "/a/z.c"]), &en());
        assert_eq!(title, "x y.c ↔ z.c — OxideMerge");
    }

    #[test]
    fn the_cache_sends_only_changes() {
        let mut c = TitleCache::default();
        assert_eq!(c.update("a".into()).as_deref(), Some("a"));
        assert_eq!(c.update("a".into()), None);
        assert_eq!(c.update("*a".into()).as_deref(), Some("*a"));
        assert_eq!(c.update("a".into()).as_deref(), Some("a"));
        assert_eq!(c.last(), Some("a"));
    }

    #[test]
    fn every_language_has_a_title_pattern_with_its_placeholder() {
        for (code, text) in crate::i18n::embedded_tables() {
            let table: serde_json::Value = serde_json::from_str(text).unwrap();
            let pattern = table["window_title.pattern"]
                .as_str()
                .unwrap_or_else(|| panic!("{code}: window_title.pattern missing"));
            assert!(pattern.contains("{title}"), "{code}: {pattern}");
            assert!(pattern.contains(APP_NAME), "{code}: {pattern}");
            assert!(
                table["window_title.three_way_merge"].as_str().is_some(),
                "{code}: window_title.three_way_merge missing"
            );
        }
    }
}
