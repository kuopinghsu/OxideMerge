//! Localization. Language packs are JSON objects mapping keys to translated strings.
//! Built-in packs are embedded; extra packs can be dropped as `<code>.json` into a
//! `Languages` folder next to the executable or in the user configuration folder.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::RwLock;

type Table = HashMap<String, &'static str>;

const EMBEDDED: &[(&str, &str)] = &[
    ("en", include_str!("../lang/en.json")),
    ("zh-TW", include_str!("../lang/zh-TW.json")),
    ("zh-CN", include_str!("../lang/zh-CN.json")),
    ("ja", include_str!("../lang/ja.json")),
    ("ko", include_str!("../lang/ko.json")),
    ("de", include_str!("../lang/de.json")),
    ("fr", include_str!("../lang/fr.json")),
    ("es", include_str!("../lang/es.json")),
    ("ru", include_str!("../lang/ru.json")),
    ("pt-BR", include_str!("../lang/pt-BR.json")),
    ("it", include_str!("../lang/it.json")),
];

#[derive(Clone, Debug)]
pub struct LanguageInfo {
    pub code: String,
    pub name: String,
    source: Source,
}

#[derive(Clone, Debug)]
enum Source {
    Embedded(&'static str),
    File(PathBuf),
}

static LANGS: OnceLock<Vec<LanguageInfo>> = OnceLock::new();
static ENGLISH: OnceLock<Table> = OnceLock::new();
type Current = Option<(&'static str, &'static Table)>;

#[cfg(not(test))]
static CURRENT: RwLock<Current> = RwLock::new(None);

// Tests run in parallel; one switching the language must not change the text others check.
#[cfg(test)]
thread_local! {
    static CURRENT: std::cell::Cell<Current> = const { std::cell::Cell::new(None) };
}

fn current() -> Current {
    #[cfg(not(test))]
    return *CURRENT.read().unwrap();
    #[cfg(test)]
    return CURRENT.get();
}

/// Tells the language tables loaded apart: it changes whenever the language does, so text
/// kept from one frame to the next knows to be written again.
pub fn language_id() -> usize {
    current().map_or(0, |(_, table)| table as *const Table as usize)
}

fn set_current(c: Current) {
    #[cfg(not(test))]
    {
        *CURRENT.write().unwrap() = c;
    }
    #[cfg(test)]
    CURRENT.set(c);
}

fn parse(text: &str) -> Table {
    let raw: HashMap<String, String> = serde_json::from_str(text).unwrap_or_default();
    raw.into_iter()
        .map(|(k, v)| (k, &*Box::leak(v.into_boxed_str())))
        .collect()
}

/// The `{name}` placeholders in `s`, sorted.
fn placeholders(s: &str) -> Vec<&str> {
    let mut v: Vec<&str> = s
        .match_indices('{')
        .filter_map(|(i, _)| {
            let rest = &s[i + 1..];
            let end = rest.find('}')?;
            let name = &rest[..end];
            (!name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase()))
                .then_some(&s[i..i + end + 2])
        })
        .collect();
    v.sort_unstable();
    v
}

/// A language pack from a file: only text values of known keys, with the same placeholders
/// as in English, are used. English is shown for anything else.
fn parse_pack(text: &str) -> Table {
    let raw: HashMap<String, serde_json::Value> = serde_json::from_str(text).unwrap_or_default();
    let en = english();
    raw.into_iter()
        .filter_map(|(k, v)| {
            let v = v.as_str()?;
            let e = en.get(&k)?;
            (k == "_name" || placeholders(e) == placeholders(v))
                .then(|| (k, &*Box::leak(v.to_owned().into_boxed_str())))
        })
        .collect()
}

fn english() -> &'static Table {
    ENGLISH.get_or_init(|| parse(EMBEDDED[0].1))
}

fn lang_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            v.push(d.join("Languages"));
        }
    }
    if let Some(c) = crate::config::config_dir() {
        v.push(c.join("Languages"));
    }
    v
}

fn name_of(text: &str) -> Option<String> {
    let raw: HashMap<String, String> = serde_json::from_str(text).ok()?;
    raw.get("_name").cloned()
}

pub fn languages() -> &'static [LanguageInfo] {
    LANGS.get_or_init(|| {
        let mut v: Vec<LanguageInfo> = EMBEDDED
            .iter()
            .map(|(code, text)| LanguageInfo {
                code: code.to_string(),
                name: name_of(text).unwrap_or_else(|| code.to_string()),
                source: Source::Embedded(text),
            })
            .collect();
        for dir in lang_dirs() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension()
                    .map(|x| x.eq_ignore_ascii_case("json"))
                    .unwrap_or(false)
                {
                    let code = p.file_stem().unwrap().to_string_lossy().into_owned();
                    let name = std::fs::read_to_string(&p)
                        .ok()
                        .and_then(|t| name_of(&t))
                        .unwrap_or(code.clone());
                    v.retain(|l| l.code != code);
                    v.push(LanguageInfo {
                        code,
                        name,
                        source: Source::File(p),
                    });
                }
            }
        }
        v
    })
}

/// Best matching language code for the operating system locale.
pub fn system_language() -> String {
    let loc = sys_locale::get_locale().unwrap_or_else(|| "en".into());
    let loc = loc.replace('_', "-");
    let langs = languages();
    if let Some(l) = langs.iter().find(|l| l.code.eq_ignore_ascii_case(&loc)) {
        return l.code.clone();
    }
    let lower = loc.to_ascii_lowercase();
    if lower.starts_with("zh") {
        let traditional = lower.contains("tw")
            || lower.contains("hk")
            || lower.contains("mo")
            || lower.contains("hant");
        return if traditional {
            "zh-TW".into()
        } else {
            "zh-CN".into()
        };
    }
    let primary = lower.split('-').next().unwrap_or("en");
    langs
        .iter()
        .find(|l| l.code.to_ascii_lowercase().split('-').next() == Some(primary))
        .map(|l| l.code.clone())
        .unwrap_or_else(|| "en".into())
}

pub fn set_language(code: &str) {
    let code = if code.is_empty() {
        system_language()
    } else {
        code.to_string()
    };
    let info = languages().iter().find(|l| l.code == code).cloned();
    let table: &'static Table = match info.map(|i| i.source) {
        Some(Source::Embedded(text)) => Box::leak(Box::new(parse(text))),
        Some(Source::File(p)) => Box::leak(Box::new(parse_pack(
            &std::fs::read_to_string(p).unwrap_or_default(),
        ))),
        None => english(),
    };
    let code: &'static str = Box::leak(code.into_boxed_str());
    set_current(Some((code, table)));
}

/// The built-in language files: their codes and text.
#[cfg(test)]
pub(crate) fn embedded_tables() -> &'static [(&'static str, &'static str)] {
    EMBEDDED
}

pub fn current_language() -> &'static str {
    current().map(|(c, _)| c).unwrap_or("en")
}

pub fn tr(key: &'static str) -> &'static str {
    translation(key).unwrap_or(key)
}

/// Resolves a translation key supplied at runtime.
pub(crate) fn translation(key: &str) -> Option<&'static str> {
    if let Some((_, t)) = current() {
        if let Some(v) = t.get(key) {
            return Some(v);
        }
    }
    english().get(key).copied()
}

/// The text of `key` in the current language first, then in every built-in language, each
/// once: for reading back text OxideMerge wrote earlier, perhaps in another language.
pub fn translations(key: &'static str) -> Vec<&'static str> {
    static BUILT_IN: OnceLock<Vec<Table>> = OnceLock::new();
    let tables = BUILT_IN.get_or_init(|| EMBEDDED.iter().map(|(_, text)| parse(text)).collect());
    let mut out = vec![tr(key)];
    for text in tables.iter().filter_map(|t| t.get(key)) {
        if !out.contains(text) {
            out.push(text);
        }
    }
    out
}

/// The English text of `key`, whatever the interface language: for text kept in files and
/// reports, which read the same for everyone.
pub fn tr_en(key: &'static str) -> &'static str {
    english().get(key).copied().unwrap_or(key)
}

/// [`trf`] in English, as [`tr_en`].
pub fn trf_en(key: &'static str, args: &[(&str, String)]) -> String {
    let mut s = tr_en(key).to_string();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// Translates and substitutes `{name}` placeholders.
pub fn trf(key: &'static str, args: &[(&str, String)]) -> String {
    let mut s = tr(key).to_string();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysis_strings_are_translated() {
        // Syntax examples that stay as written in every language.
        const CODE: &[&str] = &["analysis.tree_keys_hint", "analysis.tree_keys_hint_values"];
        // Words the language itself uses unchanged.
        const LOANWORDS: &[(&str, &str)] = &[
            ("de", "analysis.sev_info"),
            ("de", "analysis.tree_details"),
            ("de", "analysis.tree_status"),
            ("de", "baseline.snapshot"),
            ("es", "analysis.sev_info"),
            ("es", "analysis.sev_error"),
            ("fr", "analysis.sev_info"),
            ("fr", "analysis.page"),
            ("it", "analysis.sev_info"),
            ("it", "baseline.snapshot"),
            ("pt-BR", "analysis.sev_info"),
            ("pt-BR", "analysis.tree_status"),
        ];
        let en = english();
        let mut untranslated = Vec::new();
        for (code, text) in EMBEDDED {
            if *code == "en" {
                continue;
            }
            let table = parse(text);
            for (key, value) in en.iter().filter(|(k, _)| {
                ["analysis.", "workspace.", "baseline.", "impact."]
                    .iter()
                    .any(|p| k.starts_with(p))
            }) {
                let localized = table.get(key).expect("missing analysis message");
                assert!(!localized.trim().is_empty(), "Empty {code}: {key}");
                if localized == value
                    && !CODE.contains(&key.as_str())
                    && !LOANWORDS.contains(&(*code, key.as_str()))
                {
                    untranslated.push(format!("{code}: {key}"));
                }
            }
        }
        assert!(untranslated.is_empty(), "Untranslated: {untranslated:#?}");
    }

    #[test]
    fn statistics_join_a_label_and_its_value_with_the_languages_own_colon() {
        for (code, text) in EMBEDDED {
            let table = parse(text);
            let blocks = table["folder.stats_blocks"].strip_suffix("{n}").unwrap();
            let words = blocks.trim_end_matches([' ', ':', '：']);
            let colon = &blocks[words.len()..];
            assert!(colon.contains([':', '：']), "{code}: {blocks}");
            assert_eq!(
                table["folder.stats_label_value"],
                format!("{{label}}{colon}{{value}}"),
                "{code}"
            );
        }
    }

    #[test]
    fn all_languages_have_all_keys() {
        let en = english();
        for (code, text) in EMBEDDED {
            let t = parse(text);
            assert!(!t.is_empty(), "{code} failed to parse");
            let missing: Vec<&String> = en.keys().filter(|k| !t.contains_key(*k)).collect();
            assert!(missing.is_empty(), "{code} is missing {missing:?}");
        }
    }

    /// Tab strip placement and compact/aligned line layout must keep distinct titles: Options
    /// search and the View menu list both, and a shared label would mix them up.
    #[test]
    fn the_changes_column_and_its_options_submenu_differ_in_every_language() {
        // Both are in the folder list's columns menu, one under the other.
        for (code, text) in EMBEDDED {
            let t = parse(text);
            assert_ne!(
                t["col.changes"], t["folder.stats_options"],
                "{code}: the column and its options read alike"
            );
        }
    }

    #[test]
    fn tab_layout_and_view_layout_titles_differ_in_every_language() {
        for (code, text) in EMBEDDED {
            let t = parse(text);
            let tab = t.get("tab.layout").copied().unwrap_or_default();
            let view = t.get("view.layout").copied().unwrap_or_default();
            assert_ne!(
                tab, view,
                "{code}: tab.layout and view.layout are both {tab:?}"
            );
        }
    }

    #[test]
    fn translations_keep_placeholders() {
        let en = english();
        for (code, text) in EMBEDDED {
            let t = parse(text);
            let extra: Vec<&String> = t.keys().filter(|k| !en.contains_key(*k)).collect();
            assert!(extra.is_empty(), "{code} has unknown keys {extra:?}");
            for (k, v) in t {
                assert!(!v.trim().is_empty(), "{code}: {k} is empty");
                assert_eq!(
                    placeholders(en[&k]),
                    placeholders(v),
                    "{code}: placeholders differ in {k}"
                );
            }
        }
        assert_eq!(placeholders("{b} of {a}, {} {X}"), ["{a}", "{b}"]);
    }

    /// The keys a message names (`Ctrl+Shift+V`, `F5`), with the modifier names some languages
    /// translate (German *Strg*, *Umschalt*) read as the English ones, sorted.
    fn shortcuts(s: &str) -> Vec<String> {
        let re = regex::Regex::new(
            r"\b(?:(?:Ctrl|Strg|Alt|Shift|Umschalt|Cmd)\+)+[A-Za-z0-9]+|\bF\d{1,2}\b",
        )
        .unwrap();
        let mut v: Vec<String> = re
            .find_iter(s)
            .map(|m| {
                m.as_str()
                    .split('+')
                    .map(|part| match part {
                        "Strg" => "Ctrl",
                        "Umschalt" => "Shift",
                        part => part,
                    })
                    .collect::<Vec<_>>()
                    .join("+")
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn translations_name_the_same_keys() {
        let en = english();
        for (code, text) in EMBEDDED {
            for (k, v) in parse(text) {
                assert_eq!(
                    shortcuts(en[&k]),
                    shortcuts(v),
                    "{code}: {k} names other keys than English: {v}"
                );
            }
        }
        assert_eq!(shortcuts("Mit Strg+V oder F5, Alto"), ["Ctrl+V", "F5"]);
        assert_eq!(
            shortcuts("Strg+Umschalt+V, Ctrl+Alt+Shift+F12, Shift+F3"),
            ["Ctrl+Alt+Shift+F12", "Ctrl+Shift+V", "Shift+F3"]
        );
    }

    /// JSON lets a key appear twice, and the last one silently wins.
    #[test]
    fn language_files_name_each_key_once() {
        for (code, text) in EMBEDDED {
            let mut seen = std::collections::HashSet::new();
            for line in text.lines() {
                let Some(rest) = line.trim_start().strip_prefix('"') else {
                    continue;
                };
                let Some(end) = rest.find("\":") else {
                    continue;
                };
                assert!(
                    seen.insert(&rest[..end]),
                    "{code}: {} is given twice",
                    &rest[..end]
                );
            }
        }
    }

    /// Warnings before something is deleted, replaced or lost are translated in every
    /// language, apart from the areas deliberately left in English.
    #[test]
    fn warnings_of_lost_work_are_translated() {
        let en = english();
        let risky =
            regex::Regex::new(r"(?i)delet|overwrit|discard|replac|undone|\blos[et]").unwrap();
        let english_on_purpose = ["analysis.", "workspace.", "baseline.", "impact."];
        for (code, text) in EMBEDDED.iter().filter(|(c, _)| *c != "en") {
            let t = parse(text);
            let left: Vec<&String> = en
                .iter()
                .filter(|(k, v)| {
                    risky.is_match(v)
                        && !english_on_purpose.iter().any(|p| k.starts_with(p))
                        && t.get(*k) == Some(*v)
                })
                .map(|(k, _)| k)
                .collect();
            assert!(
                left.is_empty(),
                "{code} leaves these warnings in English: {left:?}"
            );
        }
    }

    /// The structure of a document: its headings' levels and its anchors, in order.
    fn outline(path: &str) -> Vec<String> {
        let text =
            std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
                .unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut code = false;
        text.lines()
            .filter_map(|l| {
                if l.starts_with("```") || l == "----" {
                    code = !code;
                }
                if code {
                    return None;
                }
                let level = l.bytes().take_while(|&b| b == b'=' || b == b'#').count();
                if level > 0 && l[level..].starts_with(' ') {
                    return Some(format!("h{level}"));
                }
                l.strip_prefix("[[")
                    .and_then(|a| a.strip_suffix("]]"))
                    .map(|a| format!("[[{a}]]"))
            })
            .collect()
    }

    /// The English and Traditional Chinese documents have the same sections, at the same
    /// levels, with the same anchors, and every cross reference in a user guide leads to one.
    #[test]
    fn english_and_chinese_documents_keep_the_same_structure() {
        for (en, zh) in [
            ("docs/user-guide.adoc", "docs/user-guide.zh-TW.adoc"),
            ("docs/development.md", "docs/development.zh-TW.md"),
            (
                "docs/supported-formats.md",
                "docs/supported-formats.zh-TW.md",
            ),
            (
                "docs/OxideMerge_Feature_Comparison.md",
                "docs/OxideMerge_Feature_Comparison.zh-TW.md",
            ),
            ("README.md", "README_zh-TW.md"),
        ] {
            let (a, b) = (outline(en), outline(zh));
            assert!(a.len() > 10, "{en} has an outline");
            if let Some(i) = (0..a.len().max(b.len())).find(|&i| a.get(i) != b.get(i)) {
                panic!(
                    "{zh} differs from {en} at item {i}: {:?} against {:?}",
                    b.get(i.saturating_sub(1)..(i + 2).min(b.len())),
                    a.get(i.saturating_sub(1)..(i + 2).min(a.len()))
                );
            }
        }
        let xref = regex::Regex::new(r"<<([A-Za-z0-9_-]+)[,>]").unwrap();
        for guide in ["docs/user-guide.adoc", "docs/user-guide.zh-TW.adoc"] {
            let anchors = outline(guide);
            let text = std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(guide),
            )
            .unwrap();
            for c in xref.captures_iter(&text) {
                let target = format!("[[{}]]", &c[1]);
                assert!(
                    anchors.contains(&target),
                    "{guide}: <<{}>> leads nowhere",
                    &c[1]
                );
            }
        }
    }

    /// The documents checked for links: the READMEs, the changelog, the security policy, the
    /// notes on the samples and every Markdown and AsciiDoc file directly in `docs/`.
    fn linked_documents() -> Vec<String> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut docs: Vec<String> = [
            "README.md",
            "README_zh-TW.md",
            "CHANGELOG.md",
            "SECURITY.md",
            "samples/README.md",
        ]
        .map(String::from)
        .into();
        let mut in_docs: Vec<String> = std::fs::read_dir(root.join("docs"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".md") || n.ends_with(".adoc"))
            .map(|n| format!("docs/{n}"))
            .collect();
        in_docs.sort();
        docs.extend(in_docs);
        docs
    }

    /// Lines of `text` outside fenced code blocks (and in AsciiDoc, listing, literal,
    /// passthrough and comment blocks and comment lines), with their numbers, as written and
    /// without inline code spans, so that examples are not read as links.
    fn prose_lines(text: &str, adoc: bool) -> Vec<(usize, String, String)> {
        let span = regex::Regex::new(r"`[^`]*`").unwrap();
        let delims: &[&str] = if adoc {
            &["```", "----", "....", "////", "++++"]
        } else {
            &["```", "~~~"]
        };
        let mut fence: Option<&str> = None;
        let mut out = Vec::new();
        for (i, l) in text.lines().enumerate() {
            let t = l.trim();
            let delim = delims
                .iter()
                .copied()
                .find(|d| t.starts_with(d) && (d.starts_with(['`', '~']) || t == *d));
            match (fence, delim) {
                (None, Some(d)) => fence = Some(d),
                (Some(f), Some(d)) if f == d => fence = None,
                (None, None) if !(adoc && t.starts_with("//")) => {
                    out.push((i + 1, l.to_string(), span.replace_all(l, "").into_owned()))
                }
                _ => {}
            }
        }
        out
    }

    /// The fragment GitHub gives a Markdown heading: lower case, spaces as hyphens, and
    /// punctuation other than `-` and `_` left out.
    fn heading_slug(heading: &str) -> String {
        let tags = regex::Regex::new(r"<[^>]*>").unwrap();
        let links = regex::Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").unwrap();
        let text = tags.replace_all(heading, "");
        let text = links.replace_all(&text, "$1");
        text.trim()
            .to_lowercase()
            .chars()
            .filter_map(|c| match c {
                ' ' => Some('-'),
                '-' | '_' => Some(c),
                c if c.is_alphanumeric() => Some(c),
                _ => None,
            })
            .collect()
    }

    /// The fragments a link can name in the document at `path`: explicit anchors in AsciiDoc;
    /// heading slugs (numbered when repeated, as GitHub does) and `id`/`name` attributes in
    /// Markdown.
    fn fragments(path: &std::path::Path) -> Vec<String> {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if path.extension().is_some_and(|e| e == "adoc") {
            let anchor =
                regex::Regex::new(r"\[\[([^\],\]]+)(?:,[^\]]*)?\]\]|\[#([^\].,]+)").unwrap();
            for (_, _, l) in prose_lines(&text, true) {
                for c in anchor.captures_iter(&l) {
                    out.push(c.get(1).or(c.get(2)).unwrap().as_str().to_string());
                }
            }
            return out;
        }
        let id = regex::Regex::new(r#"<a\s[^>]*(?:id|name)="([^"]+)""#).unwrap();
        let mut seen = std::collections::HashMap::<String, usize>::new();
        for (_, l, _) in prose_lines(&text, false) {
            out.extend(id.captures_iter(&l).map(|c| c[1].to_string()));
            let level = l.bytes().take_while(|&b| b == b'#').count();
            if level == 0 || !l[level..].starts_with(' ') {
                continue;
            }
            let slug = heading_slug(&l[level..]);
            let n = seen.entry(slug.clone()).or_default();
            out.push(if *n == 0 {
                slug.clone()
            } else {
                format!("{slug}-{n}")
            });
            *n += 1;
        }
        out
    }

    /// Whether `rel`, a path below the repository's root, exists with exactly this spelling:
    /// a link whose letter case differs works on macOS and Windows but not on Linux or GitHub.
    fn exists_exactly(root: &std::path::Path, rel: &std::path::Path) -> bool {
        let mut at = root.to_path_buf();
        for part in rel.components() {
            let std::path::Component::Normal(name) = part else {
                return false;
            };
            let Ok(entries) = std::fs::read_dir(&at) else {
                return false;
            };
            if !entries
                .filter_map(Result::ok)
                .any(|e| e.file_name() == name)
            {
                return false;
            }
            at.push(name);
        }
        true
    }

    /// `base` joined with `target`, with `.` and `..` resolved, relative to the repository's
    /// root; `None` when it leaves the repository.
    fn resolve(base: &std::path::Path, target: &str) -> Option<std::path::PathBuf> {
        let mut out = std::path::PathBuf::new();
        let start = if let Some(t) = target.strip_prefix('/') {
            std::path::Path::new(t).to_path_buf()
        } else {
            base.join(target)
        };
        for part in start.components() {
            match part {
                std::path::Component::Normal(p) => out.push(p),
                std::path::Component::ParentDir if !out.pop() => return None,
                _ => {}
            }
        }
        Some(out)
    }

    /// Every local link, picture and include of the documents leads to a file that exists,
    /// spelled with the same letter case, and every fragment of such a link, or of a link
    /// within the same Markdown document, to an anchor or heading there. External addresses
    /// are not fetched: a link to this repository's own `main` branch is checked as the local
    /// file it names. An AsciiDoc document names each explicit anchor once, and has a space or
    /// ASCII punctuation before each address with a link text: after any other character, such as
    /// a full-width one, the page shows the address and its text as they are written.
    #[test]
    fn documents_link_to_files_and_anchors_that_exist() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let md_link =
            regex::Regex::new(r#"!?\[[^\]]*\]\(\s*([^)\s]+)(?:\s+"[^"]*")?\s*\)"#).unwrap();
        let md_ref = regex::Regex::new(r"^\s*\[[^\]]+\]:\s+(\S+)").unwrap();
        let html = regex::Regex::new(r#"<(?:img|a)\s[^>]*(?:src|href)="([^"]+)""#).unwrap();
        let adoc_image = regex::Regex::new(r"image::?([^\s\[:][^\s\[]*)\[").unwrap();
        let adoc_link = regex::Regex::new(r"(?:xref|link|include)::?([^\s\[]+)\[").unwrap();
        let repo = regex::Regex::new(
            r"(?:\{repo-url\}|https://github\.com/kuopinghsu/OxideMerge)/(?:blob|tree)/main/([^\s\[\])>]+)",
        )
        .unwrap();
        let bare = regex::Regex::new(
            r#"(?:link:|[^\s()<>\[\];"'])((?:\{repo-url\}|https?://)[^\s\[`]+)\["#,
        )
        .unwrap();
        let mut problems = Vec::new();
        for doc in linked_documents() {
            let path = root.join(&doc);
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{doc}: {e}"));
            let dir = std::path::Path::new(&doc).parent().unwrap().to_path_buf();
            let adoc = doc.ends_with(".adoc");
            let images = text
                .lines()
                .find_map(|l| l.strip_prefix(":imagesdir:"))
                .map(|d| dir.join(d.trim()))
                .unwrap_or_else(|| dir.clone());
            if adoc {
                let mut seen = std::collections::HashSet::new();
                for a in fragments(&path) {
                    if !seen.insert(a.clone()) {
                        problems.push(format!("{doc}: the anchor [[{a}]] is defined twice"));
                    }
                }
            }
            let own = fragments(&path);
            for (n, _, line) in prose_lines(&text, adoc) {
                // (where the target is relative to, the target)
                let mut targets: Vec<(std::path::PathBuf, String)> = Vec::new();
                for c in bare.captures_iter(&line).filter(|_| adoc) {
                    if !c[0].starts_with("link:") {
                        problems.push(format!(
                            "{doc}:{n}: {} is no link here: put a space before it",
                            &c[1]
                        ));
                    }
                }
                for c in repo.captures_iter(&line) {
                    let t = c[1].trim_end_matches(['.', ',', ';', ':']);
                    targets.push((std::path::PathBuf::new(), t.to_string()));
                }
                let line = repo.replace_all(&line, "");
                if adoc {
                    for c in adoc_image.captures_iter(&line) {
                        targets.push((images.clone(), c[1].to_string()));
                    }
                    for c in adoc_link.captures_iter(&line) {
                        targets.push((dir.clone(), c[1].to_string()));
                    }
                } else {
                    for re in [&md_link, &md_ref, &html] {
                        for c in re.captures_iter(&line) {
                            targets.push((dir.clone(), c[1].to_string()));
                        }
                    }
                }
                for (base, target) in targets {
                    if target.contains("://")
                        || target.starts_with("mailto:")
                        || target.starts_with('{')
                        || target.starts_with('<')
                    {
                        continue;
                    }
                    let (file, fragment) = match target.split_once('#') {
                        Some((f, a)) => (f, Some(a)),
                        None => (target.as_str(), None),
                    };
                    let resolved = if file.is_empty() {
                        Some(std::path::PathBuf::from(&doc))
                    } else {
                        resolve(&base, file)
                    };
                    let Some(resolved) = resolved.filter(|r| exists_exactly(root, r)) else {
                        problems.push(format!("{doc}:{n}: {target} leads to no file"));
                        continue;
                    };
                    let Some(fragment) = fragment.filter(|a| !a.is_empty()) else {
                        continue;
                    };
                    let anchors = if file.is_empty() {
                        own.clone()
                    } else {
                        fragments(&root.join(&resolved))
                    };
                    let checkable = resolved
                        .extension()
                        .is_some_and(|e| e == "md" || e == "adoc");
                    if checkable
                        && (!file.is_empty() || !adoc)
                        && !anchors.iter().any(|a| a == fragment)
                    {
                        problems.push(format!("{doc}:{n}: {target} names no anchor there"));
                    }
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// The user guides name the version in Cargo.toml, and the changelog has a section for it.
    #[test]
    fn documents_name_the_version_in_cargo_toml() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let version = env!("CARGO_PKG_VERSION");
        for guide in ["docs/user-guide.adoc", "docs/user-guide.zh-TW.adoc"] {
            let text = std::fs::read_to_string(root.join(guide)).unwrap();
            let named = text
                .lines()
                .find_map(|l| l.strip_prefix(":revnumber:"))
                .map(str::trim);
            assert_eq!(
                named,
                Some(version),
                "{guide}: :revnumber: is not {version}"
            );
        }
        let changelog = std::fs::read_to_string(root.join("CHANGELOG.md")).unwrap();
        assert!(
            changelog
                .lines()
                .any(|l| l.starts_with(&format!("## [{version}]"))),
            "CHANGELOG.md has no section for {version}"
        );
    }

    /// The JSON examples of the documents, and of the notes on the job samples: where each
    /// starts, the lines just before it, and its text. In Markdown a ```` ```json ```` block,
    /// in AsciiDoc a `[source,json]` listing.
    fn json_examples() -> Vec<(String, String, String)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut docs = linked_documents();
        let mut notes: Vec<String> = std::fs::read_dir(root.join("samples/jobs"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".md"))
            .map(|n| format!("samples/jobs/{n}"))
            .collect();
        notes.sort();
        docs.extend(notes);
        let mut out = Vec::new();
        for doc in docs {
            let text = std::fs::read_to_string(root.join(&doc)).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            let mut i = 0;
            while i < lines.len() {
                let l = lines[i].trim();
                let start = if l.starts_with("```json") {
                    i + 1
                } else if l.starts_with("[source,json")
                    && lines.get(i + 1).map(|n| n.trim()) == Some("----")
                {
                    i + 2
                } else {
                    i += 1;
                    continue;
                };
                let markdown = start == i + 1;
                let end = (start..lines.len())
                    .find(|&j| {
                        let t = lines[j].trim();
                        if markdown {
                            t.starts_with("```")
                        } else {
                            t == "----"
                        }
                    })
                    .unwrap_or_else(|| panic!("{doc}:{}: the block does not end", i + 1));
                let before = lines[i.saturating_sub(4)..i].join("\n");
                out.push((
                    format!("{doc}:{}", i + 1),
                    before,
                    lines[start..end].join("\n"),
                ));
                i = end + 1;
            }
        }
        out
    }

    /// The keys of `example` that `known` does not have, as paths such as `jobs[].error`. An
    /// array's elements are compared with the first element of `known`'s.
    fn unknown_keys(
        example: &serde_json::Value,
        known: &serde_json::Value,
        at: &str,
        out: &mut Vec<String>,
    ) {
        use serde_json::Value;
        match (example, known) {
            (Value::Object(e), Value::Object(k)) => {
                for (key, v) in e {
                    let path = if at.is_empty() {
                        key.clone()
                    } else {
                        format!("{at}.{key}")
                    };
                    match k.get(key) {
                        Some(kv) => unknown_keys(v, kv, &path, out),
                        None => out.push(path),
                    }
                }
            }
            (Value::Array(e), Value::Array(k)) => {
                if let Some(first) = k.first() {
                    for v in e {
                        unknown_keys(v, first, &format!("{at}[]"), out);
                    }
                }
            }
            _ => {}
        }
    }

    /// Every JSON example in the documents is a file the program reads, which it reads without
    /// error, or output it writes, with no key it does not write. An example said to be a file of
    /// the samples (`` `samples/...` `` just before it) is that file. The job and rules files
    /// of the samples are read too.
    #[test]
    fn documents_show_json_that_the_program_reads_or_writes() {
        use serde_json::Value;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        // What the program writes, with every field that can be left out given.
        let sync = || crate::SyncReport {
            status: "recovery_required",
            problem: Some(crate::core::problem::Problem::RecoveryNeeded),
            changes: 1,
            messages: vec!["a.txt: reason".into()],
            journals: vec!["journal".into()],
        };
        let sync_report = serde_json::to_value(sync()).unwrap();
        let jobs_report = serde_json::to_value(crate::JobsReport {
            exit_code: 2,
            jobs: vec![crate::JobReport {
                name: "job".into(),
                kind: "sync",
                exit_code: 2,
                error: Some("error".into()),
                sync: Some(sync()),
            }],
            not_run: vec!["later".into()],
            stopped: true,
        })
        .unwrap();
        let sample = regex::Regex::new(r"`(samples/[^`]+\.(?:oxjob|oxrules|json))`").unwrap();
        let check = |at: &str, text: &str| -> Vec<String> {
            let mut problems = Vec::new();
            let value: Value = match serde_json::from_str(text) {
                Ok(v) => v,
                Err(e) => return vec![format!("{at}: not JSON: {e}")],
            };
            let has = |k: &str| value.get(k).is_some();
            let mut unknown = Vec::new();
            if has("jobs") && has("version") {
                if let Err(e) = crate::core::job::JobFile::parse(text) {
                    problems.push(format!("{at}: not a job file: {e}"));
                }
            } else if has("jobs") && has("exit_code") {
                unknown_keys(&value, &jobs_report, "", &mut unknown);
            } else if has("status") {
                unknown_keys(&value, &sync_report, "", &mut unknown);
            } else if has("light") || has("dark") {
                if let Err(e) = crate::ui::theme_file::import(text) {
                    problems.push(format!("{at}: not a theme file: {e:?}"));
                }
            } else if has("version") && has("checks") {
                if let Err(e) = crate::core::policy::Policy::parse(text) {
                    problems.push(format!("{at}: not a policy: {e:#}"));
                }
            } else if ["ignore_lines", "substitutions", "ignore_blocks", "compare"]
                .iter()
                .any(|k| has(k))
            {
                match serde_json::from_value::<crate::core::rules::RuleSet>(value.clone()) {
                    Ok(set) => unknown_keys(
                        &value,
                        &serde_json::to_value(&set).unwrap(),
                        "",
                        &mut unknown,
                    ),
                    Err(e) => problems.push(format!("{at}: not a rules file: {e}")),
                }
            } else if has("version") && ["ignore", "arrays", "schema"].iter().any(|k| has(k)) {
                if let Err(e) = crate::core::semantic::profile::Profile::parse(text) {
                    problems.push(format!("{at}: not a semantic profile: {e:#}"));
                }
            } else if has("version") && ["table", "sheets"].iter().any(|k| has(k)) {
                if let Err(e) = crate::core::table_report::TableProfile::parse(text) {
                    problems.push(format!("{at}: not a table profile: {e:#}"));
                }
            } else {
                problems.push(format!(
                    "{at}: JSON of no kind this test knows; add how to check it"
                ));
            }
            for k in unknown {
                problems.push(format!("{at}: the program does not read or write `{k}`"));
            }
            problems
        };
        let mut problems = Vec::new();
        for (at, before, text) in json_examples() {
            problems.extend(check(&at, &text));
            // "This is `samples/rules/Build logs.oxrules`:" and the like.
            if let Some(c) = sample.captures_iter(&before).last() {
                let file = std::fs::read_to_string(root.join(&c[1]))
                    .unwrap_or_else(|e| panic!("{at}: {}: {e}", &c[1]));
                let same = serde_json::from_str::<Value>(&file).ok()
                    == serde_json::from_str::<Value>(&text).ok();
                if !same {
                    problems.push(format!("{at}: not the same as {}", &c[1]));
                }
            }
        }
        for dir in ["samples/jobs", "samples/rules"] {
            for e in std::fs::read_dir(root.join(dir)).unwrap() {
                let path = e.unwrap().path();
                if path
                    .extension()
                    .is_some_and(|x| x == "oxjob" || x == "oxrules")
                {
                    let text = std::fs::read_to_string(&path).unwrap();
                    problems.extend(check(&path.display().to_string(), &text));
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// Every `--option` the documents name is the program's own, or another program's listed
    /// here, so that a renamed or mistyped option is found; and both user guides describe each
    /// option `--help` shows. The changelog is read for the version in `Cargo.toml` only: the
    /// older sections name options as they were then.
    #[test]
    fn documents_name_the_programs_own_options() {
        use clap::CommandFactory;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut cmd = crate::Cli::command();
        cmd.build();
        let mut own = std::collections::HashSet::new();
        let mut shown = Vec::new();
        for a in cmd.get_arguments() {
            let Some(long) = a.get_long() else {
                continue;
            };
            own.insert(format!("--{long}"));
            if !a.is_hide_set() {
                shown.push(format!("--{long}"));
            }
            for alias in a.get_all_aliases().into_iter().flatten() {
                own.insert(format!("--{alias}"));
            }
        }
        // Options of the other programs the documents show, by program.
        let others: &[(&str, &[&str])] = &[
            (
                "AppImage",
                &["--appimage-extract", "--appimage-extract-and-run"],
            ),
            (
                "cargo and the test harness",
                &[
                    "--bin",
                    "--ignored",
                    "--locked",
                    "--nocapture",
                    "--offline",
                    "--release",
                    "--test",
                    "--test-threads",
                ],
            ),
            (
                "git",
                &[
                    "--abort",
                    "--cached",
                    "--continue",
                    "--dir-diff",
                    "--ff-only",
                    "--force",
                    "--global",
                    "--no-prompt",
                    "--oneline",
                    "--tags",
                    "--tool",
                ],
            ),
            ("gh", &["--jq", "--ref"]),
            ("hg", &["--list", "--template"]),
            (
                "svn",
                &["--accept", "--diff-cmd", "--non-interactive", "--xml"],
            ),
            ("shasum, sha256sum", &["--ignore-missing"]),
            (
                "codesign, spctl, notarytool",
                &[
                    "--assess",
                    "--deep",
                    "--master-enable",
                    "--options",
                    "--status",
                    "--strict",
                    "--timestamp",
                    "--type",
                    "--verify",
                    "--wait",
                ],
            ),
            ("scripts/bench-baseline.sh", &["--large", "--quick"]),
        ];
        let other: std::collections::HashSet<&str> =
            others.iter().flat_map(|(_, o)| o.iter().copied()).collect();
        let option = regex::Regex::new(r"(?:^|[^\w-])(--[a-z][a-z0-9-]*)").unwrap();
        let version = env!("CARGO_PKG_VERSION");
        let mut problems = Vec::new();
        for doc in linked_documents() {
            let text = std::fs::read_to_string(root.join(&doc)).unwrap();
            let mut current = doc != "CHANGELOG.md";
            for (n, line) in text.lines().enumerate() {
                if doc == "CHANGELOG.md" && line.starts_with("## [") {
                    current = line.starts_with(&format!("## [{version}]"));
                }
                if !current {
                    continue;
                }
                for c in option.captures_iter(line) {
                    let name = &c[1];
                    if !own.contains(name) && !other.contains(name) {
                        problems.push(format!(
                            "{doc}:{}: {name} is not an option of oxidemerge; fix it, or add \
                             the program it belongs to in this test",
                            n + 1
                        ));
                    }
                }
            }
        }
        let named = |text: &str, name: &str| {
            regex::Regex::new(&format!(r"{}(?:[^\w-]|$)", regex::escape(name)))
                .unwrap()
                .is_match(text)
        };
        for guide in ["docs/user-guide.adoc", "docs/user-guide.zh-TW.adoc"] {
            let text = std::fs::read_to_string(root.join(guide)).unwrap();
            for name in &shown {
                if !named(&text, name) {
                    problems.push(format!("{guide} does not describe {name}"));
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// The user guides' option tables give each option what `--help` gives it: the name of its
    /// value (`--report <FILE>`; `--dl`, `--dm`, `--dr <TEXT>` names it once for the three), no
    /// value for a switch, and, where it has one, its default in the description.
    #[test]
    fn user_guides_give_each_option_its_value_and_default() {
        use clap::CommandFactory;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut cmd = crate::Cli::command();
        cmd.build();
        // By long name and alias: the value it takes, if any, and its default.
        let mut options = std::collections::HashMap::new();
        for a in cmd.get_arguments() {
            let Some(long) = a.get_long() else {
                continue;
            };
            let value = a.get_action().takes_values().then(|| {
                a.get_value_names().map_or_else(
                    || a.get_id().as_str().to_uppercase(),
                    |names| {
                        names
                            .iter()
                            .map(|n| n.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    },
                )
            });
            // A switch's default, off, goes without saying.
            let default: Vec<String> = if a.get_action().takes_values() {
                a.get_default_values()
                    .iter()
                    .map(|v| v.to_string_lossy().into_owned())
                    .collect()
            } else {
                Vec::new()
            };
            let names = std::iter::once(long).chain(a.get_all_aliases().into_iter().flatten());
            for name in names {
                options.insert(format!("--{name}"), (value.clone(), default.clone()));
            }
        }
        // A cell of option names alone: code spans with commas between them.
        let cell = regex::Regex::new(r"^\|(`[^`]+`(?:(?:,|、)\s*`[^`]+`)*)\s*$").unwrap();
        let span = regex::Regex::new(r"`(--[a-z][a-z0-9-]*)((?: <[^>]+>)*)`").unwrap();
        let mut problems = Vec::new();
        let mut checked = 0;
        for guide in ["docs/user-guide.adoc", "docs/user-guide.zh-TW.adoc"] {
            let text = std::fs::read_to_string(root.join(guide)).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            for (n, line) in lines.iter().enumerate() {
                let Some(c) = cell.captures(line) else {
                    continue;
                };
                let at = format!("{guide}:{}", n + 1);
                // The description: the lines after it, to a blank line or the next cell.
                let description = lines[n + 1..]
                    .iter()
                    .take_while(|l| !l.trim().is_empty() && !cell.is_match(l))
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" ");
                let named: Vec<(String, String)> = span
                    .captures_iter(&c[1])
                    .map(|s| (s[1].to_string(), s[2].replace(['<', '>'], "").trim().into()))
                    .collect();
                for (i, (name, shown)) in named.iter().enumerate() {
                    let Some((value, default)) = options.get(name) else {
                        continue;
                    };
                    checked += 1;
                    // A name with no value of its own takes the next one's in the cell.
                    let shown = named[i..]
                        .iter()
                        .map(|(_, v)| v.as_str())
                        .find(|v| !v.is_empty())
                        .filter(|_| value.is_some() || !shown.is_empty())
                        .unwrap_or("");
                    match value {
                        Some(v) if shown.is_empty() => problems.push(format!(
                            "{at}: {name} takes a value, <{v}>, but is shown with none"
                        )),
                        Some(v) if v != shown => problems.push(format!(
                            "{at}: {name} is shown with <{shown}>, but --help names its value <{v}>"
                        )),
                        None if !shown.is_empty() => problems.push(format!(
                            "{at}: {name} takes no value, but is shown with <{shown}>"
                        )),
                        _ => {}
                    }
                    for d in default {
                        let says = description.contains("default") || description.contains("預設");
                        let token = regex::Regex::new(&format!(
                            r"(?:^|[^\w.]){}\.?(?:[^\w.]|$)",
                            regex::escape(d)
                        ))
                        .unwrap();
                        if !says || !token.is_match(&description) {
                            problems.push(format!(
                                "{at}: the description of {name} does not give its default, {d}"
                            ));
                        }
                    }
                }
            }
        }
        assert!(
            checked > 100,
            "the test finds only {checked} options in the guides"
        );
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// The user guides' examples use the files in `samples`: each one they name is there, and the
    /// step-by-step chapters of both guides name the same ones, section by section.
    #[test]
    fn user_guides_name_samples_that_exist() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let sample = regex::Regex::new(r"(?:^|[^\w/])(samples(?:/[\w.-]*\w)+)").unwrap();
        // The file a line names: the match, or a name with spaces in it that starts with it.
        let exists = |line: &str, at: regex::Match| {
            let folder = std::path::Path::new(at.as_str()).parent().unwrap();
            root.join(at.as_str()).exists()
                || std::fs::read_dir(root.join(folder)).is_ok_and(|entries| {
                    entries.flatten().any(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        line[at.start()..].starts_with(&format!("{}/{name}", folder.display()))
                    })
                })
        };
        let mut problems = Vec::new();
        let mut steps = Vec::new();
        for guide in ["docs/user-guide.adoc", "docs/user-guide.zh-TW.adoc"] {
            let text = std::fs::read_to_string(root.join(guide)).unwrap();
            let mut section = None;
            // By the anchor of a step-by-step section: the samples it names, in order.
            let mut named: Vec<(String, Vec<String>)> = Vec::new();
            for (n, line) in text.lines().enumerate() {
                if let Some(id) = line.strip_prefix("[[").and_then(|l| l.strip_suffix("]]")) {
                    section = id.starts_with("wf-").then(|| {
                        named.push((id.to_string(), Vec::new()));
                        named.len() - 1
                    });
                }
                for m in sample.captures_iter(line).filter_map(|c| c.get(1)) {
                    if !exists(line, m) {
                        problems.push(format!("{guide}:{}: no {}", n + 1, m.as_str()));
                    }
                    if let Some(i) = section {
                        named[i].1.push(m.as_str().to_string());
                    }
                }
            }
            steps.push(named);
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        assert!(
            steps[0].len() >= 15 && steps[0].iter().any(|(_, files)| !files.is_empty()),
            "the test finds only {} step-by-step sections",
            steps[0].len()
        );
        assert_eq!(steps[0], steps[1]);
    }

    /// The menu paths that the documents name, such as *View → Word wrap*, are the interface's
    /// own: each part is a text of that language's pack. A renamed menu, command or option fails
    /// here in every document that sends a reader to it. Of the changelog, only the section for
    /// the version in `Cargo.toml` is read.
    #[test]
    fn documents_name_menu_paths_as_the_interface_shows_them() {
        // The menus of other programs, and what is written with an arrow but is no menu.
        const OTHERS: &[&str] = &[
            "System Settings → Privacy & Security",
            "System Settings → Privacy & Security → Files and Folders",
            "系統設定 → 隱私權與安全性",
            "系統設定 → 隱私權與安全性 → 檔案和資料夾",
            "P4V → Preferences",
            "Edit → Preferences",
            "Preferences → Merge",
            "Actions → Resolving → Resolve...",
            "Control-click → Open",
            "舊名稱 → 新名稱",
        ];
        let plain = |s: &str| {
            let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
            s.trim_matches('*')
                .trim_end_matches(['.', '…', ':', '：'])
                .to_string()
        };
        let texts = |code: &str| -> std::collections::HashSet<String> {
            let (_, json) = embedded_tables().iter().find(|(c, _)| *c == code).unwrap();
            let pack: std::collections::HashMap<String, String> =
                serde_json::from_str(json).unwrap();
            pack.values().map(|v| plain(v)).collect()
        };
        let packs = [texts("en"), texts("zh-TW")];
        // Names stand between asterisks, or in Chinese between 「 and 」. A name can go over two
        // lines. An asterisk before a space is a list, or the end of a name; one that ends a name
        // must not reach over a Chinese name to the next asterisk.
        let written = [
            regex::Regex::new(r"\*{1,2}([^\s*][^*「」]{0,100}?→[^*「」]{1,100}?)\*").unwrap(),
            regex::Regex::new(r"「([^「」]{1,100}?→[^「」]{1,100}?)」").unwrap(),
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let version = concat!("## [", env!("CARGO_PKG_VERSION"), "]");
        let mut documents = linked_documents();
        documents.extend(["samples/web/README.md", "samples/jobs/README.md"].map(String::from));
        let mut found = [0, 0];
        let mut problems = Vec::new();
        for doc in documents {
            let mut text = std::fs::read_to_string(root.join(&doc))
                .unwrap()
                .replace("\r\n", "\n");
            if doc == "CHANGELOG.md" {
                let start = text.find(version).unwrap();
                let end = text[start + 1..]
                    .find("\n## [")
                    .map_or(text.len(), |e| start + 1 + e);
                // The lines before keep their numbers.
                text = "\n".repeat(text[..start].matches('\n').count()) + &text[start..end];
            }
            for m in written.iter().flat_map(|w| w.captures_iter(&text)) {
                let (whole, path) = (m.get(0).unwrap(), plain(&m[1]));
                if path.contains("kbd:") || m[1].contains("\n\n") {
                    continue;
                }
                let chinese = doc.contains("zh-TW") || m[0].starts_with('「');
                let pack = &packs[usize::from(chinese)];
                found[usize::from(chinese)] += 1;
                if OTHERS.contains(&m[1].trim_matches('*'))
                    || OTHERS.iter().any(|o| plain(o) == path)
                    || pack.contains(&path)
                {
                    continue;
                }
                let line = text[..whole.start()].matches('\n').count() + 1;
                for part in path.split('→').map(plain).filter(|p| !pack.contains(p)) {
                    problems.push(format!(
                        "{doc}:{line}: {path}: the interface has no {part:?}; name it as in \
                         lang/{}.json, or add another program's menu in this test",
                        if chinese { "zh-TW" } else { "en" }
                    ));
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        assert!(
            found.iter().all(|n| *n > 100),
            "the test finds only {found:?} menu paths"
        );
    }

    /// The shortcut tables of both user guides list every key of the program (`BINDINGS`), and no
    /// key that neither it nor the *Help & Shortcuts* window has, in the same order in both.
    #[test]
    fn user_guides_list_the_programs_shortcuts() {
        // Written for one system beside the key of the others, as its own program shows them.
        const ON_ONE_SYSTEM: &[&str] = &["Ctrl+H", "Cmd+Alt+F", "Alt+F4", "Cmd+Q"];
        // Keys of a text field that the window has no line for, and names of keys on a Mac.
        const EDITING: &[&str] = &[
            "Alt",
            "Backspace",
            "Ctrl",
            "Ctrl+Backspace",
            "Ctrl+Delete",
            "Ctrl+X",
            "Ctrl+←",
            "Ctrl+→",
            "Option",
            "Option+Backspace",
            "Option+Delete",
            "Option+←",
            "Option+→",
            "Shift",
            "Shift+←",
            "Shift+→",
            "⌘",
            "⌥",
        ];
        // Control keeps its name in the program because ⌘Tab is the system's.
        let same = |k: &str| k.replace("Control+", "Ctrl+").replace('−', "-");
        let bound: Vec<String> = crate::ui::commands::BINDINGS
            .iter()
            .map(|b| b.written)
            // Replace and Exit have another key on macOS; Ctrl+= is Ctrl++ without Shift.
            .filter(|w| !["Ctrl+H", "Ctrl+Alt+F", "Alt+F4", "Ctrl+Q", "Ctrl+="].contains(w))
            .map(same)
            .chain(ON_ONE_SYSTEM.iter().map(|k| k.to_string()))
            .collect();
        let known: std::collections::HashSet<String> = bound
            .iter()
            .cloned()
            .chain(crate::ui::help::keys().iter().map(|k| same(k)))
            .chain(EDITING.iter().map(|k| k.to_string()))
            .collect();
        let key = regex::Regex::new(r"kbd:\[((?:\\\]|[^\]])+)\]").unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut problems = Vec::new();
        let listed = ["docs/user-guide.adoc", "docs/user-guide.zh-TW.adoc"].map(|guide| {
            let text = std::fs::read_to_string(root.join(guide)).unwrap();
            let start = text.find("[[keyboard-shortcuts]]").unwrap();
            let end = start + text[start..].find("[[troubleshooting]]").unwrap();
            let keys: Vec<String> = key
                .captures_iter(&text[start..end])
                .map(|c| c[1].replace("{plus}", "+").replace("\\]", "]"))
                .collect();
            for k in bound.iter().filter(|k| !keys.contains(k)) {
                problems.push(format!("{guide}: the shortcut tables leave out {k}"));
            }
            for k in keys.iter().filter(|k| !known.contains(*k)) {
                problems.push(format!("{guide}: {k} is no key of the program"));
            }
            keys
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        assert_eq!(listed[0], listed[1]);
    }

    /// Every file in `samples/` is described: a README there names it, or a folder it is in. And
    /// each file in the table of `samples/README.md` is on one of the sides that it compares.
    #[test]
    fn every_sample_is_described() {
        let samples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
        let read = |name: &str| std::fs::read_to_string(samples.join(name)).unwrap();
        let page = read("README.md");
        let pages = page.clone() + &read("web/README.md") + &read("jobs/README.md");
        let said = |name: &str| pages.contains(name);
        let mut problems = Vec::new();
        let mut folders = vec![samples.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if name.starts_with('.') || said(&name) {
                    continue;
                }
                // Its folders, without the first one and the sides: `web/images` of
                // `samples/left/web/images`.
                let inside = path.parent().unwrap().strip_prefix(&samples).unwrap();
                let mut at = String::new();
                let in_a_folder_named = inside
                    .components()
                    .skip(1)
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .filter(|c| !["left", "base", "right"].contains(&c.as_str()))
                    .any(|c| {
                        at = if at.is_empty() {
                            c
                        } else {
                            format!("{at}/{c}")
                        };
                        said(&format!("`{at}`")) || said(&format!("`{at}/`"))
                    });
                if !in_a_folder_named {
                    problems.push(format!(
                        "samples/{}/{name}: no README in samples/ says what it shows",
                        inside.display()
                    ));
                }
            }
        }
        let name = regex::Regex::new(r"`([\w./-]+)`").unwrap();
        let rows = page.lines().skip_while(|l| !l.starts_with("| Files |"));
        let mut listed = 0;
        for row in rows.skip(2).take_while(|l| l.starts_with('|')) {
            for file in name.captures_iter(row.split('|').nth(1).unwrap()) {
                listed += 1;
                if !["left", "right"]
                    .map(|s| samples.join(s).join(&file[1]))
                    .iter()
                    .any(|p| p.exists())
                {
                    problems.push(format!("samples/README.md: no {}", &file[1]));
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        assert!(
            listed >= 25,
            "the test finds only {listed} files in the table"
        );
    }

    /// The pictures of the user guides: both guides show the same pictures in the same order,
    /// each from its own language's folder, `docs/images/en` or `docs/images/zh-TW`; every
    /// picture in those folders is shown, and is one that `scripts/doc-screenshots.sh` takes, or
    /// one taken by hand; and both READMEs show the same pictures.
    /// Every picture has a caption and a text for screen readers, and one line in
    /// `docs/images/pictures.tsv`, which says what program and system it is from.
    /// Whether a picture still matches the program is for a person to see (see the release
    /// steps in the development guide).
    #[test]
    fn user_guides_show_the_pictures_the_screenshot_script_takes() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let script = std::fs::read_to_string(root.join("scripts/doc-screenshots.sh")).unwrap();
        let recipe = regex::Regex::new(r#""\$recipe" ([a-z0-9-]+)"#).unwrap();
        let taken: std::collections::BTreeSet<String> = recipe
            .captures_iter(&script)
            .map(|c| format!("{}.png", &c[1]))
            .collect();
        assert!(
            taken.len() > 10,
            "the test no longer finds the script's pictures"
        );
        // Perforce's own program, which the script does not start, and the windows with the title
        // bars of Windows and Linux, which the script's pictures leave out.
        let by_hand = [
            "linux.png",
            "p4v-diff-prefs.png",
            "p4v-merge-prefs.png",
            "p4v-resolve.png",
            "windows.png",
        ];
        let image = regex::Regex::new(r"image::?([^\s\[:][^\s\[]*)\[").unwrap();
        let block = regex::Regex::new(r"^image::(\S+?)\[(.*)\]$").unwrap();
        let title = regex::Regex::new(r"^\.[^.\s]").unwrap();
        let mut problems = Vec::new();
        let list = std::fs::read_to_string(root.join("docs/images/pictures.tsv")).unwrap();
        let mut listed: Vec<String> = Vec::new();
        for line in list.lines().skip(1) {
            let cells: Vec<&str> = line.split('\t').collect();
            // What was compared may be empty: the start page compares nothing.
            if cells.len() != 5 || cells[..4].iter().any(|c| c.trim().is_empty()) {
                problems.push(format!(
                    "docs/images/pictures.tsv: {line:?} is not a full line"
                ));
            }
            listed.push(format!("{}.png", cells[0]));
        }
        let mut expected: Vec<String> = taken.iter().cloned().collect();
        expected.extend(by_hand.iter().map(|n| n.to_string()));
        for names in [&mut listed, &mut expected] {
            names.sort();
        }
        if listed != expected {
            problems.push(format!(
                "docs/images/pictures.tsv does not list each picture once: {listed:?}"
            ));
        }
        let mut shown_by = Vec::new();
        for (guide, lang) in [
            ("docs/user-guide.adoc", "en"),
            ("docs/user-guide.zh-TW.adoc", "zh-TW"),
        ] {
            let text = std::fs::read_to_string(root.join(guide)).unwrap();
            let dir = text
                .lines()
                .find_map(|l| l.strip_prefix(":imagesdir:"))
                .map(str::trim);
            if dir != Some(format!("images/{lang}").as_str()) {
                problems.push(format!("{guide}: :imagesdir: is not images/{lang}"));
            }
            let shown: Vec<String> = prose_lines(&text, true)
                .iter()
                .flat_map(|(_, _, l)| {
                    image
                        .captures_iter(l)
                        .map(|c| c[1].to_string())
                        .collect::<Vec<_>>()
                })
                .collect();
            let lines: Vec<&str> = text.lines().collect();
            for (n, line) in lines.iter().enumerate() {
                let Some(c) = block.captures(line) else {
                    continue;
                };
                let (at, alt) = (format!("{guide}:{}: {}", n + 1, &c[1]), &c[2]);
                if !n.checked_sub(1).is_some_and(|k| title.is_match(lines[k])) {
                    problems.push(format!("{at} has no caption"));
                }
                if alt.trim_matches('"').trim().is_empty() {
                    problems.push(format!("{at} has no text for screen readers"));
                }
                let chinese = |s: &str| s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
                let caption = if n > 0 { lines[n - 1] } else { "" };
                // P4V's own window is English in both guides, and so is the menu path to it.
                if lang == "zh-TW"
                    && !(chinese(alt) && (chinese(caption) || c[1].starts_with("p4v-")))
                {
                    problems.push(format!("{at}: the caption or the text is not in Chinese"));
                }
                // Outside quotes the comma ends the text, and the rest becomes its width.
                if alt.contains(',') && !(alt.starts_with('"') && alt.ends_with('"')) {
                    problems.push(format!("{at}: the text has a comma, so it needs quotes"));
                }
            }
            let folder = root.join("docs/images").join(lang);
            let files: std::collections::BTreeSet<String> = std::fs::read_dir(&folder)
                .unwrap()
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| !n.starts_with('.'))
                .collect();
            for f in &files {
                if !shown.contains(f) {
                    problems.push(format!("docs/images/{lang}/{f} is not shown in {guide}"));
                }
                if !taken.contains(f) && !by_hand.contains(&f.as_str()) {
                    problems.push(format!(
                        "docs/images/{lang}/{f} is not a picture scripts/doc-screenshots.sh \
                         takes: add it there, or to the pictures taken by hand in this test"
                    ));
                }
            }
            for f in taken.iter().map(String::as_str).chain(by_hand) {
                if !files.contains(f) {
                    problems.push(format!("docs/images/{lang}/{f} is missing"));
                }
            }
            shown_by.push((guide, shown));
        }
        if shown_by[0].1 != shown_by[1].1 {
            problems.push(format!(
                "{} and {} do not show the same pictures in the same order",
                shown_by[0].0, shown_by[1].0
            ));
        }
        let readme_pictures = |doc: &str| {
            let text = std::fs::read_to_string(root.join(doc)).unwrap();
            let picture = regex::Regex::new(r#"(?:src="|\]\()(images/[^")\s]+)"#).unwrap();
            prose_lines(&text, false)
                .iter()
                .flat_map(|(_, _, l)| {
                    picture
                        .captures_iter(l)
                        .map(|c| c[1].to_string())
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        if readme_pictures("README.md") != readme_pictures("README_zh-TW.md") {
            problems.push("README.md and README_zh-TW.md show different pictures".into());
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// The extensions that both formats pages list are the ones the program goes by, a new one
    /// included, with what they say of the Formatted view and of signed packages; the READMEs, the
    /// feature comparison and the guides' chapters on file types name no other.
    #[test]
    fn the_formats_pages_list_the_extensions_the_program_reads() {
        use crate::core::{archive, extract, prettify, semantic, table, text};
        use std::collections::BTreeSet;
        type Names = BTreeSet<String>;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
        let name = regex::Regex::new(r"`\*?\.([a-z0-9]+(?:\.[a-z0-9]+)?)`").unwrap();
        let names =
            |text: &str| -> Names { name.captures_iter(text).map(|c| c[1].to_string()).collect() };
        let known = |lists: &[&[&str]]| -> Names {
            lists.concat().into_iter().map(str::to_string).collect()
        };
        let table_rows = |section: &str| -> Vec<String> {
            let rows = section
                .lines()
                .map(str::trim)
                .filter(|l| l.starts_with('|'));
            rows.map(str::to_string).collect()
        };
        let read_as = |wanted: &dyn Fn(extract::Kind) -> bool| -> Names {
            let kinds = extract::EXTENSIONS.iter().filter(|(k, _)| wanted(*k));
            known(&kinds.map(|(_, list)| *list).collect::<Vec<_>>())
        };
        let mut listed = Names::new();
        for (page, yes) in [
            ("docs/supported-formats.md", "Yes"),
            ("docs/supported-formats.zh-TW.md", "有"),
        ] {
            let text = read(page);
            // By place, as the headings are translated: the structure test keeps them in step.
            let sections: Vec<&str> = text.split("\n## ").collect();
            let english = read("docs/supported-formats.md");
            let section = |heading: &str| {
                let at = english.split("\n## ").position(|s| s.starts_with(heading));
                sections[at.unwrap_or_else(|| panic!("no section {heading:?}"))]
            };
            use extract::Kind::{Elf, Notebook};
            let documents = section("Documents, workbooks");
            let rows = table_rows(documents);
            assert_eq!(
                names(&rows.concat()),
                read_as(&|k| !matches!(k, Elf | Notebook)),
                "{page}: documents"
            );
            for row in rows.iter().filter(|r| name.is_match(r)) {
                let formatted = row.split('|').nth(4).unwrap().trim().starts_with(yes);
                for ext in names(row) {
                    let path = std::path::PathBuf::from(format!("x.{ext}"));
                    let has = crate::ui::text_view::has_formatted_view(&path);
                    assert_eq!(has, formatted, "{page}: the Formatted view of .{ext}");
                }
            }
            assert_eq!(names(section("Jupyter")), read_as(&|k| k == Notebook));
            assert_eq!(names(section("ELF")), read_as(&|k| k == Elf));
            assert_eq!(names(section("Images")), known(&[text::IMAGE_EXTS]));
            assert_eq!(
                names(section("Structured data")),
                known(&[
                    prettify::JSON_EXTS,
                    prettify::XML_EXTS,
                    &["toml", "yaml", "yml"]
                ]),
                "{page}: structured data"
            );
            for ext in ["json", "xml", "toml", "yaml", "yml"] {
                assert!(semantic::Format::of_extension(ext).is_some());
            }
            for ext in names(section("Tables")) {
                let path = std::path::PathBuf::from(format!("x.{ext}"));
                assert!(table::delimiter_for(&path).is_some(), "{page}: .{ext}");
            }
            let archives = table_rows(section("Archives"));
            let suffixes: Vec<&str> = archive::suffixes()
                .map(|s| s.trim_start_matches('.'))
                .collect();
            assert_eq!(
                names(&archives.concat()),
                known(&[archive::ZIP_EXTS, &suffixes]),
                "{page}: archives"
            );
            assert!(
                archives
                    .iter()
                    .any(|r| names(r) == known(&[archive::SIGNED_EXTS])),
                "{page}: signed packages"
            );
            listed.extend(names(&text));
        }
        // Files of OxideMerge's own, of other programs, and tables inside an ELF file.
        let other = known(&[&["bak", "dynsym", "flt", "oxsettings", "symtab", "zsync"]]);
        let chapters = |guide: &str| {
            let text = read(guide);
            let from = text.find("\n[[archives]]").unwrap();
            let to = text.find("\n[[web-comparison]]").unwrap();
            text[from..to].to_string()
        };
        for (document, text) in [
            ("README.md", read("README.md")),
            ("README_zh-TW.md", read("README_zh-TW.md")),
            (
                "the feature comparison",
                read("docs/OxideMerge_Feature_Comparison.md"),
            ),
            (
                "the Chinese feature comparison",
                read("docs/OxideMerge_Feature_Comparison.zh-TW.md"),
            ),
            ("the user guide", chapters("docs/user-guide.adoc")),
            (
                "the Chinese user guide",
                chapters("docs/user-guide.zh-TW.adoc"),
            ),
        ] {
            let unknown: Vec<String> = names(&text)
                .into_iter()
                .filter(|n| !listed.contains(n) && !other.contains(n))
                .collect();
            assert!(
                unknown.is_empty(),
                "{document} names {unknown:?}, which the formats page does not"
            );
        }
    }

    /// The daily CI run picks its checks from the files changed (`scripts/classify-changes.sh`,
    /// run by `.github/workflows/ci.yml`): a change to documents alone runs the document checks
    /// without the build, and one to code runs both, also when the change is mixed, only to
    /// pictures, only to the feature comparison, or a rename. Nothing is fetched.
    #[cfg(unix)]
    #[test]
    fn ci_runs_the_document_checks_for_each_kind_of_change() {
        use std::io::Write;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let classify = |files: &[&str]| {
            let mut child = std::process::Command::new("bash")
                .arg(root.join("scripts/classify-changes.sh"))
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("bash runs");
            let mut input = child.stdin.take().unwrap();
            for f in files {
                writeln!(input, "{f}").unwrap();
            }
            drop(input);
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "{files:?}");
            let text = String::from_utf8(out.stdout).unwrap();
            let set = |key: &str| {
                text.lines()
                    .find_map(|l| l.strip_prefix(key))
                    .unwrap_or_else(|| panic!("no {key} for {files:?}: {text}"))
                    == "true"
            };
            (set("code="), set("docs="))
        };
        // What changed, the names the comparison lists (both for a rename), and whether the
        // code checks and the document checks run.
        let cases: &[(&str, &[&str], bool, bool)] = &[
            (
                "documents only",
                &["README_zh-TW.md", "docs/user-guide.zh-TW.adoc"],
                false,
                true,
            ),
            (
                "documents and code",
                &["docs/user-guide.adoc", "src/main.rs"],
                true,
                true,
            ),
            (
                "pictures only",
                &["docs/images/en/start.png", "docs/images/zh-TW/start.png"],
                false,
                true,
            ),
            (
                "the feature comparison only",
                &["docs/OxideMerge_Feature_Comparison.md"],
                false,
                true,
            ),
            (
                "the pages on the samples only",
                &["samples/README.md", "samples/web/README.md"],
                false,
                true,
            ),
            ("a sample", &["samples/left/data.csv"], true, false),
            (
                "the patched title bar library",
                &["vendor/sctk-adwaita/src/title/ab_glyph_renderer.rs"],
                true,
                false,
            ),
            (
                "a document renamed",
                &["docs/formats.md", "docs/supported-formats.md"],
                false,
                true,
            ),
            (
                "code moved into the documents",
                &["docs/notes.md", "src/notes.rs"],
                true,
                true,
            ),
            (
                "the screenshot script's list of pictures",
                &["scripts/doc-screenshots.sh"],
                false,
                true,
            ),
            (
                "the PDF files only",
                &["docs/dist/oxidemerge-user-guide.pdf"],
                false,
                false,
            ),
            (
                "scripts run by hand",
                &["scripts/check-links.sh", "Makefile"],
                false,
                false,
            ),
            ("the workflow", &[".github/workflows/ci.yml"], true, true),
            (
                "the classification",
                &["scripts/classify-changes.sh"],
                true,
                true,
            ),
        ];
        for (what, files, code, docs) in cases {
            assert_eq!(classify(files), (*code, *docs), "{what}: {files:?}");
        }
    }

    /// Every row of the feature register (`docs/feature-evidence.md`) has a known status, names
    /// source files that exist and tests that exist where it says, and links to where the
    /// capability is described (the link test checks those links); a row with no test says it is
    /// unverified, and each ID is used once.
    #[test]
    fn the_feature_register_names_code_and_tests_that_exist() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let doc = "docs/feature-evidence.md";
        let text = std::fs::read_to_string(root.join(doc)).unwrap();
        let statuses = [
            "released",
            "0.9.14",
            "changed in 0.9.14",
            "changed in 0.9.13",
            "partial",
            "unverified",
        ];
        let code = regex::Regex::new(r"`([^`]+)`").unwrap();
        let link = regex::Regex::new(r"\]\([^)]+\)").unwrap();
        let mut ids = std::collections::HashSet::new();
        let mut problems = Vec::new();
        let mut rows = 0;
        for (n, line) in text.lines().enumerate() {
            let at = format!("{doc}:{}", n + 1);
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            // | ID | Capability | Status | Since | Code | Tests | Described in | Limits |
            let Some(id) = cells.get(1).filter(|c| {
                c.len() == 4 && c.starts_with('F') && c[1..].bytes().all(|b| b.is_ascii_digit())
            }) else {
                continue;
            };
            rows += 1;
            if cells.len() != 10 {
                problems.push(format!("{at}: {id} has {} cells, not 8", cells.len() - 2));
                continue;
            }
            if !ids.insert(id.to_string()) {
                problems.push(format!("{at}: {id} is used twice"));
            }
            let status: Vec<&str> = cells[3].split(',').map(str::trim).collect();
            for s in &status {
                if !statuses.contains(s) {
                    problems.push(format!("{at}: {id}: unknown status {s:?}"));
                }
            }
            for c in code.captures_iter(cells[5]) {
                if !root.join(&c[1]).exists() {
                    problems.push(format!("{at}: {id}: {} does not exist", &c[1]));
                }
            }
            let tests: Vec<String> = code
                .captures_iter(cells[6])
                .map(|c| c[1].to_string())
                .collect();
            if tests.is_empty() != status.contains(&"unverified") {
                problems.push(format!(
                    "{at}: {id}: a row is unverified exactly when it names no test"
                ));
            }
            for t in tests {
                let Some((file, name)) = t.rsplit_once("::") else {
                    problems.push(format!("{at}: {id}: {t} is not path::test_name"));
                    continue;
                };
                let found = std::fs::read_to_string(root.join(file))
                    .is_ok_and(|s| s.contains(&format!("fn {name}(")));
                if !found {
                    problems.push(format!("{at}: {id}: {file} has no test {name}"));
                }
            }
            if !link.is_match(cells[7]) {
                problems.push(format!("{at}: {id}: links to no description"));
            }
        }
        assert!(rows > 20, "{doc}: the test finds only {rows} rows");
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_feature_register_covers_the_feature_comparison() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
        let cells =
            |line: &str| -> Vec<String> { line.split('|').map(|c| c.trim().to_string()).collect() };
        let register = read("docs/feature-evidence.md");
        // The status of every capability, and what each comparison row rests on.
        let mut status = HashMap::new();
        let mut evidence = HashMap::new();
        let mut problems = Vec::new();
        let mut listing = false;
        for line in register.lines() {
            if line.starts_with("## ") {
                listing = line == "## Feature comparison rows";
            }
            let c = cells(line);
            if c.len() == 10 && c[1].starts_with('F') {
                status.insert(c[1].clone(), c[3].clone());
            } else if listing && c.len() == 4 && !c[1].starts_with("--") {
                for name in c[1].split(';').map(str::trim) {
                    if evidence.insert(name.to_string(), c[2].clone()).is_some() {
                        problems.push(format!("the register lists {name:?} twice"));
                    }
                }
            }
        }
        evidence.remove("Comparison rows");
        let id = regex::Regex::new(r"\bF\d{3}\b").unwrap();
        let path = regex::Regex::new(r"`([^`]+)`").unwrap();
        let mut rows = 0;
        for line in read("docs/OxideMerge_Feature_Comparison.md").lines() {
            // | Feature | OxideMerge | WinMerge | Meld | Beyond Compare | Araxis Merge |
            let c = cells(line);
            if c.len() != 8 || c[1] == "Feature" || c[1].starts_with("--") {
                continue;
            }
            rows += 1;
            let Some(by) = evidence.remove(&c[1]) else {
                problems.push(format!("the register has no evidence for {:?}", c[1]));
                continue;
            };
            if (c[2] == "❌") != (by == "not supported") {
                problems.push(format!("{:?} is rated {} but rests on {by:?}", c[1], c[2]));
            }
            if by == "not supported" {
                continue;
            }
            let ids: Vec<&str> = id.find_iter(&by).map(|m| m.as_str()).collect();
            for i in ids.iter().filter(|i| !status.contains_key(**i)) {
                problems.push(format!("{:?} rests on {i}, which has no row", c[1]));
            }
            // `ᴺ`: what the version compared adds, and the last release lacks, in whole or in part.
            let added = c[2].ends_with('ᴺ');
            let unreleased = ids.iter().any(|i| {
                let status = status.get(*i);
                status.is_some_and(|s| {
                    s.starts_with(char::is_numeric) || s.contains("changed in 0.9.14")
                })
            });
            if added && !unreleased {
                problems.push(format!("{:?} rests on nothing unreleased: {by}", c[1]));
            }
            if added {
                continue;
            }
            // Without the mark, the last release has it too.
            let released = ids
                .iter()
                .any(|i| status.get(*i).is_some_and(|s| s.starts_with("released")));
            let file = path.captures_iter(&by).any(|p| root.join(&p[1]).exists());
            if !released && !file {
                problems.push(format!("{:?} rests on nothing released: {by}", c[1]));
            }
        }
        for name in evidence.keys() {
            problems.push(format!("the comparison has no row {name:?}"));
        }
        assert!(rows > 100, "the test finds only {rows} comparison rows");
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// The English and Chinese feature comparisons rate the same rows alike, in the same order,
    /// with marks that the legend explains, for the same versions, and have the same notes.
    #[test]
    fn both_feature_comparisons_give_the_same_ratings() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mark = regex::Regex::new(r"^(?:❌|[✅◐]ᴺ?|◐ᴾ?ᵂ?ᴱ?|\?)$").unwrap();
        let version = regex::Regex::new(r"\d+(?:\.\d+)+").unwrap();
        let note = regex::Regex::new(r"(?m)^(\d+)\. \*\*").unwrap();
        let read = |doc: &str| {
            let text = std::fs::read_to_string(root.join(doc)).unwrap();
            let mut names = std::collections::BTreeSet::new();
            let mut ratings = Vec::new();
            let mut versions = Vec::new();
            for line in text.lines().filter(|l| l.starts_with('|')) {
                let c: Vec<&str> = line.split('|').map(str::trim).collect();
                match c.len() {
                    // | Product | Version | Editions | Runs on |
                    6 => {
                        versions.extend(version.find(c[2]).map(|v| (c[1].to_string(), v.as_str())))
                    }
                    8 if !c[2].starts_with(':') && c[2] != "OxideMerge" => {
                        assert!(names.insert(c[1].to_string()), "{doc} has {:?} twice", c[1]);
                        for rating in &c[2..7] {
                            assert!(
                                mark.is_match(rating),
                                "{doc}: {:?} is rated {rating:?}",
                                c[1]
                            );
                        }
                        ratings.push((c[1].to_string(), c[2..7].join(" ")));
                    }
                    _ => {}
                }
            }
            let versions: Vec<_> = versions
                .into_iter()
                .map(|(product, v)| (product, v.to_string()))
                .collect();
            let notes: Vec<String> = note.captures_iter(&text).map(|c| c[1].into()).collect();
            (ratings, versions, notes)
        };
        let english = read("docs/OxideMerge_Feature_Comparison.md");
        let chinese = read("docs/OxideMerge_Feature_Comparison.zh-TW.md");
        assert!(english.0.len() > 100, "{} rows", english.0.len());
        assert_eq!(english.0.len(), chinese.0.len(), "the number of rows");
        for ((en, a), (zh, b)) in english.0.iter().zip(&chinese.0) {
            assert_eq!(a, b, "{en:?} against {zh:?}");
        }
        assert_eq!(english.1.len(), 5, "{:?}", english.1);
        assert_eq!(english.1, chinese.1, "the versions compared");
        assert_eq!(english.2, chinese.2, "the numbers of the notes");
    }

    #[test]
    fn chinese_packs_keep_to_their_script() {
        // Simplified and Traditional forms of common characters in the interface.
        let pairs = [
            "们們", "这這", "设設", "页頁", "时時", "读讀", "写寫", "过過", "发發", "开開", "关關",
            "选選", "项項", "错錯", "误誤", "输輸", "档檔", "网網", "络絡", "图圖", "应應", "则則",
            "体體", "说說", "认認", "显顯", "无無", "区區", "资資", "转轉", "换換", "复複", "删刪",
            "贴貼", "件件", "夹夾", "较較", "实實", "务務", "并並", "后後", "从從", "个個", "为為",
        ];
        let pairs: Vec<(char, char)> = pairs
            .iter()
            .map(|p| {
                let mut c = p.chars();
                (c.next().unwrap(), c.next().unwrap())
            })
            .filter(|(s, t)| s != t)
            .collect();
        let pack = |code: &str| parse(EMBEDDED.iter().find(|(c, _)| *c == code).unwrap().1);
        for (k, v) in pack("zh-TW") {
            let wrong: String = pairs
                .iter()
                .map(|p| p.0)
                .filter(|c| v.contains(*c))
                .collect();
            assert!(wrong.is_empty(), "zh-TW {k} has Simplified {wrong}: {v}");
        }
        for (k, v) in pack("zh-CN") {
            let wrong: String = pairs
                .iter()
                .map(|p| p.1)
                .filter(|c| v.contains(*c))
                .collect();
            assert!(wrong.is_empty(), "zh-CN {k} has Traditional {wrong}: {v}");
        }
    }

    #[test]
    fn language_files_fall_back_to_english_for_broken_entries() {
        let pack = parse_pack(
            r#"{"_name": "Test", "status.error": "Fehler", "msg.saved": "Gespeichert",
                "msg.op_done": "{n} erledigt", "menu.file": 3, "no.such.key": "x"}"#,
        );
        assert_eq!(pack.get("status.error"), Some(&"Fehler"));
        assert_eq!(pack.get("msg.op_done"), Some(&"{n} erledigt"));
        assert!(!pack.contains_key("msg.saved"), "drops {{file}}");
        assert!(!pack.contains_key("menu.file") && !pack.contains_key("no.such.key"));
        assert!(parse_pack("not json").is_empty());
    }
}
