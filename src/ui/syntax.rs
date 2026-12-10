//! Syntax highlighting via syntect, computed on a background thread. The languages syntect
//! does not come with are defined in [`langs`].

mod langs;

use crate::ui::theme_file::{SyntaxColors, SYNTAX_KEYS};
use egui::Color32;
use std::ops::Range;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use syntect::easy::HighlightLines;
use syntect::highlighting::{
    Color, Highlighter as Styler, ScopeSelectors, StyleModifier, Theme, ThemeItem, ThemeSet,
};
use syntect::parsing::{Scope, SyntaxReference, SyntaxSet};

pub type LineSpans = Vec<(Range<usize>, Color32)>;

struct Highlighter {
    ss: SyntaxSet,
}

fn highlighter() -> &'static Highlighter {
    static H: OnceLock<Highlighter> = OnceLock::new();
    H.get_or_init(|| {
        let mut builder = SyntaxSet::load_defaults_newlines().into_builder();
        langs::add_to(&mut builder);
        Highlighter {
            ss: builder.build(),
        }
    })
}

/// syntect's light and dark themes, loaded apart from the syntaxes, which take much longer.
fn base_themes() -> &'static (Theme, Theme) {
    static T: OnceLock<(Theme, Theme)> = OnceLock::new();
    T.get_or_init(|| {
        let mut ts = ThemeSet::load_defaults();
        let mut light = ts.themes.remove("InspiredGitHub").unwrap_or_default();
        let mut dark = ts.themes.remove("base16-ocean.dark").unwrap_or_default();
        // Their colors are made for their own backgrounds: they are made readable on ours, the
        // text background and every line color, as the theme editor checks them.
        for (theme, is_dark) in [(&mut light, false), (&mut dark, true)] {
            let mut c = crate::ui::theme::custom_colors(is_dark, &Default::default());
            let diff: Vec<Color32> = crate::ui::theme_file::diff_slots(&mut c).map(|c| *c).into();
            // One set of solid backgrounds for every scope of this appearance.
            let backs = crate::ui::theme_contrast::syntax_backs(&diff);
            for item in &mut theme.scopes {
                if let Some(fg) = &mut item.style.foreground {
                    let c = Color32::from_rgba_unmultiplied(fg.r, fg.g, fg.b, fg.a);
                    *fg = color(crate::ui::theme_contrast::legible_on(c, &backs, is_dark));
                }
            }
        }
        (light, dark)
    })
}

/// The TextMate scopes each syntax color of a theme colors, in the order of [`SYNTAX_KEYS`]: the
/// meaning Zed gives each name, in the scopes Sublime Text syntaxes use.
const SCOPES: [&str; SYNTAX_KEYS.len()] = [
    // attribute
    "entity.other.attribute-name",
    // boolean
    "constant.language.boolean, constant.language.json",
    // comment, and the marks that start one
    "comment, punctuation.definition.comment",
    // comment.doc
    "comment.block.documentation, comment.line.documentation",
    // constant
    "constant.language, constant.other, support.constant, variable.other.constant",
    // emphasis
    "markup.italic",
    // emphasis.strong
    "markup.bold",
    // function
    "entity.name.function, support.function, variable.function",
    // keyword
    "keyword, storage",
    // link_uri
    "markup.underline.link",
    // number
    "constant.numeric",
    // operator
    "keyword.operator",
    // property: members, and the keys of JSON and YAML
    "variable.other.member, support.type.property-name, meta.mapping.key string, \
     meta.structure.dictionary.key.json string, entity.name.tag.yaml",
    // punctuation, other than that of comments and strings
    "punctuation - comment - string",
    // string
    "string",
    // string.escape
    "constant.character.escape",
    // string.regex
    "string.regexp",
    // string.special
    "string.other, constant.other.symbol",
    // tag
    "entity.name.tag",
    // title
    "markup.heading, entity.name.section",
    // type
    "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, support.type, \
     support.class, storage.type.numeric",
    // variable
    "variable, variable.language",
];

fn color(c: Color32) -> Color {
    Color {
        r: c.r(),
        g: c.g(),
        b: c.b(),
        a: c.a(),
    }
}

/// The highlighting theme of the appearance: syntect's own, plain code in `text`, and each
/// syntax color that is set in place of that theme's rules for its scopes, so that it colors
/// all of them however finely the theme tells them apart. Made once for each set of colors.
pub fn theme_with(dark: bool, syntax: &SyntaxColors, text: Color32) -> Arc<Theme> {
    type Made = ((bool, SyntaxColors, Color32), Arc<Theme>);
    static MADE: Mutex<Vec<Made>> = Mutex::new(Vec::new());
    let key = (dark, *syntax, text);
    if let Ok(made) = MADE.lock() {
        if let Some((_, t)) = made.iter().find(|(k, _)| *k == key) {
            return t.clone();
        }
    }
    let (light, dark_theme) = base_themes();
    let mut theme = if dark {
        dark_theme.clone()
    } else {
        light.clone()
    };
    theme.settings.foreground = Some(color(text));
    let set: Vec<(ScopeSelectors, Color32)> = SCOPES
        .iter()
        .zip(syntax)
        .filter_map(|(scopes, c)| Some((scopes.parse().ok()?, (*c)?)))
        .collect();
    // The scopes the colors that are set take over: those named alone, not those only named
    // within others, as JSON keys are within strings.
    let taken: Vec<Scope> = set
        .iter()
        .flat_map(|(sel, _)| &sel.selectors)
        .filter(|s| s.path.len() == 1)
        .map(|s| s.path.as_slice()[0])
        .collect();
    theme.scopes.retain(|item| {
        let replaced = !item.scope.selectors.is_empty()
            && item.scope.selectors.iter().all(|s| {
                s.path
                    .as_slice()
                    .last()
                    .is_some_and(|last| taken.iter().any(|t| t.is_prefix_of(*last)))
            });
        !replaced
    });
    // Before the theme's own: of two rules as specific, the first wins.
    let items = set.into_iter().map(|(scope, c)| ThemeItem {
        scope,
        style: StyleModifier {
            foreground: Some(color(c)),
            ..Default::default()
        },
    });
    theme.scopes.splice(0..0, items);
    let theme = Arc::new(theme);
    if let Ok(mut made) = MADE.lock() {
        if made.len() >= 8 {
            made.remove(0);
        }
        made.push((key, theme.clone()));
    }
    theme
}

/// The highlighting theme of the appearance with the colors in use.
pub fn current_theme(dark: bool) -> Arc<Theme> {
    let text = crate::ui::theme::colors(dark).text;
    theme_with(dark, &crate::ui::theme::syntax_colors(dark), text)
}

/// What the highlighting of the appearance depends on, to highlight again when it changes.
pub fn style_key(dark: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        dark,
        crate::ui::theme::syntax_colors(dark),
        crate::ui::theme::colors(dark).text,
    )
        .hash(&mut h);
    h.finish()
}

/// The color `theme` gives to the syntax color `key` of [`SYNTAX_KEYS`], as on its first scope.
pub fn color_of(theme: &Theme, key: usize) -> Color32 {
    let first = SCOPES[key]
        .parse::<ScopeSelectors>()
        .ok()
        .and_then(|s| s.selectors.first().map(|s| s.path.as_slice().to_vec()))
        .unwrap_or_default();
    let c = Styler::new(theme).style_for_stack(&first).foreground;
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

/// Loads the syntaxes on a thread of its own, once, so that the first file highlighted, or
/// the first excerpt a view highlights while drawing, does not wait for them.
pub fn warm() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            highlighter();
        });
    });
}

/// The default size of a file that is highlighted, in MiB ([`crate::config::Config::highlight_limit_mb`]).
pub const DEFAULT_LIMIT_MB: u32 = 16;

/// How much a file may hold to be highlighted: `mb` MiB of text, and 3,125 lines for each
/// MiB (50,000 lines at the default 16 MiB), as highlighting takes time for each line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub lines: usize,
    pub bytes: usize,
}

impl Budget {
    pub fn of_mb(mb: u32) -> Budget {
        let mb = mb.max(1) as usize;
        Budget {
            lines: mb * 3125,
            bytes: mb << 20,
        }
    }
}

impl Default for Budget {
    fn default() -> Self {
        Budget::of_mb(DEFAULT_LIMIT_MB)
    }
}

/// Which part of a [`Budget`] a file goes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    Lines,
    Bytes,
}

/// Check before cloning input for the worker, not only after allocating its copy.
pub fn over_budget(lines: &[String], budget: Budget) -> Option<Over> {
    if lines.len() > budget.lines {
        return Some(Over::Lines);
    }
    lines
        .iter()
        .try_fold(0usize, |total, line| {
            let next = total.checked_add(line.len())?;
            (next <= budget.bytes).then_some(next)
        })
        .is_none()
        .then_some(Over::Bytes)
}

/// What names the language of the file at `path` to the functions here: its extension in
/// lower case, or an extension of the language its whole name stands for (`Dockerfile`,
/// `CMakeLists.txt`, `Makefile`).
pub fn key(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match langs::file_name_key(&name) {
        Some(key) => key.to_string(),
        None => crate::core::text::extension(path),
    }
}

/// The syntax of a file named with extension `ext` whose first line is `first`, as a shebang
/// can name it; none for plain text.
fn find_syntax<'a>(ss: &'a SyntaxSet, ext: &str, first: &str) -> Option<&'a SyntaxReference> {
    let key = langs::by_first_line(ext, first)
        .or_else(|| langs::alias(ext))
        .unwrap_or(ext);
    ss.find_syntax_by_extension(key)
        .or_else(|| ss.find_syntax_by_first_line(first))
        .filter(|s| s.name != "Plain Text")
}

/// Whether a file named with extension `ext` whose first line is `first` has a syntax to
/// highlight.
pub fn has_syntax(ext: &str, first: &str) -> bool {
    find_syntax(&highlighter().ss, ext, first).is_some()
}

/// [`has_syntax`] on a thread of its own: the first look loads syntect's syntaxes, which
/// takes too long for a frame.
pub fn spawn_has_syntax(ext: String, first: String) -> Receiver<bool> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(has_syntax(&ext, &first));
    });
    rx
}

pub fn highlight(lines: &[String], ext: &str, dark: bool) -> Option<Vec<LineSpans>> {
    highlight_within(lines, ext, &current_theme(dark), Budget::default())
}

fn highlight_within(
    lines: &[String],
    ext: &str,
    theme: &Theme,
    budget: Budget,
) -> Option<Vec<LineSpans>> {
    if over_budget(lines, budget).is_some() {
        return None;
    }
    let h = highlighter();
    let first = lines.first().map(|s| s.as_str()).unwrap_or("");
    let syntax = find_syntax(&h.ss, ext, first)?;
    let mut hl = HighlightLines::new(syntax, theme);
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let with_nl = format!("{line}\n");
        let regions = hl.highlight_line(&with_nl, &h.ss).ok()?;
        let mut spans = Vec::with_capacity(regions.len());
        let mut pos = 0;
        for (style, text) in regions {
            let end = (pos + text.len()).min(line.len());
            if pos < end {
                let c = style.foreground;
                spans.push((pos..end, Color32::from_rgb(c.r, c.g, c.b)));
            }
            pos += text.len();
        }
        out.push(spans);
    }
    Some(out)
}

pub fn spawn(
    lines: Vec<String>,
    ext: String,
    dark: bool,
    budget: Budget,
) -> Receiver<Option<Vec<LineSpans>>> {
    // The theme comes from the colors in use here, before the thread starts.
    let theme = current_theme(dark);
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(highlight_within(&lines, &ext, &theme, budget));
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme_file::{CustomTheme, Overrides};

    /// The colors of the code `lines` of extension `ext` with the syntax colors of `custom`.
    fn colored(lines: &[&str], ext: &str, custom: &[(&str, &str)]) -> Vec<LineSpans> {
        let mut t = CustomTheme::default();
        for (k, v) in custom {
            t.syntax.insert(k.to_string(), v.to_string());
        }
        let theme = theme_with(false, &Overrides::of(&t).syntax, Color32::from_rgb(1, 1, 1));
        let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        highlight_within(&lines, ext, &theme, Budget::default()).unwrap()
    }

    /// The color of the first span of `line` that starts at byte `at`.
    fn at(spans: &LineSpans, at: usize) -> Color32 {
        spans.iter().find(|(r, _)| r.contains(&at)).unwrap().1
    }

    #[test]
    fn syntax_colors_of_a_theme_color_every_scope_they_stand_for() {
        let red = Color32::from_rgb(0xAA, 0, 0);
        let code = ["// note", r#"let s = "a\n";"#, "let n = 42;"];
        let plain = colored(&code, "rs", &[]);
        let set = colored(&code, "rs", &[("string", "#AA0000"), ("number", "#00AA00")]);
        // The string, and its escape, which falls back to the string color.
        assert_eq!(at(&set[1], 9), red);
        assert_eq!(at(&set[1], 10), red);
        assert_eq!(at(&set[2], 8), Color32::from_rgb(0, 0xAA, 0));
        // Colors that are not set keep the highlighter's.
        assert_eq!(at(&set[0], 3), at(&plain[0], 3));
        assert_ne!(at(&plain[1], 9), red);
        // Plain code is in the theme's text color.
        assert_eq!(at(&set[1], 4), Color32::from_rgb(1, 1, 1));
    }

    #[test]
    fn json_keys_take_the_property_color_and_values_the_string_color() {
        let code = [r#"{"key": "value", "n": true}"#];
        let set = colored(
            &code,
            "json",
            &[
                ("property", "#0000AA"),
                ("string", "#AA0000"),
                ("boolean", "#00AA00"),
            ],
        );
        assert_eq!(at(&set[0], 2), Color32::from_rgb(0, 0, 0xAA));
        assert_eq!(at(&set[0], 10), Color32::from_rgb(0xAA, 0, 0));
        assert_eq!(at(&set[0], 23), Color32::from_rgb(0, 0xAA, 0));
        // Every key stands for scopes syntect can read.
        for scopes in SCOPES {
            assert!(scopes.parse::<ScopeSelectors>().is_ok(), "{scopes}");
        }
    }

    #[test]
    fn limits_reject_large_line_counts_and_single_giant_lines_before_worker_copy() {
        let b = Budget::default();
        assert_eq!(
            b,
            Budget {
                lines: 50_000,
                bytes: 16 << 20
            }
        );
        assert_eq!(over_budget(&["let n = 1;".into()], b), None);
        assert_eq!(
            over_budget(&vec![String::new(); b.lines + 1], b),
            Some(Over::Lines)
        );
        let lines = vec!["x".repeat(b.bytes + 1)];
        assert_eq!(over_budget(&lines, b), Some(Over::Bytes));
        assert!(highlight(&lines, "rs", false).is_none());
        // A larger budget takes them.
        assert_eq!(
            over_budget(&vec![String::new(); b.lines + 1], Budget::of_mb(17)),
            None
        );
        assert_eq!(over_budget(&lines, Budget::of_mb(17)), None);
    }

    /// A file without a known extension has the syntax its shebang names, wherever it is
    /// looked up.
    #[test]
    fn a_shebang_names_the_syntax_for_the_check_and_the_highlighter_alike() {
        let script = vec!["#!/bin/bash".to_string(), "echo hi".into()];
        assert!(has_syntax("", &script[0]));
        assert!(spawn_has_syntax(String::new(), script[0].clone())
            .recv()
            .unwrap());
        assert!(highlight(&script, "", false).is_some());
        assert!(has_syntax("rs", ""));
        assert!(!has_syntax("", "just words"));
        assert!(highlight(&["just words".to_string()], "", false).is_none());
        // A known extension of plain text wins over a first line.
        assert!(!has_syntax("txt", &script[0]));
    }

    /// The pieces of `text`, the lines of a file with extension `ext`, with their colours
    /// in the light theme.
    fn colours(ext: &str, text: &str) -> Vec<(String, Color32)> {
        let lines: Vec<String> = text.lines().map(String::from).collect();
        let spans = highlight(&lines, ext, false).unwrap_or_else(|| panic!("no syntax: {ext}"));
        lines
            .iter()
            .zip(spans)
            .flat_map(|(line, spans)| {
                spans
                    .into_iter()
                    .map(move |(range, colour)| (line[range].to_string(), colour))
            })
            .collect()
    }

    fn colour_of(spans: &[(String, Color32)], text: &str) -> Color32 {
        let found = spans.iter().find(|(t, _)| t.contains(text));
        found.unwrap_or_else(|| panic!("{text} in {spans:?}")).1
    }

    /// Each language added to syntect's own is found by its extension and colours a
    /// comment, a string and a keyword, each differently from plain text.
    #[test]
    fn every_added_language_colours_comments_strings_and_keywords() {
        let plain = colour_of(&colours("rs", "x"), "x");
        for &(ext, text, keywords) in langs::tests::SAMPLES {
            assert!(has_syntax(ext, ""), "{ext}");
            let spans = colours(ext, text);
            let comment = colour_of(&spans, "note");
            let string = colour_of(&spans, "x");
            let keyword = colours(ext, keywords)[0].1;
            assert_ne!(comment, plain, "{ext}: comment");
            assert_ne!(string, plain, "{ext}: string");
            assert_ne!(keyword, plain, "{ext}: keyword in {keywords}");
            assert_ne!(comment, string, "{ext}");
            assert_ne!(comment, keyword, "{ext}");
            // The dark theme has them too.
            let lines: Vec<String> = text.lines().map(String::from).collect();
            let dark = highlight(&lines, ext, true).unwrap();
            let mut seen: Vec<Color32> = dark.iter().flatten().map(|(_, c)| *c).collect();
            seen.dedup();
            assert!(seen.len() > 1, "{ext}: {dark:?}");
        }
    }

    /// A settings file with a line padded out with spaces is highlighted in a time that
    /// grows with its length, not with the square of it; warming up loads the same syntaxes.
    #[test]
    fn a_long_padded_line_of_settings_is_highlighted() {
        warm();
        let lines = vec![
            format!("name{}", " ".repeat(200_000)),
            "key = \"x\" ".to_string(),
        ];
        let spans = highlight(&lines, "conf", false).unwrap();
        assert_eq!(spans.len(), 2);
        assert!(spans[1].len() > 1, "{:?}", spans[1]);
    }

    /// The file extensions other comparison tools highlight are covered: by an added
    /// language, or by one of syntect's under another extension.
    #[test]
    fn common_extensions_have_a_syntax() {
        let exts = "c cc cpp cxx h hh hpp hxx sma m mm cs d rc rc2 dlg idl odl as asc jsfl java \
                    js vb bas frm cls ctl pag dsr dob vbs dsm dpr dpk pas dfm inc pp html htm \
                    asp shtml htd php3 phtml php htt cfm tpl dtd hta vxml xml xsl xslt svg xul \
                    xsd axl xrc rdf vcproj wxs wxi docbook css caml ml mli fs fsi erl hrl f90 \
                    f95 f2k f for lsp lisp scm smd ss pl pm cgi pod py pyw rb rbw sbt sc scala \
                    st pac sql body sps spb sf sp md toml yaml yml ini cmake ps1 \
                    psm1 kt kts swift go lua v sv svh vhd vhdl asm s proto ts tsx mk sh json rs";
        for ext in exts.split_whitespace() {
            assert!(has_syntax(ext, ""), "{ext}");
        }
        // The same language, whichever of its extensions names it.
        let lines = ["SELECT 'x' FROM t; -- note".to_string()];
        let sql = highlight(&lines, "sql", false);
        assert_eq!(highlight(&lines, "sps", false), sql);
        assert_ne!(highlight(&lines, "c", false), sql);
    }

    /// An extension several languages share goes by the first line of the file.
    #[test]
    fn shared_extensions_go_by_the_first_line() {
        let same = |ext: &str, first: &str, as_ext: &str| {
            let lines = [first.to_string(), "x = \"a\" // b ' c".to_string()];
            let got = highlight(&lines, ext, false);
            assert!(got.is_some(), "{ext}: {first}");
            assert_eq!(got, highlight(&lines, as_ext, false), "{ext}: {first}");
        };
        same("cls", "VERSION 1.0 CLASS", "vb");
        same("cls", "\\NeedsTeXFormat{LaTeX2e}", "sty");
        same("cgi", "use strict;", "pl");
        same("cgi", "#!/usr/bin/env ruby", "rb");
        same("fs", "module Top", "fsx");
        same("fs", "#version 330 core", "c");
        same("inc", "<?php", "html");
        same("inc", "// shared by the pages", "html");
        same("inc", "typedef struct point point;", "html");
        same("fs", "in vec2 uv;", "c");
        same("inc", "{ shared constants }", "pas");
        same("inc", "; macros", "asm");
        same("spec", "CREATE OR REPLACE PACKAGE top AS", "sql");
        same("spec", "# -*- mode: python ; coding: utf-8 -*-", "py");
        // The description of an RPM package is in no language known here.
        assert!(!has_syntax("spec", "Name: top"));
        assert!(highlight(&["Name: top".to_string()], "spec", false).is_none());
        // Nor are these, which were read as Standard ML and Smalltalk.
        for ext in ["sig", "fun", "src", "pkg"] {
            assert!(!has_syntax(ext, ""), "{ext}");
        }
    }

    /// A file whose whole name tells its language is highlighted as that.
    #[test]
    fn whole_file_names_name_their_language() {
        for (name, ext) in [
            ("Dockerfile", "dockerfile"),
            ("Dockerfile.dev", "dockerfile"),
            ("app.dockerfile", "dockerfile"),
            ("Containerfile", "dockerfile"),
            ("CMakeLists.txt", "cmake"),
            ("Makefile", "makefile"),
            ("GNUmakefile", "makefile"),
            ("SConstruct", "py"),
            ("Cargo.lock", "toml"),
            (".editorconfig", "ini"),
            ("main.RS", "rs"),
            ("notes.txt", "txt"),
            ("README", ""),
        ] {
            let key = key(&Path::new("dir").join(name));
            assert_eq!(key, ext, "{name}");
            assert_eq!(has_syntax(&key, ""), !["txt", ""].contains(&ext), "{name}");
        }
    }
}
