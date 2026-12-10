//! Custom theme colors: the colors the user changed, kept in the settings for each of the light
//! and dark appearances, and the JSON theme files they are exported to and imported from.
//!
//! A theme file holds the light appearance, the dark one, or both:
//!
//! ```json
//! {
//!   "name": "Soft grey",
//!   "light": {
//!     "ui": { "background": "#ECEDEF", "accent": "#3E6FD8" },
//!     "diff": { "added_line": "#DCEFD8", "removed_line": "#F6DEDE" }
//!   },
//!   "dark": {
//!     "ui": { "background": "#2A2B30" }
//!   }
//! }
//! ```
//!
//! Colors are `#RRGGBB` or `#RRGGBBAA`. Keys under `ui` name the colors of the application
//! (see [`UI_KEYS`]) and keys under `diff` those of the compare views (see [`DIFF_KEYS`]).
//! Every color may be left out: it then keeps the built-in color of that appearance.

use crate::i18n::trf;
use crate::ui::theme::{Colors, Palette};
use egui::Color32;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Extension of theme files.
pub const EXT: &str = "json";

/// Theme files larger than this are refused; a complete theme is a few kilobytes.
const MAX_FILE: u64 = 1 << 20;

/// The application colors, by their key under `ui`, in the order of [`ui_slots`].
pub const UI_KEYS: [&str; 37] = [
    "bar_background",
    "background",
    "frame_background",
    "menu_background",
    "tooltip_background",
    "tooltip_text",
    "view_background",
    "view_background_alt",
    "border",
    "border_strong",
    "control",
    "control_hover",
    "control_pressed",
    "control_group",
    "control_group_hover",
    "control_group_pressed",
    "item_hover",
    "item_pressed",
    "item_selected",
    "text",
    "text_dim",
    "text_disabled",
    "text_selected",
    "accent",
    "accent_hover",
    "accent_pressed",
    "accent_text",
    "focus",
    "success",
    "warning",
    "danger",
    "side_left",
    "side_middle",
    "side_right",
    "folder_icon",
    "transparency_checker_1",
    "transparency_checker_2",
];

/// The compare-view colors, by their key under `diff`, in the order of [`diff_slots`].
pub const DIFF_KEYS: [&str; 35] = [
    "changed_line",
    "changed_line_current",
    "added_line",
    "added_line_current",
    "changed_text",
    "changed_text_current",
    "missing_line",
    "missing_line_current",
    "moved_line",
    "ignored_line",
    "conflict_line",
    "conflict_line_current",
    "removed_line",
    "removed_line_current",
    "removed_text",
    "added_text",
    "change_marker",
    "conflict_marker",
    "added_marker",
    "removed_marker",
    "modified",
    "moved",
    "unchanged",
    "gutter_background",
    "gutter_text",
    "text",
    "text_background",
    "current_line",
    "text_selection",
    "search_match",
    "text_occurrence",
    "folder_error_row",
    "overview_background",
    "overview_viewport",
    "table_grid_line",
];

/// Status colors exported only when explicitly set. Otherwise they follow the current theme.
const OPTIONAL_STATUS_COLORS: [&str; 3] = ["modified", "moved", "unchanged"];

/// The colors of `p`, in the order of [`UI_KEYS`].
pub fn ui_slots(p: &mut Palette) -> [&mut Color32; 37] {
    let [left, middle, right] = &mut p.sides;
    let [checker_1, checker_2] = &mut p.transparency_checker;
    [
        &mut p.bar_background,
        &mut p.background,
        &mut p.frame_background,
        &mut p.menu_background,
        &mut p.tooltip_background,
        &mut p.tooltip_text,
        &mut p.view_background,
        &mut p.view_background_alt,
        &mut p.border,
        &mut p.border_strong,
        &mut p.control,
        &mut p.control_hover,
        &mut p.control_pressed,
        &mut p.control_group,
        &mut p.control_group_hover,
        &mut p.control_group_pressed,
        &mut p.item_hover,
        &mut p.item_pressed,
        &mut p.item_selected,
        &mut p.text,
        &mut p.text_dim,
        &mut p.text_disabled,
        &mut p.text_selected,
        &mut p.accent,
        &mut p.accent_hover,
        &mut p.accent_pressed,
        &mut p.accent_text,
        &mut p.focus,
        &mut p.success,
        &mut p.warning,
        &mut p.danger,
        left,
        middle,
        right,
        &mut p.folder_icon,
        checker_1,
        checker_2,
    ]
}

/// The compare-view colors of `c`, in the order of [`DIFF_KEYS`].
pub fn diff_slots(c: &mut Colors) -> [&mut Color32; 35] {
    [
        &mut c.changed_line,
        &mut c.changed_line_current,
        &mut c.added_line,
        &mut c.added_line_current,
        &mut c.changed_text,
        &mut c.changed_text_current,
        &mut c.missing_line,
        &mut c.missing_line_current,
        &mut c.moved_line,
        &mut c.ignored_line,
        &mut c.conflict_line,
        &mut c.conflict_line_current,
        &mut c.removed_line,
        &mut c.removed_line_current,
        &mut c.removed_text,
        &mut c.added_text,
        &mut c.change_marker,
        &mut c.conflict_marker,
        &mut c.added_marker,
        &mut c.removed_marker,
        &mut c.modified,
        &mut c.moved,
        &mut c.unchanged,
        &mut c.gutter_background,
        &mut c.gutter_text,
        &mut c.text,
        &mut c.text_background,
        &mut c.current_line,
        &mut c.text_selection,
        &mut c.search_match,
        &mut c.text_occurrence,
        &mut c.folder_error_row,
        &mut c.overview_background,
        &mut c.overview_viewport,
        &mut c.table_grid_line,
    ]
}

/// The syntax colors, by the names Zed themes give them, so that those themes are easy to port.
/// Each stands for the TextMate scopes [`crate::ui::syntax`] colors with it; a dotted key that is
/// not set takes the color of the key before its dot.
pub const SYNTAX_KEYS: [&str; 22] = [
    "attribute",
    "boolean",
    "comment",
    "comment.doc",
    "constant",
    "emphasis",
    "emphasis.strong",
    "function",
    "keyword",
    "link_uri",
    "number",
    "operator",
    "property",
    "punctuation",
    "string",
    "string.escape",
    "string.regex",
    "string.special",
    "tag",
    "title",
    "type",
    "variable",
];

/// The groups of colors of a theme.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Section {
    Ui,
    Diff,
    Syntax,
}

impl Section {
    pub const ALL: [Section; 3] = [Section::Ui, Section::Diff, Section::Syntax];

    /// The key of the group in a theme file.
    pub fn name(self) -> &'static str {
        match self {
            Section::Ui => "ui",
            Section::Diff => "diff",
            Section::Syntax => "syntax",
        }
    }

    pub fn keys(self) -> &'static [&'static str] {
        match self {
            Section::Ui => &UI_KEYS,
            Section::Diff => &DIFF_KEYS,
            Section::Syntax => &SYNTAX_KEYS,
        }
    }
}

/// The colors the user changed for one appearance, as `#RRGGBB` or `#RRGGBBAA` by key; the
/// others keep their built-in colors. Settings that hold unknown keys or colors that can't be
/// read lose just those, never the other settings.
#[derive(Clone, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(from = "Value")]
pub struct CustomTheme {
    /// Name given to the theme, written to theme files.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub ui: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub diff: BTreeMap<String, String>,
    /// Colors of highlighted code, by [`SYNTAX_KEYS`].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub syntax: BTreeMap<String, String>,
}

impl From<Value> for CustomTheme {
    fn from(v: Value) -> Self {
        let section = |s: Section| {
            v.get(s.name())
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter(|(k, _)| s.keys().contains(&k.as_str()))
                        .filter_map(|(k, c)| Some((k.clone(), hex(parse_color(c.as_str()?)?))))
                        .collect()
                })
                .unwrap_or_default()
        };
        CustomTheme {
            name: v
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            ui: section(Section::Ui),
            diff: section(Section::Diff),
            syntax: section(Section::Syntax),
        }
    }
}

impl CustomTheme {
    /// Whether no color is changed.
    pub fn is_default(&self) -> bool {
        self.ui.is_empty() && self.diff.is_empty() && self.syntax.is_empty()
    }

    pub fn colors(&self, s: Section) -> &BTreeMap<String, String> {
        match s {
            Section::Ui => &self.ui,
            Section::Diff => &self.diff,
            Section::Syntax => &self.syntax,
        }
    }

    pub fn colors_mut(&mut self, s: Section) -> &mut BTreeMap<String, String> {
        match s {
            Section::Ui => &mut self.ui,
            Section::Diff => &mut self.diff,
            Section::Syntax => &mut self.syntax,
        }
    }

    /// The changed color of `key` as red, green, blue and alpha, if it is changed and readable.
    pub fn rgba(&self, s: Section, key: &str) -> Option<[u8; 4]> {
        parse_color(self.colors(s).get(key)?)
    }

    /// The changed color of `key`, if it is changed and readable.
    pub fn get(&self, s: Section, key: &str) -> Option<Color32> {
        let [r, g, b, a] = self.rgba(s, key)?;
        Some(Color32::from_rgba_unmultiplied(r, g, b, a))
    }
}

/// The changed colors of a [`CustomTheme`], read once, to put into the palette and the
/// compare-view colors as often as they are asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Overrides {
    ui: [Option<Color32>; UI_KEYS.len()],
    diff: [Option<Color32>; DIFF_KEYS.len()],
    /// The syntax colors, a dotted key that is not set having that of the key before its dot.
    pub syntax: SyntaxColors,
}

/// The syntax colors of a theme by [`SYNTAX_KEYS`], none where the highlighter's own stay.
pub type SyntaxColors = [Option<Color32>; SYNTAX_KEYS.len()];

impl Overrides {
    pub const NONE: Overrides = Overrides {
        ui: [None; UI_KEYS.len()],
        diff: [None; DIFF_KEYS.len()],
        syntax: [None; SYNTAX_KEYS.len()],
    };

    pub fn of(theme: &CustomTheme) -> Overrides {
        Overrides {
            ui: UI_KEYS.map(|k| theme.get(Section::Ui, k)),
            diff: DIFF_KEYS.map(|k| theme.get(Section::Diff, k)),
            syntax: SYNTAX_KEYS.map(|k| {
                theme.get(Section::Syntax, k).or_else(|| {
                    let (parent, _) = k.rsplit_once('.')?;
                    theme.get(Section::Syntax, parent)
                })
            }),
        }
    }

    /// Puts the changed application colors into `p`.
    pub fn apply_ui(&self, p: &mut Palette) {
        for (slot, c) in ui_slots(p).into_iter().zip(self.ui) {
            if let Some(c) = c {
                *slot = c;
            }
        }
    }

    /// Whether the application color `key` is changed.
    pub fn sets_ui(&self, key: &str) -> bool {
        UI_KEYS
            .iter()
            .zip(self.ui)
            .any(|(k, c)| *k == key && c.is_some())
    }

    /// Whether the compare-view color `key` is changed.
    pub fn sets_diff(&self, key: &str) -> bool {
        DIFF_KEYS
            .iter()
            .zip(self.diff)
            .any(|(k, c)| *k == key && c.is_some())
    }

    /// Puts the changed compare-view colors into `c`.
    pub fn apply_diff(&self, c: &mut Colors) {
        for (slot, col) in diff_slots(c).into_iter().zip(self.diff) {
            if let Some(col) = col {
                *slot = col;
            }
        }
    }
}

/// `#RRGGBB` or `#RRGGBBAA`, in either case, as red, green, blue and alpha.
pub fn parse_color(s: &str) -> Option<[u8; 4]> {
    let digits = s.strip_prefix('#')?;
    if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    let alpha = if digits.len() == 8 { byte(6)? } else { 255 };
    Some([byte(0)?, byte(2)?, byte(4)?, alpha])
}

/// `#RRGGBB`, or `#RRGGBBAA` for a color that is not opaque.
pub fn hex([r, g, b, a]: [u8; 4]) -> String {
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

/// The color as red, green, blue and alpha, without premultiplied alpha.
pub fn rgba(c: Color32) -> [u8; 4] {
    c.to_srgba_unmultiplied()
}

/// Why a theme file can't be imported.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ThemeError {
    /// The file can't be read.
    Read(String),
    TooLarge,
    /// Not JSON; the parser's message, with the line and column.
    Json(String),
    NotObject,
    /// Neither `light` nor `dark` is there.
    MissingAppearance,
    /// A color the file must have to be read, such as the window color of a SourceGit theme.
    MissingKey(String),
    /// A key that must hold text holds something else.
    NotText(String),
    /// `light`, `dark`, `ui` or `diff` is not an object.
    NotSection(String),
    /// A key the format doesn't have, as `light.ui.name` inside a group.
    UnknownKey(String),
    /// A color that is not `#RRGGBB` or `#RRGGBBAA`.
    BadColor {
        key: String,
        value: String,
    },
}

impl std::fmt::Display for ThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = |v: &str| v.to_string();
        let msg = match self {
            ThemeError::Read(e) => trf("theme.err_read", &[("error", s(e))]),
            ThemeError::TooLarge => trf("theme.err_too_large", &[]),
            ThemeError::Json(e) => trf("theme.err_json", &[("error", s(e))]),
            ThemeError::NotObject => trf("theme.err_not_object", &[]),
            ThemeError::MissingAppearance => trf("theme.err_no_appearance", &[]),
            ThemeError::MissingKey(k) => trf("theme.err_missing_key", &[("key", s(k))]),
            ThemeError::NotText(k) => trf("theme.err_not_text", &[("key", s(k))]),
            ThemeError::NotSection(k) => trf("theme.err_not_section", &[("key", s(k))]),
            ThemeError::UnknownKey(k) => trf("theme.err_unknown_key", &[("key", s(k))]),
            ThemeError::BadColor { key, value } => {
                trf("theme.err_color", &[("key", s(key)), ("value", s(value))])
            }
        };
        f.write_str(&msg)
    }
}

impl std::error::Error for ThemeError {}

/// A theme read from a file: the colors of the light appearance, the dark one, or both.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Imported {
    pub light: Option<CustomTheme>,
    pub dark: Option<CustomTheme>,
    /// What the theme was made for.
    pub format: Format,
}

impl Imported {
    /// A theme for one appearance.
    pub fn one(dark: bool, theme: CustomTheme, format: Format) -> Imported {
        let (light, dark) = if dark {
            (None, Some(theme))
        } else {
            (Some(theme), None)
        };
        Imported {
            light,
            dark,
            format,
        }
    }

    /// The appearances the theme has, light first, with whether each is the dark one.
    pub fn themes(&self) -> impl Iterator<Item = (bool, &CustomTheme)> {
        [(false, &self.light), (true, &self.dark)]
            .into_iter()
            .filter_map(|(dark, t)| Some((dark, t.as_ref()?)))
    }

    /// The name of the theme, as its first appearance gives it.
    pub fn name(&self) -> &str {
        self.themes().next().map_or("", |(_, t)| t.name.as_str())
    }
}

/// The kinds of theme OxideMerge reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    /// An OxideMerge theme file.
    OxideMerge,
    /// A SourceGit theme file (see [`crate::ui::theme_import::sourcegit`]).
    SourceGit,
    /// The KDE Plasma color scheme (see [`crate::ui::theme_import::kde`]).
    Kde,
}

/// The colors of `theme` for the dark or light appearance, as the lines of a group: every color,
/// changed or built-in, so that the file shows all there is to change.
fn export_group(theme: &CustomTheme, dark: bool) -> String {
    let mut p = crate::ui::theme::custom_palette(dark, theme);
    let mut c = crate::ui::theme::custom_colors(dark, theme);
    // Changed colors are written as they were given: a color that is not opaque would not come
    // back exactly from the premultiplied one in use.
    let group = |section: Section, colors: Vec<Color32>| {
        let lines: Vec<String> = section
            .keys()
            .iter()
            .zip(colors)
            // Keep adaptive colors unset in the file so they can keep following the theme.
            .filter(|(k, _)| match section {
                Section::Ui if **k == "focus" => theme.ui.contains_key(**k),
                Section::Diff if OPTIONAL_STATUS_COLORS.contains(k) => theme.diff.contains_key(**k),
                _ => true,
            })
            .map(|(k, col)| {
                let given = theme.rgba(section, k).unwrap_or_else(|| rgba(col));
                format!("      \"{k}\": \"{}\"", hex(given))
            })
            .collect();
        lines.join(",\n")
    };
    let ui = group(Section::Ui, ui_slots(&mut p).map(|c| *c).into());
    let diff = group(Section::Diff, diff_slots(&mut c).map(|c| *c).into());
    // Syntax colors come from scope rules rather than one color each, so only those set are
    // written; the others keep the highlighter's.
    let syntax: Vec<String> = theme
        .syntax
        .iter()
        .map(|(k, v)| format!("      \"{k}\": \"{v}\""))
        .collect();
    let syntax = if syntax.is_empty() {
        String::new()
    } else {
        format!(",\n    \"syntax\": {{\n{}\n    }}", syntax.join(",\n"))
    };
    format!("{{\n    \"ui\": {{\n{ui}\n    }},\n    \"diff\": {{\n{diff}\n    }}{syntax}\n  }}")
}

/// The theme file named `name` holding the light and the dark appearance, each with every color.
pub fn export(name: &str, light: &CustomTheme, dark: &CustomTheme) -> String {
    let name = Value::from(name);
    let light = export_group(light, false);
    let dark = export_group(dark, true);
    format!(
        "{{\n  \"$schema\": \"{SCHEMA}\",\n  \"name\": {name},\n  \"light\": {light},\n  \"dark\": {dark}\n}}\n"
    )
}

/// The JSON Schema of theme files, for editors that complete and check them.
pub const SCHEMA: &str =
    "https://raw.githubusercontent.com/kuopinghsu/OxideMerge/main/docs/theme.schema.json";

/// Reads a theme file's text, refusing anything that is not exactly the format: an unknown key
/// is more likely a typing mistake than a color that should be quietly ignored. Colors equal to
/// the built-in ones are not kept as changes.
pub fn import(text: &str) -> Result<Imported, ThemeError> {
    let v: Value = serde_json::from_str(text).map_err(|e| ThemeError::Json(e.to_string()))?;
    let obj = v.as_object().ok_or(ThemeError::NotObject)?;
    if crate::ui::theme_import::is_sourcegit(obj) {
        return crate::ui::theme_import::sourcegit(obj);
    }
    let mut name = String::new();
    let (mut light, mut dark) = (None, None);
    for (key, val) in obj {
        match key.as_str() {
            // For editors that check the file against a schema.
            "$schema" => {}
            "name" => {
                let n = val
                    .as_str()
                    .ok_or_else(|| ThemeError::NotText(key.clone()))?;
                name = n.trim().to_string();
            }
            "light" => light = Some(import_group(key, val, false)?),
            "dark" => dark = Some(import_group(key, val, true)?),
            _ => return Err(ThemeError::UnknownKey(key.clone())),
        }
    }
    if light.is_none() && dark.is_none() {
        return Err(ThemeError::MissingAppearance);
    }
    for t in [&mut light, &mut dark].into_iter().flatten() {
        t.name.clone_from(&name);
    }
    Ok(Imported {
        light,
        dark,
        format: Format::OxideMerge,
    })
}

/// Reads the `light` or `dark` group of a theme file.
fn import_group(group: &str, val: &Value, dark: bool) -> Result<CustomTheme, ThemeError> {
    let obj = val
        .as_object()
        .ok_or_else(|| ThemeError::NotSection(group.to_string()))?;
    let mut theme = CustomTheme::default();
    for (key, val) in obj {
        let path = format!("{group}.{key}");
        let section = Section::ALL
            .into_iter()
            .find(|s| s.name() == key)
            .ok_or_else(|| ThemeError::UnknownKey(path.clone()))?;
        let colors = val
            .as_object()
            .ok_or_else(|| ThemeError::NotSection(path.clone()))?;
        for (k, c) in colors {
            let full = format!("{path}.{k}");
            if !section.keys().contains(&k.as_str()) {
                return Err(ThemeError::UnknownKey(full));
            }
            let bad = || ThemeError::BadColor {
                key: full.clone(),
                value: c.as_str().map_or_else(|| c.to_string(), str::to_string),
            };
            let col = c.as_str().and_then(parse_color).ok_or_else(bad)?;
            theme.colors_mut(section).insert(k.clone(), hex(col));
        }
    }
    drop_built_in(&mut theme, dark);
    Ok(theme)
}

/// Forgets the colors of `theme` that are the built-in ones, which need no change.
fn drop_built_in(theme: &mut CustomTheme, dark: bool) {
    let plain = CustomTheme::default();
    let mut p = crate::ui::theme::custom_palette(dark, &plain);
    let built_in: Vec<String> = ui_slots(&mut p).map(|c| hex(rgba(*c))).into();
    // Unset, the selected text follows the theme's own text, and the focus ring its accent:
    // looked at once those are known.
    let selected_text = theme.ui.remove("text_selected");
    let focus = theme.ui.remove("focus");
    theme.ui.retain(|k, v| {
        UI_KEYS
            .iter()
            .position(|u| u == k)
            .is_none_or(|i| built_in[i] != *v)
    });
    let follows = crate::ui::theme::custom_palette(dark, theme);
    for (key, given, follows) in [
        ("text_selected", selected_text, follows.text_selected),
        ("focus", focus, follows.focus),
    ] {
        if let Some(given) = given.filter(|g| parse_color(g) != Some(rgba(follows))) {
            theme.ui.insert(key.into(), given);
        }
    }
    // Looked at last: what it is without being set depends on the theme's other colors.
    let derived: Vec<(&str, String)> = ["text_selection", "text_occurrence"]
        .into_iter()
        .filter_map(|k| theme.diff.remove(k).map(|v| (k, v)))
        .collect();
    // The compare views take their background and current-line colors from the application's,
    // so compare them with the built-in colors that follow the changed application colors.
    let ui_only = CustomTheme {
        ui: theme.ui.clone(),
        ..Default::default()
    };
    let mut c = crate::ui::theme::custom_colors(dark, &ui_only);
    let built_in: Vec<String> = diff_slots(&mut c).map(|c| hex(rgba(*c))).into();
    theme.diff.retain(|k, v| {
        OPTIONAL_STATUS_COLORS.contains(&k.as_str())
            || DIFF_KEYS
                .iter()
                .position(|d| d == k)
                .is_none_or(|i| built_in[i] != *v)
    });
    // A theme's own colors can make another selection and highlight than the built-in ones.
    // One equal to that, as an export writes it, is left to follow later changes of those colors.
    for (key, given) in derived {
        let made = crate::ui::theme::custom_colors(dark, theme);
        let without = if key == "text_selection" {
            made.text_selection
        } else {
            made.text_occurrence
        };
        // As colors, not as text: "#cdd1d9" and "#CDD1D9" are one color.
        if parse_color(&given) != Some(rgba(without)) {
            theme.diff.insert(key.into(), given);
        }
    }
}

/// Reads and checks the theme file at `path`.
pub fn read_file(path: &Path) -> Result<Imported, ThemeError> {
    use std::io::Read;
    let read = |e: std::io::Error| ThemeError::Read(format!("{}: {e}", path.display()));
    // A pipe or a device would never end, or never start: only files are read. It is the file
    // opened that is checked, so a path changed meanwhile can't slip one in; on Unix it is
    // opened without waiting, as opening a pipe waits for a writer.
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(read)?;
    let meta = file.metadata().map_err(read)?;
    if !meta.is_file() {
        return Err(read(std::io::Error::from(std::io::ErrorKind::InvalidInput)));
    }
    if meta.len() > MAX_FILE {
        return Err(ThemeError::TooLarge);
    }
    // At most one byte more than allowed, should the file grow while it is read.
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(read)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(ThemeError::TooLarge);
    }
    let text =
        String::from_utf8(bytes).map_err(|_| ThemeError::Json(trf("theme.err_not_utf8", &[])))?;
    let mut imported = import(text.strip_prefix('\u{feff}').unwrap_or(&text))?;
    // A theme without a name of its own is named after its file, as SourceGit themes are.
    if let Some(stem) = path.file_stem() {
        let stem = stem.to_string_lossy().replace('_', " ");
        for t in [&mut imported.light, &mut imported.dark]
            .into_iter()
            .flatten()
        {
            if t.name.is_empty() {
                t.name.clone_from(&stem);
            }
        }
    }
    Ok(imported)
}

/// Writes the theme file named `name` with the `light` and `dark` colors to `path`.
pub fn write_file(
    path: &Path,
    name: &str,
    light: &CustomTheme,
    dark: &CustomTheme,
) -> anyhow::Result<()> {
    crate::core::fsutil::write_atomic_with(path, export(name, light, dark).as_bytes(), false)
}

/// A file name for the exported theme: its name, or a general one when it has none.
pub fn file_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let name = name.trim();
    let name = if name.is_empty() {
        "oxidemerge-theme"
    } else {
        name
    };
    // Names Windows keeps for devices, in any case, can't name a file there.
    let upper = name.to_uppercase();
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|p| {
            upper.strip_prefix(p).is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
    if device {
        format!("{name}_.{EXT}")
    } else {
        format!("{name}.{EXT}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> CustomTheme {
        let mut t = CustomTheme {
            name: "Soft \"grey\"".into(),
            ..Default::default()
        };
        t.ui.insert("background".into(), "#ECEDEF".into());
        t.ui.insert("accent".into(), "#3E6FD8".into());
        t.ui.insert("side_middle".into(), "#AA00AA".into());
        t.diff.insert("added_line".into(), "#DCEFD8".into());
        t.diff.insert("search_match".into(), "#FFCC0080".into());
        t.syntax.insert("comment".into(), "#6A737D".into());
        t.syntax.insert("string.escape".into(), "#AA00AA".into());
        t
    }

    fn dark_sample() -> CustomTheme {
        let mut t = CustomTheme {
            name: "Soft \"grey\"".into(),
            ..Default::default()
        };
        t.ui.insert("background".into(), "#2A2B30".into());
        t.diff.insert("removed_line".into(), "#4B3638".into());
        t
    }

    #[test]
    fn the_focus_ring_is_written_only_when_set_so_older_versions_read_the_file() {
        let (light, dark) = (sample(), dark_sample());
        assert!(!export(&light.name, &light, &dark).contains("\"focus\""));
        let mut set = light.clone();
        set.ui.insert("focus".into(), "#00AA55".into());
        let text = export(&set.name, &set, &dark);
        assert!(text.contains("\"focus\": \"#00AA55\""));
        assert_eq!(import(&text).unwrap().light, Some(set));
    }

    #[test]
    fn exported_themes_import_as_they_were() {
        let (light, dark) = (sample(), dark_sample());
        let text = export(&light.name, &light, &dark);
        let back = import(&text).unwrap();
        assert_eq!(
            back,
            Imported {
                light: Some(light),
                dark: Some(dark),
                format: Format::OxideMerge
            }
        );
        assert_eq!(back.name(), "Soft \"grey\"");
        // Unset focus and status colors are omitted in both appearances.
        let v: Value = serde_json::from_str(&text).unwrap();
        for group in ["light", "dark"] {
            assert_eq!(v[group]["ui"].as_object().unwrap().len(), UI_KEYS.len() - 1);
            let diff = v[group]["diff"].as_object().unwrap();
            assert_eq!(diff.len(), DIFF_KEYS.len() - OPTIONAL_STATUS_COLORS.len());
            assert!(OPTIONAL_STATUS_COLORS
                .iter()
                .all(|key| !diff.contains_key(*key)));
        }
        assert_eq!(v["light"]["diff"]["search_match"], "#FFCC0080");
        // Syntax colors are written only where set, and the file names its schema.
        assert_eq!(v["light"]["syntax"].as_object().unwrap().len(), 2);
        assert!(v["dark"].get("syntax").is_none());
        assert_eq!(v["$schema"], SCHEMA);
        // The built-in theme exports and imports as no change at all.
        let plain = CustomTheme::default();
        let back = import(&export("", &plain, &plain)).unwrap();
        assert_eq!(back.light, Some(plain.clone()));
        assert_eq!(back.dark, Some(plain.clone()));

        // A set status color stays an override even if it equals the built-in color today.
        let mut colors = crate::ui::theme::custom_colors(false, &plain);
        let mut explicit = plain.clone();
        for (&key, color) in DIFF_KEYS.iter().zip(diff_slots(&mut colors)) {
            if OPTIONAL_STATUS_COLORS.contains(&key) {
                explicit.diff.insert(key.into(), hex(rgba(*color)));
            }
        }
        let back = import(&export("", &explicit, &plain)).unwrap();
        assert_eq!(back.light, Some(explicit));
    }

    #[test]
    fn written_theme_files_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(file_name(&sample().name));
        assert!(path.ends_with("Soft _grey_.json"));
        assert_eq!(file_name("  "), "oxidemerge-theme.json");
        write_file(&path, &sample().name, &sample(), &dark_sample()).unwrap();
        let back = read_file(&path).unwrap();
        assert_eq!(back.light, Some(sample()));
        assert_eq!(back.dark, Some(dark_sample()));
        // A theme without a name is named after its file.
        let unnamed = dir.path().join("night_owl.json");
        std::fs::write(&unnamed, r##"{"dark": {"ui": {"background": "#011627"}}}"##).unwrap();
        assert_eq!(read_file(&unnamed).unwrap().name(), "night owl");
        let missing = read_file(&dir.path().join("none.json"));
        assert!(matches!(missing, Err(ThemeError::Read(_))));
        std::fs::write(&path, b"\xff\xfe{}").unwrap();
        assert!(matches!(read_file(&path), Err(ThemeError::Json(_))));
        // Only files are read: a folder (or a pipe or device) is refused, never waited on.
        let folder = dir.path().join("folder.json");
        std::fs::create_dir(&folder).unwrap();
        assert!(matches!(read_file(&folder), Err(ThemeError::Read(_))));
        #[cfg(unix)]
        {
            // A pipe with no writer: opening it would wait for one, were it not opened at once.
            let pipe = dir.path().join("pipe.json");
            let made = std::process::Command::new("mkfifo")
                .args(["-m", "600"])
                .arg(&pipe)
                .status()
                .unwrap();
            assert!(made.success());
            assert!(matches!(read_file(&pipe), Err(ThemeError::Read(_))));
        }
        // Names Windows keeps for devices don't name the exported file.
        assert_eq!(file_name("con"), "con_.json");
        assert_eq!(file_name("COM1"), "COM1_.json");
        assert_eq!(file_name("Console"), "Console.json");
        assert_eq!(file_name("COM10"), "COM10.json");
        assert_eq!(file_name("COM¹"), "COM¹_.json");
        assert_eq!(file_name("lpt²"), "lpt²_.json");
        assert_eq!(file_name("LPT³"), "LPT³_.json");
    }

    #[test]
    fn short_themes_change_only_what_they_name() {
        let t = import(r##"{"dark": {"ui": {"background": "#2a2b30"}}}"##).unwrap();
        assert!(t.light.is_none());
        let dark = t.dark.unwrap();
        assert_eq!(dark.ui.get("background").unwrap(), "#2A2B30");
        assert!(dark.diff.is_empty());
        let mut p = crate::ui::theme::custom_palette(true, &dark);
        assert_eq!(p.background, Color32::from_rgb(0x2A, 0x2B, 0x30));
        let built_in = crate::ui::theme::custom_palette(true, &CustomTheme::default());
        assert_eq!(p.accent, built_in.accent);
        // The compare views follow the new background.
        let c = crate::ui::theme::custom_colors(true, &dark);
        assert_eq!(c.text_background, p.background);
        assert_eq!(ui_slots(&mut p).len(), UI_KEYS.len());
        // A schema reference is allowed, and an empty group changes nothing.
        let schema = r#"{"$schema": "theme.schema.json", "light": {}}"#;
        let t = import(schema).unwrap();
        assert!(t.light.unwrap().is_default() && t.dark.is_none());
    }

    #[test]
    fn invalid_theme_files_are_refused_with_the_reason() {
        let err = |s: &str| import(s).unwrap_err();
        assert!(matches!(err("{"), ThemeError::Json(_)));
        assert!(matches!(err(""), ThemeError::Json(_)));
        assert_eq!(err("[1, 2]"), ThemeError::NotObject);
        assert_eq!(err(r#"{"name": "x"}"#), ThemeError::MissingAppearance);
        assert_eq!(
            err(r#"{"light": {}, "name": 3}"#),
            ThemeError::NotText("name".into())
        );
        assert_eq!(
            err(r#"{"dark": "night"}"#),
            ThemeError::NotSection("dark".into())
        );
        assert_eq!(
            err(r##"{"light": {"ui": "#FFFFFF"}}"##),
            ThemeError::NotSection("light.ui".into())
        );
        // The single-appearance layout, and colors outside a group, are not the format.
        assert_eq!(
            err(r#"{"appearance": "light", "light": {}}"#),
            ThemeError::UnknownKey("appearance".into())
        );
        assert_eq!(
            err(r##"{"light": {}, "ui": {"background": "#FFFFFF"}}"##),
            ThemeError::UnknownKey("ui".into())
        );
        assert_eq!(
            err(r#"{"light": {"colours": {}}}"#),
            ThemeError::UnknownKey("light.colours".into())
        );
        assert_eq!(
            err(r##"{"light": {"ui": {"surfase": "#FFFFFF"}}}"##),
            ThemeError::UnknownKey("light.ui.surfase".into())
        );
        // A diff color under `ui` is a mistake too.
        assert_eq!(
            err(r##"{"dark": {"ui": {"added_line": "#FFFFFF"}}}"##),
            ThemeError::UnknownKey("dark.ui.added_line".into())
        );
        assert_eq!(
            err(r##"{"dark": {"syntax": {"keywords": "#FFFFFF"}}}"##),
            ThemeError::UnknownKey("dark.syntax.keywords".into())
        );
        assert_eq!(
            err(r##"{"dark": {"syntax": {"comment": "grey"}}}"##),
            ThemeError::BadColor {
                key: "dark.syntax.comment".into(),
                value: "grey".into()
            }
        );
        for (bad, shown) in [
            (r##""#FFF""##, "#FFF"),
            (r#""FFFFFF""#, "FFFFFF"),
            (r##""#GGGGGG""##, "#GGGGGG"),
            (r##""#FFFFFFF""##, "#FFFFFFF"),
            (r##""#ＦＦＦＦ""##, "#ＦＦＦＦ"),
            ("12", "12"),
            ("null", "null"),
        ] {
            assert_eq!(
                err(&format!(
                    r#"{{"light": {{}}, "dark": {{"diff": {{"added_line": {bad}}}}}}}"#
                )),
                ThemeError::BadColor {
                    key: "dark.diff.added_line".into(),
                    value: shown.into()
                },
                "{bad}"
            );
        }
        // Every error explains itself.
        for e in [
            ThemeError::TooLarge,
            ThemeError::NotObject,
            ThemeError::MissingAppearance,
            ThemeError::UnknownKey("ui.x".into()),
        ] {
            assert!(!e.to_string().is_empty());
        }
        assert!(ThemeError::UnknownKey("light.ui.surfase".into())
            .to_string()
            .contains("light.ui.surfase"));
    }

    #[test]
    fn settings_keep_the_readable_colors_of_a_damaged_theme() {
        let t: CustomTheme = serde_json::from_str(
            r##"{"name": "x", "ui": {"background": "#abcdef", "nope": "#FFFFFF", "text": 5},
                 "diff": {"added_line": "red", "removed_line": "#11223344"}}"##,
        )
        .unwrap();
        assert_eq!(t.name, "x");
        assert_eq!(
            t.ui.into_iter().collect::<Vec<_>>(),
            [("background".to_string(), "#ABCDEF".to_string())]
        );
        assert_eq!(t.diff.get("removed_line").unwrap(), "#11223344");
        assert_eq!(t.diff.len(), 1);
        let none: CustomTheme = serde_json::from_str("7").unwrap();
        assert!(none.is_default());
        // Kept settings read back as they were saved.
        let s = serde_json::to_string(&sample()).unwrap();
        assert_eq!(serde_json::from_str::<CustomTheme>(&s).unwrap(), sample());
        assert_eq!(
            serde_json::to_string(&CustomTheme::default()).unwrap(),
            "{}"
        );
    }

    /// The themes in `assets/themes` that OxideMerge made itself. They meet the same contrast as
    /// the built-in themes. The others are converted from SourceGit and KDE Breeze, keep their
    /// authors' look, and are held to the WCAG AA level instead.
    const ORIGINALS: [&str; 6] = [
        "paper",
        "slate",
        "ocean",
        "lavender",
        "colorblind-blue-orange",
        "colorblind-teal-rose",
    ];

    #[test]
    fn shipped_themes_import_and_keep_their_text_readable() {
        // The SourceGit themes given syntax colors of their own palettes (see the README).
        const SYNTAX_ADDED: [&str; 7] = [
            "breeze",
            "catppuccin-mocha",
            "eldritch-cthulhu",
            "nord",
            "paper",
            "solarized",
            "tokyo-night",
        ];
        use crate::ui::theme::contrast_ratio;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes");
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        assert!(files.len() >= 20, "{} themes", files.len());
        for path in &files {
            let file = path.file_stem().unwrap().to_string_lossy().into_owned();
            let t = read_file(path).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!(t.format, Format::OxideMerge, "{file}");
            assert!(!t.name().is_empty(), "{file}");
            assert!(t.themes().all(|(_, t)| !t.is_default()), "{file}");
            let strict = ORIGINALS.contains(&file.as_str());
            // Every shipped theme has both appearances, so importing one sets them together.
            assert!(t.light.is_some() && t.dark.is_some(), "{file}");
            for (dark, theme) in t.themes() {
                let file = format!("{file} ({})", if dark { "dark" } else { "light" });
                let p = crate::ui::theme::custom_palette(dark, theme);
                let c = crate::ui::theme::custom_colors(dark, theme);
                // Each appearance is what its group says it is.
                let on_black = contrast_ratio(p.background, Color32::BLACK);
                let on_white = contrast_ratio(p.background, Color32::WHITE);
                assert_eq!(
                    on_black < on_white,
                    dark,
                    "{file}: surface {:?}",
                    p.background
                );
                let checks: &[(&str, _, _, f32)] = if strict {
                    &[
                        ("text", p.text, p.background, 7.0),
                        ("text on chrome", p.text, p.bar_background, 7.0),
                        ("secondary text", p.text_dim, p.background, 4.5),
                        ("accent label", p.accent_text, p.accent, 4.5),
                        ("text on text_bg", c.text, c.text_background, 4.5),
                    ]
                } else {
                    &[
                        ("text", p.text, p.background, 4.5),
                        ("text on text_bg", c.text, c.text_background, 4.5),
                    ]
                };
                for &(what, fg, bg, min) in checks {
                    let r = contrast_ratio(fg, bg);
                    assert!(r >= min, "{file}: {what} {r:.2}:1");
                }
                // As for the built-in themes, the text stands out on every line color.
                let min = if strict { 4.5 } else { 3.0 };
                for (name, bg) in [
                    ("changed_line", c.changed_line),
                    ("changed_line_current", c.changed_line_current),
                    ("added_line", c.added_line),
                    ("added_line_current", c.added_line_current),
                    ("changed_text", c.changed_text),
                    ("changed_text_current", c.changed_text_current),
                    ("missing_line", c.missing_line),
                    ("moved_line", c.moved_line),
                    ("conflict_line", c.conflict_line),
                    ("conflict_line_current", c.conflict_line_current),
                    ("removed_line", c.removed_line),
                    ("removed_line_current", c.removed_line_current),
                    ("removed_text", c.removed_text),
                    ("added_text", c.added_text),
                    ("search_match", c.search_match),
                ] {
                    let r = contrast_ratio(c.text, bg);
                    assert!(r >= min, "{file}: text on {name} {r:.2}:1");
                }
                // The syntax colors set read on the code's background; those added to SourceGit
                // themes on the diff line colors too, as the README says.
                let added = SYNTAX_ADDED
                    .iter()
                    .any(|f| file.starts_with(&format!("{f} (")));
                let mut bgs = vec![("text_background", c.text_background)];
                if added {
                    bgs.extend([
                        ("changed_line", c.changed_line),
                        ("added_line", c.added_line),
                        ("removed_line", c.removed_line),
                        ("missing_line", c.missing_line),
                    ]);
                }
                for key in theme.syntax.keys() {
                    let color = theme.get(Section::Syntax, key).unwrap();
                    for &(name, bg) in &bgs {
                        let r = contrast_ratio(color, bg);
                        assert!(r >= 3.0, "{file}: syntax {key} on {name} {r:.2}:1");
                    }
                }
            }
        }
    }

    /// `c` as CIELAB, as someone with the color vision deficiency of the Machado, Oliveira and
    /// Fernandes (2009) matrix `m`, at full severity, sees it.
    fn seen_as(c: Color32, m: [[f32; 3]; 3]) -> [f32; 3] {
        let lin = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let rgb = [lin(c.r()), lin(c.g()), lin(c.b())];
        let [r, g, b] =
            m.map(|row| (row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2]).clamp(0.0, 1.0));
        let f = |t: f32| {
            if t > 0.008856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        };
        let x = f((0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047);
        let y = f(0.2126 * r + 0.7152 * g + 0.0722 * b);
        let z = f((0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883);
        [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
    }

    #[test]
    fn color_blind_themes_keep_the_kinds_of_line_apart() {
        const NORMAL: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        const PROTAN: [[f32; 3]; 3] = [
            [0.152286, 1.052583, -0.204868],
            [0.114503, 0.786281, 0.099216],
            [-0.003882, -0.048116, 1.051998],
        ];
        const DEUTAN: [[f32; 3]; 3] = [
            [0.367322, 0.860646, -0.227968],
            [0.280085, 0.672501, 0.047413],
            [-0.011820, 0.042940, 0.968881],
        ];
        const TRITAN: [[f32; 3]; 3] = [
            [1.255528, -0.076749, -0.178779],
            [-0.078411, 0.930809, 0.147602],
            [0.004733, 0.691367, 0.303900],
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes");
        for (file, visions) in [
            (
                "colorblind-blue-orange",
                &[
                    ("normal", NORMAL),
                    ("protan", PROTAN),
                    ("deutan", DEUTAN),
                    ("tritan", TRITAN),
                ][..],
            ),
            (
                "colorblind-teal-rose",
                &[("normal", NORMAL), ("tritan", TRITAN)][..],
            ),
        ] {
            let t = read_file(&dir.join(format!("{file}.{EXT}"))).unwrap();
            for (dark, theme) in t.themes() {
                let c = crate::ui::theme::custom_colors(dark, theme);
                // The colors to tell apart, and how far apart (CIELAB ΔE) they stay at least.
                let pairs = [
                    (
                        "added_line/removed_line",
                        c.added_line,
                        c.removed_line,
                        12.0,
                    ),
                    (
                        "added_line_current/removed_line_current",
                        c.added_line_current,
                        c.removed_line_current,
                        12.0,
                    ),
                    (
                        "added_text/removed_text",
                        c.added_text,
                        c.removed_text,
                        12.0,
                    ),
                    ("added_line/changed_line", c.added_line, c.changed_line, 8.0),
                    (
                        "removed_line/changed_line",
                        c.removed_line,
                        c.changed_line,
                        8.0,
                    ),
                    (
                        "conflict_line/added_line",
                        c.conflict_line,
                        c.added_line,
                        8.0,
                    ),
                    (
                        "conflict_line/removed_line",
                        c.conflict_line,
                        c.removed_line,
                        8.0,
                    ),
                    (
                        "conflict_line/changed_line",
                        c.conflict_line,
                        c.changed_line,
                        8.0,
                    ),
                    (
                        "search_match/changed_text",
                        c.search_match,
                        c.changed_text,
                        8.0,
                    ),
                    ("search_match/added_text", c.search_match, c.added_text, 8.0),
                    (
                        "search_match/removed_text",
                        c.search_match,
                        c.removed_text,
                        8.0,
                    ),
                    ("changed_text/added_text", c.changed_text, c.added_text, 6.0),
                    (
                        "changed_text/removed_text",
                        c.changed_text,
                        c.removed_text,
                        6.0,
                    ),
                    ("moved_line/added_line", c.moved_line, c.added_line, 6.0),
                    ("moved_line/removed_line", c.moved_line, c.removed_line, 6.0),
                ];
                for &(vision, m) in visions {
                    for (what, a, b, min) in pairs {
                        let (a, b) = (seen_as(a, m), seen_as(b, m));
                        let e = a
                            .iter()
                            .zip(b)
                            .map(|(x, y)| (x - y).powi(2))
                            .sum::<f32>()
                            .sqrt();
                        assert!(e >= min, "{file} dark={dark} {vision}: {what} ΔE {e:.1}");
                    }
                }
            }
        }
    }

    /// The JSON Schema in `docs` names exactly the keys theme files have.
    #[test]
    fn the_theme_schema_matches_the_format() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/theme.schema.json");
        let schema: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(schema["$id"], SCHEMA);
        let appearance = &schema["$defs"]["appearance"]["properties"];
        for section in Section::ALL {
            let props = appearance[section.name()]["properties"]
                .as_object()
                .unwrap();
            let named: Vec<&str> = props.keys().map(String::as_str).collect();
            let mut keys = section.keys().to_vec();
            keys.sort_unstable();
            let mut named = named;
            named.sort_unstable();
            assert_eq!(named, keys, "{}", section.name());
        }
        let top: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
        assert_eq!(top, ["$schema", "dark", "light", "name"]);
    }

    #[test]
    fn a_made_text_occurrence_color_is_not_kept_as_a_set_one() {
        let light = |extra: &[(&str, &str)]| CustomTheme {
            diff: [("text", "#002B36"), ("text_background", "#FDF6E3")]
                .iter()
                .chain(extra)
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        };
        let round_trip = |theme: &CustomTheme| {
            let file = export("", theme, &CustomTheme::default());
            import(&file).unwrap().light.unwrap()
        };
        // Written to the file as every color is, it is not read back as a change.
        let theme = light(&[]);
        assert!(export("", &theme, &CustomTheme::default()).contains("text_occurrence"));
        assert_eq!(round_trip(&theme), theme);
        // One that was set stays, also when it is the built-in color, which differs from
        // what these text colors would make.
        let built_in = crate::ui::theme::custom_colors(false, &CustomTheme::default());
        for set in ["#123456".to_string(), hex(rgba(built_in.text_occurrence))] {
            let theme = light(&[("text_occurrence", &set)]);
            assert_eq!(round_trip(&theme), theme, "{set}");
        }
        // Written in lowercase by hand, it is still the made one.
        let made = hex(rgba(
            crate::ui::theme::custom_colors(false, &theme).text_occurrence,
        ));
        let lower = light(&[("text_occurrence", &made.to_lowercase())]);
        assert_eq!(round_trip(&lower), theme);
        // Every shipped theme comes back from an export as it was.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let shipped = read_file(&path).unwrap();
            let (light, dark) = (shipped.light.unwrap(), shipped.dark.unwrap());
            let back = import(&export(&light.name, &light, &dark)).unwrap();
            assert_eq!(back.light.as_ref(), Some(&light), "{path:?}");
            assert_eq!(back.dark.as_ref(), Some(&dark), "{path:?}");
        }
    }

    #[test]
    fn colors_read_and_write_as_hex() {
        assert_eq!(parse_color("#0a0B0c"), Some([10, 11, 12, 255]));
        assert_eq!(parse_color("#0A0B0C80"), Some([10, 11, 12, 128]));
        assert_eq!(parse_color("0A0B0C"), None);
        assert_eq!(hex([10, 11, 12, 255]), "#0A0B0C");
        assert_eq!(hex([10, 11, 12, 128]), "#0A0B0C80");
        let t = sample();
        let half = t.get(Section::Diff, "search_match").unwrap();
        assert_eq!(half.a(), 0x80);
    }
}
