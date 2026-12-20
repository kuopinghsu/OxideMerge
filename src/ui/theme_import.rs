//! Themes made for other programs, turned into OxideMerge theme colors: SourceGit theme files
//! (<https://github.com/sourcegit-org/sourcegit-theme>) and the KDE Plasma color scheme in use,
//! read from `kdeglobals`.
//!
//! Neither has a color for everything OxideMerge colors, so the colors they leave out are made
//! from the ones they have where that keeps them together (a hovered control from the control and
//! the text, say), and otherwise keep the built-in color of the appearance.

use crate::ui::theme_file::{hex, CustomTheme, Format, Imported, Section, ThemeError};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;

type Rgba = [u8; 4];

const BLACK_POLE: Rgba = [0, 0, 0, 255];
const WHITE_POLE: Rgba = [255, 255, 255, 255];
/// Strength of an ordinary added/changed line tint, and the probe that tells whether an ink shows.
const LINE_TINT: f32 = 0.15;
/// Channel distance at which a tint is treated as visible on the view.
const LINE_TINT_GAP: u32 = 28;
const LINE_TINT_STRENGTHEN_STEP: f32 = 0.07;
const LINE_TINT_STRENGTHEN_MAX: f32 = 0.5;
/// How far a vanishing ink is moved toward white or black before tinting.
const SHIFT_TOWARD_WHITE: f32 = 0.62;
const SHIFT_TOWARD_BLACK: f32 = 0.55;
/// Selection labels at or above this contrast keep the scheme's color (Breeze is about 2.4:1).
const ACCENT_LABEL_KEEP: f32 = 2.0;
const ACCENT_LABEL_MIN: f32 = 3.0;
const READABLE_STEP: f32 = 0.18;

/// `a` moved toward `b` by `t`, from 0 (`a`) to 1 (`b`), opaque.
fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let ch = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [ch(a[0], b[0]), ch(a[1], b[1]), ch(a[2], b[2]), 255]
}

/// The hue of `c` in degrees (0–360) and its saturation (0–1), as HSV has them.
fn hue_saturation(c: Rgba) -> (f32, f32) {
    let [r, g, b] = [c[0], c[1], c[2]].map(|v| v as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let range = max - min;
    if range <= f32::EPSILON {
        return (0.0, 0.0);
    }
    let hue = if max == r {
        60.0 * ((g - b) / range).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / range + 2.0)
    } else {
        60.0 * ((r - g) / range + 4.0)
    };
    (hue, range / max)
}

/// How far apart the hues of `a` and `b` are on the color wheel, in degrees (0–180).
fn hue_apart(a: Rgba, b: Rgba) -> f32 {
    let d = (hue_saturation(a).0 - hue_saturation(b).0).abs();
    d.min(360.0 - d)
}

/// Breeze's own focus blue, the color of changes when a scheme's focus color can't be.
const BREEZE_FOCUS: Rgba = [61, 174, 233, 255];
/// The least hue between the color of changes and those of added and removed lines and of
/// search matches.
const CHANGE_HUE_APART: f32 = 40.0;
/// The least saturation of the color of changes: a grey would read as unchanged lines.
const CHANGE_SATURATION_MIN: f32 = 0.25;

/// The color of changed lines: the scheme's focus color, which Plasma's accent color sets,
/// unless it is a grey or close in hue to one of `taken`, the colors of added and removed lines
/// and search matches, as a red, green or orange accent is. A change would then read as one of
/// those, or as nothing; Breeze's blue stands in.
fn change_color(focus: Rgba, taken: &[Option<Rgba>]) -> Rgba {
    let near = |c: &Option<Rgba>| c.is_some_and(|c| hue_apart(focus, c) < CHANGE_HUE_APART);
    if hue_saturation(focus).1 < CHANGE_SATURATION_MIN || taken.iter().any(near) {
        BREEZE_FOCUS
    } else {
        focus
    }
}

/// `c` at `strength` (0–1) opacity: a tint over whatever it is drawn on.
fn tint(c: Rgba, strength: f32) -> Rgba {
    let alpha = (strength * 255.0).round().clamp(0.0, 255.0) as u8;
    [c[0], c[1], c[2], alpha]
}

/// `c` drawn over the opaque `bg`: the opaque color it shows as.
fn over(c: Rgba, bg: Rgba) -> Rgba {
    mix(bg, [c[0], c[1], c[2], 255], c[3] as f32 / 255.0)
}

/// The WCAG relative luminance of `c`, from 0 (black) to 1 (white).
fn luminance(c: Rgba) -> f32 {
    let ch = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
}

/// Whether text on `bg` should be dark rather than light: the dark appearance has a dark
/// background.
fn is_dark(bg: Rgba) -> bool {
    luminance(bg) < 0.25
}

fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Black or white, whichever reads better on `bg`.
fn text_on(bg: Rgba) -> Rgba {
    let (black, white) = ([0x10, 0x12, 0x16, 255], [0xFF, 0xFF, 0xFF, 255]);
    if contrast(black, bg) >= contrast(white, bg) {
        black
    } else {
        white
    }
}

/// Black or white, whichever contrasts more with `bg`. White only reaches 4.5:1 on a
/// background darker than about 0.18 luminance, so a mid gray cannot be fixed by washing an
/// ink toward white.
fn pole_away_from(bg: Rgba) -> Rgba {
    if contrast(BLACK_POLE, bg) >= contrast(WHITE_POLE, bg) {
        BLACK_POLE
    } else {
        WHITE_POLE
    }
}

/// `ink` moved away from `bg` until it reads on `bg` at `min` (WCAG contrast).
fn readable_on(bg: Rgba, ink: Rgba, min: f32) -> Rgba {
    if contrast(ink, bg) >= min {
        return ink;
    }
    let toward = pole_away_from(bg);
    let mut c = ink;
    for _ in 0..16 {
        c = mix(c, toward, READABLE_STEP);
        if contrast(c, bg) >= min {
            return c;
        }
    }
    // The last mix can still fall short of `min`. The pole itself is the most readable color.
    toward
}

/// How far `c` sits from `bg`, as a sum of channel differences. Alpha is ignored.
fn apart(c: Rgba, bg: Rgba) -> u32 {
    c.iter()
        .zip(bg)
        .take(3)
        .map(|(a, b)| u32::from(a.abs_diff(b)))
        .sum()
}

/// `ink` drawn faintly over `view`. When the faint mix barely leaves the view, the ink is
/// the wrong lightness for that page (a dark green meant for text on white, on a dark view)
/// and is shifted before the tint. A color that already tints the view, such as a bright red
/// on a dark page, is left as it is. Fainter mixes (moved lines at 8%) keep that strength
/// after a shift; only a normal line strength may be raised until the tint shows.
fn tint_of(view: Rgba, ink: Rgba, t: f32) -> Rgba {
    let faint = mix(view, ink, LINE_TINT);
    let (ink, strengthen) = if apart(faint, view) >= LINE_TINT_GAP {
        (ink, false)
    } else {
        let toward = pole_away_from(view);
        let amount = if toward == WHITE_POLE {
            SHIFT_TOWARD_WHITE
        } else {
            SHIFT_TOWARD_BLACK
        };
        (mix(ink, toward, amount), t >= LINE_TINT)
    };
    let mut t = t;
    let mut c = mix(view, ink, t);
    if strengthen {
        for _ in 0..6 {
            if apart(c, view) >= LINE_TINT_GAP {
                break;
            }
            t = (t + LINE_TINT_STRENGTHEN_STEP).min(LINE_TINT_STRENGTHEN_MAX);
            c = mix(view, ink, t);
        }
    }
    c
}

//------------------------------------------------------------------------------
// - Moves the window color away from the button color by the same step, so the track is
//   darker than both in light schemes and in dark ones, where buttons are lighter too.
// - When the two are the same, as in Breeze Classic, the window moves 5 % toward the text.
//------------------------------------------------------------------------------
/// The track behind grouped buttons, from the window, button and text colors.
fn group_track(window: Rgba, control: Rgba, text: Rgba) -> Rgba {
    let step = (0..3)
        .map(|i| (control[i] as i32 - window[i] as i32).abs())
        .max();
    if step.unwrap_or(0) < 4 {
        return mix(window, text, 0.05);
    }
    let ch = |i: usize| (2 * window[i] as i32 - control[i] as i32).clamp(0, 255) as u8;
    [ch(0), ch(1), ch(2), 255]
}

/// The colors being made, by section and key, before they become a [`CustomTheme`].
#[derive(Default)]
struct Draft {
    ui: BTreeMap<&'static str, Rgba>,
    diff: BTreeMap<&'static str, Rgba>,
    syntax: BTreeMap<&'static str, Rgba>,
}

impl Draft {
    fn set(&mut self, s: Section, key: &'static str, c: Rgba) {
        debug_assert!(s.keys().contains(&key), "{key}");
        match s {
            Section::Ui => self.ui.insert(key, c),
            Section::Diff => self.diff.insert(key, c),
            Section::Syntax => self.syntax.insert(key, c),
        };
    }

    fn get(&self, s: Section, key: &str) -> Option<Rgba> {
        match s {
            Section::Ui => self.ui.get(key).copied(),
            Section::Diff => self.diff.get(key).copied(),
            Section::Syntax => self.syntax.get(key).copied(),
        }
    }

    /// Sets `key` from `make` when it is not set yet and `make` can make it.
    fn fill(&mut self, s: Section, key: &'static str, make: impl FnOnce(&Draft) -> Option<Rgba>) {
        if self.get(s, key).is_none() {
            if let Some(c) = make(self) {
                self.set(s, key, c);
            }
        }
    }

    /// The colors the application derives from others, made from the ones that are set.
    fn derive(&mut self) {
        use Section::{Diff, Ui};
        let ui = |d: &Draft, k: &str| d.get(Ui, k);
        self.fill(Ui, "accent_hover", |d| {
            Some(mix(ui(d, "accent")?, ui(d, "text")?, 0.15))
        });
        self.fill(Ui, "accent_pressed", |d| {
            Some(mix(ui(d, "accent")?, ui(d, "text")?, 0.3))
        });
        self.fill(Ui, "item_selected", |d| {
            Some(mix(ui(d, "background")?, ui(d, "accent")?, 0.25))
        });
        self.fill(Ui, "accent_text", |d| Some(text_on(ui(d, "accent")?)));
        self.fill(Ui, "text_disabled", |d| {
            Some(mix(ui(d, "text_dim")?, ui(d, "background")?, 0.45))
        });
        self.fill(Ui, "control_hover", |d| {
            Some(mix(ui(d, "control")?, ui(d, "text")?, 0.08))
        });
        self.fill(Ui, "control_pressed", |d| {
            Some(mix(ui(d, "control")?, ui(d, "text")?, 0.16))
        });
        // Items and flat buttons: the text as a tint, so they show on any surface below.
        for (key, strength) in [
            ("item_hover", 0.11),
            ("item_pressed", 0.16),
            ("control_group_hover", 0.13),
            ("control_group_pressed", 0.2),
        ] {
            self.fill(Ui, key, |d| Some(tint(ui(d, "text")?, strength)));
        }
        self.fill(Ui, "control_group", |d| {
            Some(group_track(
                ui(d, "background")?,
                ui(d, "control")?,
                ui(d, "text")?,
            ))
        });
        self.fill(Ui, "view_background", |d| ui(d, "background"));
        self.fill(Ui, "view_background_alt", |d| {
            Some(mix(ui(d, "view_background")?, ui(d, "text")?, 0.03))
        });
        // Breeze's frame color: the window moved 30 % toward the view color.
        self.fill(Ui, "frame_background", |d| {
            Some(mix(ui(d, "background")?, ui(d, "view_background")?, 0.3))
        });
        self.fill(Ui, "menu_background", |d| ui(d, "background"));
        self.fill(Ui, "tooltip_background", |d| ui(d, "menu_background"));
        self.fill(Ui, "tooltip_text", |d| ui(d, "text"));
        self.fill(Ui, "border", |d| {
            Some(mix(ui(d, "background")?, ui(d, "text")?, 0.15))
        });
        self.fill(Ui, "border_strong", |d| {
            Some(mix(ui(d, "background")?, ui(d, "text")?, 0.3))
        });
        self.fill(Ui, "transparency_checker_1", |d| {
            Some(mix(ui(d, "background")?, ui(d, "text")?, 0.04))
        });
        self.fill(Ui, "transparency_checker_2", |d| {
            Some(mix(ui(d, "background")?, ui(d, "text")?, 0.1))
        });
        let diff = |d: &Draft, k: &str| d.get(Diff, k);
        // The current difference is a little stronger than the others, toward its highlight.
        for (sel, base, toward) in [
            ("added_line_current", "added_line", "added_text"),
            ("removed_line_current", "removed_line", "removed_text"),
            ("changed_line_current", "changed_line", "changed_text"),
            ("conflict_line_current", "conflict_line", "conflict_marker"),
        ] {
            self.fill(Diff, sel, |d| {
                Some(mix(diff(d, base)?, diff(d, toward)?, 0.3))
            });
        }
        self.fill(Diff, "missing_line_current", |d| {
            Some(mix(diff(d, "missing_line")?, diff(d, "text")?, 0.05))
        });
        self.fill(Diff, "gutter_text", |d| {
            // Dim toward the page, then ensure contrast on every surface that paints with it:
            // gutter marks (3:1), ignored content on ignored_line / text_background (4.5:1).
            let bg = diff(d, "text_background")?;
            let ignored = diff(d, "ignored_line").unwrap_or(bg);
            let gutter = diff(d, "gutter_background").unwrap_or(bg);
            let mut ink = mix(diff(d, "text")?, bg, 0.5);
            ink = readable_on(bg, ink, 4.5);
            ink = readable_on(ignored, ink, 4.5);
            Some(readable_on(gutter, ink, 3.0))
        });
    }

    fn into_theme(self, name: String) -> CustomTheme {
        let strings = |m: BTreeMap<&'static str, Rgba>| -> BTreeMap<String, String> {
            m.into_iter()
                .map(|(k, c)| (k.to_string(), hex(c)))
                .collect()
        };
        CustomTheme {
            name,
            ui: strings(self.ui),
            diff: strings(self.diff),
            syntax: strings(self.syntax),
        }
    }
}

/// The keys of SourceGit's `BasicColors` and the colors each one gives.
const SOURCEGIT: &[(&str, Section, &str)] = &[
    ("Window", Section::Ui, "background"),
    ("TitleBar", Section::Ui, "bar_background"),
    ("ToolBar", Section::Ui, "frame_background"),
    ("Popup", Section::Ui, "menu_background"),
    ("Contents", Section::Ui, "view_background"),
    ("Contents", Section::Diff, "text_background"),
    ("Contents", Section::Diff, "overview_background"),
    ("Border0", Section::Ui, "border"),
    ("Border1", Section::Ui, "border_strong"),
    ("FlatButton.Background", Section::Ui, "control"),
    ("FlatButton.BackgroundHovered", Section::Ui, "control_hover"),
    (
        "FlatButton.BackgroundHovered",
        Section::Ui,
        "control_group_hover",
    ),
    ("FG1", Section::Ui, "text"),
    ("FG1", Section::Diff, "text"),
    ("FG2", Section::Ui, "text_dim"),
    ("SystemAccentColor", Section::Ui, "accent"),
    ("SystemAccentColor", Section::Diff, "current_line"),
    ("Diff.EmptyBG", Section::Diff, "missing_line"),
    ("Diff.AddedBG", Section::Diff, "added_line"),
    ("Diff.DeletedBG", Section::Diff, "removed_line"),
    ("Diff.AddedHighlight", Section::Diff, "added_text"),
    ("Diff.DeletedHighlight", Section::Diff, "removed_text"),
    ("Diff.BlockBorderHighlight", Section::Diff, "change_marker"),
];

/// A SourceGit color: `#RRGGBB`, or `#AARRGGBB` with the alpha first, as SourceGit reads it.
fn sourcegit_color(s: &str) -> Option<Rgba> {
    let digits = s.strip_prefix('#')?;
    if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    Some(if digits.len() == 8 {
        [byte(2)?, byte(4)?, byte(6)?, byte(0)?]
    } else {
        [byte(0)?, byte(2)?, byte(4)?, 255]
    })
}

/// Whether `obj` is a SourceGit theme rather than an OxideMerge one.
pub fn is_sourcegit(obj: &Map<String, Value>) -> bool {
    obj.contains_key("BasicColors") && !obj.contains_key("light") && !obj.contains_key("dark")
}

/// The theme of a SourceGit theme file. SourceGit themes change the colors of its light or dark
/// theme, without saying which: the window color tells. Their other settings (the commit graph's
/// colors, say) have nothing to color in OxideMerge and are left alone, as are colors with no
/// counterpart here. See-through colors are drawn over the background they are used on.
pub fn sourcegit(obj: &Map<String, Value>) -> Result<Imported, ThemeError> {
    let basic = obj
        .get("BasicColors")
        .and_then(Value::as_object)
        .ok_or_else(|| ThemeError::NotSection("BasicColors".into()))?;
    let color = |key: &str| -> Result<Option<Rgba>, ThemeError> {
        let Some(v) = basic.get(key) else {
            return Ok(None);
        };
        let bad = || ThemeError::BadColor {
            key: format!("BasicColors.{key}"),
            value: v.as_str().map_or_else(|| v.to_string(), str::to_string),
        };
        v.as_str()
            .and_then(sourcegit_color)
            .map(Some)
            .ok_or_else(bad)
    };
    let window = color("Window")?
        .or(color("Contents")?)
        .ok_or_else(|| ThemeError::MissingKey("BasicColors.Window".into()))?;
    let window = over(window, [0, 0, 0, 255]);
    let dark = is_dark(window);
    let contents = color("Contents")?.map_or(window, |c| over(c, window));
    let mut d = Draft::default();
    for &(key, section, ours) in SOURCEGIT {
        if let Some(c) = color(key)? {
            let bg = if section == Section::Diff || key == "Contents" {
                contents
            } else {
                window
            };
            d.set(section, ours, over(c, bg));
        }
    }
    d.derive();
    Ok(Imported::one(
        dark,
        d.into_theme(String::new()),
        Format::SourceGit,
    ))
}

/// The `kdeglobals` file of the KDE Plasma session: in `$XDG_CONFIG_HOME`, else `~/.config`.
pub fn kdeglobals_path() -> Option<PathBuf> {
    // Unit tests must not follow the color scheme of the machine they run on.
    if cfg!(test) {
        return Some(std::env::temp_dir().join("oxidemerge-test-no-kdeglobals"));
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))?;
    Some(config.join("kdeglobals"))
}

/// Whether this session has a KDE Plasma color scheme to follow.
pub fn kde_available() -> bool {
    kdeglobals_path().is_some_and(|p| p.is_file())
}

/// The `[Colors:…]` groups of a `kdeglobals` file, by group and key, as colors.
fn kde_groups(text: &str) -> BTreeMap<String, BTreeMap<String, Rgba>> {
    let mut groups: BTreeMap<String, BTreeMap<String, Rgba>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            // `[Colors:Header][Inactive]` is the dimmed header, not the header.
            current = name
                .strip_prefix("Colors:")
                .filter(|group| !group.contains(']'))
                .map(str::to_string);
            continue;
        }
        let (Some(group), Some((key, value))) = (&current, line.split_once('=')) else {
            continue;
        };
        let parts: Vec<u8> = value
            .split(',')
            .map_while(|p| p.trim().parse::<u8>().ok())
            .collect();
        let c = match parts[..] {
            [r, g, b] if value.split(',').count() == 3 => [r, g, b, 255],
            [r, g, b, a] if value.split(',').count() == 4 => [r, g, b, a],
            _ => continue,
        };
        // A key with a qualifier ("Key[$e]", a disabled state) fills the plain key when that
        // is absent, and does not replace it.
        let raw = key.trim();
        let plain = raw.split('[').next().unwrap_or_default().trim();
        if plain.is_empty() {
            continue;
        }
        let slot = groups.entry(group.clone()).or_default();
        if raw.contains('[') {
            slot.entry(plain.to_string()).or_insert(c);
        } else {
            slot.insert(plain.to_string(), c);
        }
    }
    groups
}

/// The "Frames and outlines" contrast of `kdeglobals`, `[KDE] frameContrast`, 0.2 by default.
fn kde_frame_contrast(text: &str) -> f32 {
    let mut in_kde = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_kde = line == "[KDE]";
        } else if let Some(v) = line.strip_prefix("frameContrast=").filter(|_| in_kde) {
            if let Ok(v) = v.trim().parse::<f32>() {
                return v.clamp(0.0, 1.0);
            }
        }
    }
    0.2
}

/// The theme of the KDE Plasma color scheme in a `kdeglobals` file, or none when it has no
/// window colors. The scheme's own name, from `[General] Name` or else `ColorScheme`, names
/// the theme.
pub fn kde(text: &str) -> Option<Imported> {
    let groups = kde_groups(text);
    let get = |group: &str, key: &str| groups.get(group).and_then(|g| g.get(key)).copied();
    let window = over(get("Window", "BackgroundNormal")?, [0, 0, 0, 255]);
    let text_color = get("Window", "ForegroundNormal")?;
    let fg = readable_on(window, over(text_color, window), 4.5);
    let view = get("View", "BackgroundNormal").map_or(window, |c| over(c, window));
    let view_text = get("View", "ForegroundNormal").unwrap_or(text_color);
    let accent = get("Selection", "BackgroundNormal").or(get("View", "DecorationFocus"));
    let focus = get("View", "DecorationFocus").or(accent);
    let positive = get("View", "ForegroundPositive");
    let negative = get("View", "ForegroundNegative");
    let neutral = get("View", "ForegroundNeutral");
    let change = focus.map(|c| change_color(c, &[positive, negative, neutral]));
    let frame_contrast = kde_frame_contrast(text);
    let mut d = Draft::default();
    use Section::{Diff, Ui};
    d.set(Ui, "background", window);
    d.set(Ui, "text", fg);
    // Breeze paints the menu bar with Header, unless the window text would not read on it.
    let bar = get("Header", "BackgroundNormal")
        .map(|c| over(c, window))
        .filter(|bar| contrast(fg, *bar) >= 4.5)
        .unwrap_or(window);
    d.set(Ui, "bar_background", bar);
    d.set(Ui, "view_background", view);
    if let Some(c) = get("View", "BackgroundAlternate") {
        d.set(Ui, "view_background_alt", over(c, view));
    }
    // Breeze draws frames and menus in the window color moved 30 % toward the view color.
    d.set(Ui, "frame_background", mix(window, view, 0.3));
    d.set(Ui, "menu_background", mix(window, view, 0.3));
    if let Some(c) = get("Tooltip", "BackgroundNormal") {
        let tip = over(c, window);
        d.set(Ui, "tooltip_background", tip);
        let tip_text = get("Tooltip", "ForegroundNormal").map_or(fg, |t| over(t, tip));
        d.set(Ui, "tooltip_text", tip_text);
    }
    if let Some(c) = get("Window", "ForegroundInactive") {
        d.set(Ui, "text_dim", readable_on(window, over(c, window), 3.0));
    }
    if let Some(c) = get("Button", "BackgroundNormal") {
        d.set(Ui, "control", over(c, window));
    }
    // Borders: the window color mixed toward its text by the "Frames and outlines" contrast.
    d.set(Ui, "border", mix(window, fg, frame_contrast));
    d.set(
        Ui,
        "border_strong",
        mix(window, fg, (frame_contrast * 1.5).min(1.0)),
    );
    // Hover: the hover color at 30 % (Breeze's Metrics::Blend_Value) as a tint on items, as on
    // Breeze's menu items; raised buttons are only tinted toward it.
    if let Some(h) = get("View", "DecorationHover").or(focus) {
        let h = over(h, window);
        let button = d.get(Ui, "control").unwrap_or(window);
        d.set(Ui, "control_hover", mix(button, h, 0.15));
        d.set(Ui, "control_pressed", mix(button, h, 0.3));
        d.set(Ui, "item_hover", tint(h, 0.3));
        d.set(Ui, "item_pressed", tint(h, 0.45));
    }
    // Flat buttons: the text as a tint, as a mid-tone hover color can match the track.
    d.set(Ui, "control_group_hover", tint(fg, 0.13));
    d.set(Ui, "control_group_pressed", tint(fg, 0.2));
    // The ring of the focused control: the scheme's focus decoration, as Breeze draws it, when
    // it isn't the accent the ring follows anyway.
    if let Some(c) = get("View", "DecorationFocus").map(|c| over(c, window)) {
        if Some(c) != accent.map(|a| over(a, window)) {
            d.set(Ui, "focus", c);
        }
    }
    if let Some(c) = accent {
        d.set(Ui, "accent", over(c, window));
        d.set(Diff, "current_line", over(c, window));
        // Selected rows: half way to the accent, clearly stronger than the 30 % hover tint.
        d.set(Ui, "item_selected", mix(view, over(c, window), 0.5));
    }
    if let Some(c) = get("Selection", "ForegroundNormal") {
        if let Some(accent) = accent {
            // Breeze keeps a pale label on the accent (~2.4:1). Only a label that nearly
            // vanishes is moved; the scheme's own choice stays otherwise.
            let label = over(c, accent);
            let label = if contrast(label, accent) >= ACCENT_LABEL_KEEP {
                label
            } else {
                readable_on(accent, label, ACCENT_LABEL_MIN)
            };
            d.set(Ui, "accent_text", label);
        }
    }
    for (key, c) in [
        ("success", positive),
        ("warning", neutral),
        ("danger", negative),
    ] {
        if let Some(c) = c {
            d.set(Ui, key, readable_on(window, over(c, window), 4.5));
        }
    }
    // Line colors: the scheme's own colors for good, bad and changes, faint over the view.
    d.set(Diff, "text_background", view);
    d.set(Diff, "text", readable_on(view, over(view_text, view), 4.5));
    d.set(Diff, "overview_background", view);
    d.set(Diff, "gutter_background", mix(view, view_text, 0.03));
    d.set(Diff, "missing_line", mix(view, view_text, 0.05));
    d.set(Diff, "ignored_line", mix(view, view_text, 0.02));
    d.set(Diff, "table_grid_line", mix(view, view_text, 0.15));
    let tint = |c: Option<Rgba>, t: f32| c.map(|c| tint_of(view, c, t));
    for (key, color, t) in [
        ("added_line", positive, LINE_TINT),
        ("added_text", positive, 0.35),
        ("removed_line", negative, LINE_TINT),
        ("removed_text", negative, 0.35),
        ("conflict_line", negative, 0.22),
        ("changed_line", change, LINE_TINT),
        ("changed_text", change, 0.35),
        ("moved_line", change, 0.08),
        ("search_match", neutral, 0.4),
    ] {
        if let Some(c) = tint(color, t) {
            d.set(Diff, key, c);
        }
    }
    // These are drawn as bars and marks, so they need the non-text contrast of 3:1 on the view.
    // A dark red meant for text on white is otherwise lost on a dark page.
    if let Some(c) = positive {
        d.set(Diff, "added_marker", readable_on(view, over(c, view), 3.0));
    }
    if let Some(c) = negative {
        let c = readable_on(view, over(c, view), 3.0);
        d.set(Diff, "conflict_marker", c);
        d.set(Diff, "removed_marker", c);
    }
    // Bars and overview chrome: mark contrast. Status labels read as body text: AA text.
    if let Some(c) = focus {
        d.set(
            Diff,
            "overview_viewport",
            readable_on(view, over(c, view), 3.0),
        );
    }
    if let Some(c) = change {
        d.set(Diff, "change_marker", readable_on(view, over(c, view), 3.0));
        d.set(Diff, "modified", readable_on(view, over(c, view), 4.5));
    }
    // Moved is distinct from modified: a purple tint of the color of changes when available.
    if let Some(c) = change {
        let purple = mix(c, [0x96, 0x65, 0xCE, 255], 0.55);
        d.set(Diff, "moved", readable_on(view, over(purple, view), 4.5));
    }
    d.set(
        Diff,
        "unchanged",
        readable_on(view, mix(view, view_text, 0.45), 4.5),
    );
    d.derive();
    let general = |key: &str| {
        text.lines()
            .skip_while(|l| l.trim() != "[General]")
            .skip(1)
            .take_while(|l| !l.trim_start().starts_with('['))
            .find_map(|l| {
                let (k, v) = l.trim().split_once('=')?;
                let v = v.trim();
                (k.trim() == key && !v.is_empty()).then_some(v)
            })
    };
    let name = general("Name")
        .or_else(|| general("ColorScheme"))
        .unwrap_or("KDE Plasma")
        .to_string();
    Some(Imported::one(
        is_dark(window),
        d.into_theme(name),
        Format::Kde,
    ))
}

/// The KDE Plasma color scheme in use, read from [`kdeglobals_path`].
pub fn kde_current() -> Option<Imported> {
    let text = std::fs::read_to_string(kdeglobals_path()?).ok()?;
    kde(&text)
}

/// The light and dark colors on screen: those of the settings, or with KDE colors on, those of
/// `kde` (the scheme read by [`kde_current`]) where it has them, with the diff colors of a
/// migrated accessibility setting laid over it.
pub fn shown_themes<'a>(
    cfg: &'a crate::config::Config,
    kde: Option<&'a Imported>,
) -> (Cow<'a, CustomTheme>, Cow<'a, CustomTheme>) {
    let kde = kde.filter(|_| cfg.kde_colors);
    let pick = |scheme: Option<&'a CustomTheme>, own: &'a CustomTheme| match scheme {
        Some(base) if cfg.migrated_accessible_kde => {
            let mut result = base.clone();
            result.diff.extend(own.diff.clone());
            for key in ["success", "danger"] {
                if let Some(color) = own.ui.get(key) {
                    result.ui.insert(key.to_owned(), color.clone());
                }
            }
            Cow::Owned(result)
        }
        Some(base) => Cow::Borrowed(base),
        None => Cow::Borrowed(own),
    };
    (
        pick(kde.and_then(|k| k.light.as_ref()), &cfg.light_colors),
        pick(kde.and_then(|k| k.dark.as_ref()), &cfg.dark_colors),
    )
}

/// The light colors on screen, for a printed report: [`shown_themes`] with the KDE scheme read
/// now when the colors follow it.
pub fn shown_light(cfg: &crate::config::Config) -> CustomTheme {
    let kde = cfg.kde_colors.then(kde_current).flatten();
    shown_themes(cfg, kde.as_ref()).0.into_owned()
}

/// When `kdeglobals` last changed, to tell when the color scheme may have changed.
pub fn kdeglobals_changed() -> Option<std::time::SystemTime> {
    std::fs::metadata(kdeglobals_path()?).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme_file::import;

    #[test]
    fn shown_themes_follow_kde_and_lay_migrated_diff_colors_over_it() {
        let mut cfg = crate::config::Config::default();
        cfg.light_colors
            .diff
            .insert("added_line".into(), "#0000FF".into());
        cfg.light_colors
            .ui
            .insert("background".into(), "#111111".into());
        let mut scheme = CustomTheme::default();
        scheme.ui.insert("background".into(), "#EEEEEE".into());
        let kde = Imported {
            light: Some(scheme.clone()),
            dark: None,
            format: Format::Kde,
        };
        // KDE colors off: the settings' own colors, even with a scheme read.
        assert_eq!(*shown_themes(&cfg, Some(&kde)).0, cfg.light_colors);
        // KDE colors on: the scheme, not the hidden colors of the settings.
        cfg.kde_colors = true;
        assert_eq!(*shown_themes(&cfg, Some(&kde)).0, scheme);
        assert_eq!(*shown_themes(&cfg, Some(&kde)).1, cfg.dark_colors);
        // Migrated: the scheme with the accessible diff colors over it.
        cfg.migrated_accessible_kde = true;
        let light = shown_themes(&cfg, Some(&kde)).0.into_owned();
        assert_eq!(light.ui.get("background").unwrap(), "#EEEEEE");
        assert_eq!(light.diff.get("added_line").unwrap(), "#0000FF");
    }

    /// A SourceGit theme as their repository has them (Nord, MIT license).
    const NORD: &str = r##"{
      "BasicColors": {
        "Window": "#2e3440", "WindowBorder": "#2e3440", "TitleBar": "#434c5e",
        "ToolBar": "#2e3440", "Popup": "#2e3440", "Contents": "#2e3440", "SubPanel": "#2e3440",
        "Badge": "#4c566a", "BadgeFG": "#eceff4", "Border0": "#3b4252", "Border1": "#3b4252",
        "Border2": "#3b4252", "FlatButton.Background": "#2e3440",
        "FlatButton.BackgroundHovered": "#3b4252", "FG1": "#e5e9f0", "FG2": "#d8dee9",
        "Diff.EmptyBG": "#3b4252", "Diff.AddedBG": "#556259", "Diff.DeletedBG": "#5E434E",
        "Diff.AddedHighlight": "#7C9073", "Diff.DeletedHighlight": "#8F525C",
        "SystemAccentColor": "#4c566a"
      },
      "OpacityForNotMergedCommits": 0.4,
      "GraphColors": ["#bf616a", "#d08770", "#ebcb8b", "#ebcb8b", "#b48ead"]
    }"##;

    /// The one appearance a SourceGit theme or a KDE scheme gives.
    fn theme(t: &Imported) -> &CustomTheme {
        assert_eq!(t.themes().count(), 1);
        t.themes().next().unwrap().1
    }

    #[test]
    fn sourcegit_themes_import_into_the_appearance_they_are_for() {
        let t = import(NORD).unwrap();
        assert_eq!(t.format, Format::SourceGit);
        assert!(t.dark.is_some() && t.light.is_none());
        let ui = |k: &str| theme(&t).ui.get(k).map(String::as_str);
        let diff = |k: &str| theme(&t).diff.get(k).map(String::as_str);
        assert_eq!(ui("background"), Some("#2E3440"));
        assert_eq!(ui("bar_background"), Some("#434C5E"));
        assert_eq!(ui("text"), Some("#E5E9F0"));
        assert_eq!(ui("accent"), Some("#4C566A"));
        assert_eq!(diff("added_line"), Some("#556259"));
        assert_eq!(diff("removed_text"), Some("#8F525C"));
        assert_eq!(diff("text_background"), Some("#2E3440"));
        // Text on the grey accent is light, to read on it.
        assert_eq!(ui("accent_text"), Some("#FFFFFF"));
        assert!(theme(&t).diff.contains_key("added_line_current"));
        // A light one goes to the light appearance.
        let light = import(r##"{"BasicColors": {"Window": "#FDF6E3", "FG1": "#586E75"}}"##);
        assert!(light.unwrap().light.is_some());
    }

    #[test]
    fn sourcegit_colors_with_alpha_are_read_as_sourcegit_does_and_made_opaque() {
        assert_eq!(sourcegit_color("#80FF0000"), Some([0xFF, 0, 0, 0x80]));
        assert_eq!(sourcegit_color("#ff0000"), Some([0xFF, 0, 0, 0xFF]));
        assert_eq!(sourcegit_color("#ff00"), None);
        // Half-transparent white added lines over a black view show as mid grey.
        let t = import(
            r##"{"BasicColors": {"Window": "#000000", "Contents": "#000000",
                 "Diff.AddedBG": "#80FFFFFF"}}"##,
        )
        .unwrap();
        assert_eq!(theme(&t).diff["added_line"], "#808080");
    }

    #[test]
    fn broken_sourcegit_themes_are_refused_with_the_reason() {
        assert_eq!(
            import(r#"{"BasicColors": 3}"#).unwrap_err(),
            ThemeError::NotSection("BasicColors".into())
        );
        assert_eq!(
            import(r##"{"BasicColors": {"FG1": "#FFFFFF"}}"##).unwrap_err(),
            ThemeError::MissingKey("BasicColors.Window".into())
        );
        assert_eq!(
            import(r##"{"BasicColors": {"Window": "#000000", "FG1": "white"}}"##).unwrap_err(),
            ThemeError::BadColor {
                key: "BasicColors.FG1".into(),
                value: "white".into()
            }
        );
        // Settings with nothing to color here are no reason to refuse a theme.
        let extra = r##"{"BasicColors": {"Window": "#000000", "Unknown.Key": "#123456"},
                         "GraphPenThickness": 2}"##;
        assert!(import(extra).is_ok());
    }

    /// The Breeze Dark scheme as Plasma writes it to `kdeglobals`, shortened.
    const BREEZE_DARK: &str = "\
[ColorEffects:Disabled]
Color=56,56,56

[Colors:Button]
BackgroundNormal=41,44,48
ForegroundNormal=252,252,252

[Colors:Header]
BackgroundNormal=41,44,48

[Colors:Selection]
BackgroundNormal=61,174,233
ForegroundNormal=252,252,252

[Colors:View]
BackgroundNormal=20,22,24
DecorationFocus=61,174,233
ForegroundNegative=218,68,83
ForegroundNeutral=246,116,0
ForegroundNormal=252,252,252
ForegroundPositive=39,174,96

[Colors:Window]
BackgroundAlternate=41,44,48
BackgroundNormal=32,35,38
ForegroundInactive=161,169,177
ForegroundNormal=252,252,252

[General]
ColorScheme=BreezeDark
Name=Breeze Dark

[KDE]
LookAndFeelPackage=org.kde.breezedark.desktop
";

    #[test]
    fn a_red_green_or_grey_accent_leaves_changes_in_breeze_blue() {
        let with_accent = |rgb: &str| {
            let text = BREEZE_DARK
                .replace(
                    "DecorationFocus=61,174,233",
                    &format!("DecorationFocus={rgb}"),
                )
                .replace(
                    "[Colors:Selection]\nBackgroundNormal=61,174,233",
                    &format!("[Colors:Selection]\nBackgroundNormal={rgb}"),
                );
            theme(&kde(&text).unwrap()).clone()
        };
        let breeze = with_accent("61,174,233");
        // Pink, green, orange and grey accents, as `plasma-apply-colorscheme --accent-color`
        // writes them: the accent follows, changed lines stay Breeze's.
        for rgb in ["233,30,99", "39,174,96", "246,116,0", "128,128,128"] {
            let t = with_accent(rgb);
            assert_ne!(t.ui["accent"], breeze.ui["accent"], "{rgb}");
            for key in [
                "changed_line",
                "changed_text",
                "moved_line",
                "change_marker",
                "modified",
            ] {
                assert_eq!(t.diff[key], breeze.diff[key], "{rgb} {key}");
            }
        }
        // An accent apart from them all, as purple or indigo, colors the changes as before.
        for rgb in ["155,89,182", "63,81,181"] {
            let t = with_accent(rgb);
            assert_ne!(t.diff["changed_line"], breeze.diff["changed_line"], "{rgb}");
            assert_eq!(
                t.diff["overview_viewport"], t.diff["change_marker"],
                "{rgb}"
            );
        }
        assert!(hue_apart([233, 30, 99, 255], [218, 68, 83, 255]) < CHANGE_HUE_APART);
        assert!((hue_apart([255, 0, 0, 255], [0, 0, 255, 255]) - 120.0).abs() < 0.01);
        assert!((hue_apart([255, 0, 10, 255], [255, 10, 0, 255]) - 4.7).abs() < 0.1);
    }

    #[test]
    fn the_kde_color_scheme_becomes_a_theme_of_its_appearance() {
        let t = kde(BREEZE_DARK).unwrap();
        assert_eq!(t.format, Format::Kde);
        assert!(t.dark.is_some() && t.light.is_none());
        assert_eq!(theme(&t).name, "Breeze Dark");
        let ui = |k: &str| theme(&t).ui[k].as_str();
        assert_eq!(ui("background"), "#202326");
        assert_eq!(ui("bar_background"), "#292C30");
        assert_eq!(ui("view_background"), "#141618");
        assert_eq!(ui("accent"), "#3DAEE9");
        assert_eq!(ui("success"), "#27AE60");
        // Breeze's pale selection label stays, even under 3:1 on the accent.
        assert_eq!(ui("accent_text"), "#FCFCFC");
        assert_eq!(theme(&t).diff["text_background"], "#141618");
        // Every color it sets is one the theme format has, and the result reads back.
        let file = crate::ui::theme_file::export("", &CustomTheme::default(), theme(&t));
        let back = import(&file).unwrap();
        assert!(back.dark.is_some());
        // The text stays readable on the line colors made from the scheme.
        let c = crate::ui::theme::custom_colors(true, theme(&t));
        for bg in [
            c.added_line,
            c.removed_line,
            c.changed_line,
            c.conflict_line,
            c.search_match,
            c.changed_text,
        ] {
            assert!(
                crate::ui::theme::contrast_ratio(c.text, bg) >= 4.5,
                "{bg:?}"
            );
        }
        // Status labels are body text: AA text contrast on the view (not only mark 3:1).
        for (name, ink) in [
            ("modified", c.modified),
            ("moved", c.moved),
            ("unchanged", c.unchanged),
        ] {
            let r = crate::ui::theme::contrast_ratio(ink, c.text_background);
            assert!(
                r >= 4.5,
                "{name} {ink:?} on {:?}: {r:.2}:1",
                c.text_background
            );
        }
        // A light scheme goes to the light appearance.
        let light = BREEZE_DARK
            .replace("BackgroundNormal=32,35,38", "BackgroundNormal=239,240,241")
            .replace("ForegroundNormal=252,252,252", "ForegroundNormal=35,38,41");
        assert!(kde(&light).unwrap().light.is_some());
    }

    #[test]
    fn breeze_light_schemes_follow_breeze_for_bars_frames_and_hover() {
        // Breeze Light: the bar takes the Header color, frames and menus lean toward the
        // view, borders take the default 20 % contrast, and the track is darker than both.
        let light = "[Colors:Window]\nBackgroundNormal=239,240,241\n\
                     BackgroundAlternate=227,229,231\nForegroundNormal=35,38,41\n\
                     [Colors:Header]\nBackgroundNormal=222,224,226\n\
                     [Colors:Button]\nBackgroundNormal=252,252,252\n\
                     [Colors:View]\nBackgroundNormal=255,255,255\nDecorationFocus=61,174,233\n";
        let t = kde(light).unwrap();
        let ui = |k: &str| theme(&t).ui[k].clone();
        assert_eq!(ui("bar_background"), "#DEE0E2");
        assert_eq!(ui("frame_background"), "#F4F5F5");
        assert_eq!(ui("menu_background"), "#F4F5F5");
        assert_eq!(ui("control_group"), "#E2E4E6");
        assert_eq!(ui("border"), "#C6C8C9");
        assert_eq!(ui("control_hover"), "#DFF0F9");
        assert_eq!(ui("control_pressed"), "#C3E5F6");
        assert_eq!(ui("item_hover"), "#3DAEE94D");
        assert_eq!(ui("control_group_pressed"), "#23262933");
        assert_eq!(ui("item_selected"), "#9ED7F4");
        // A higher "Frames and outlines" contrast darkens the borders.
        let t = kde(&format!("{light}[KDE]\nframeContrast=0.4\n")).unwrap();
        assert_eq!(theme(&t).ui["border"], "#9D9FA1");
        // Breeze Classic has no Header group, and its buttons are the window color.
        let classic = "[Colors:Window]\nBackgroundNormal=239,240,241\n\
                       BackgroundAlternate=189,195,199\nForegroundNormal=35,38,39\n\
                       [Colors:Button]\nBackgroundNormal=239,240,241\n";
        let t = kde(classic).unwrap();
        assert_eq!(theme(&t).ui["bar_background"], "#EFF0F1");
        assert_eq!(theme(&t).ui["control_group"], "#E5E6E7");
    }

    #[test]
    fn kdeglobals_without_colors_or_with_odd_lines_give_what_they_can() {
        assert!(kde("[General]\nColorScheme=X\n").is_none());
        let odd = "[Colors:Window]\nBackgroundNormal=1,2\nBackgroundNormal[$e]=10,20,30\n\
                   ForegroundNormal=200,200,200,255\nJunk\n[Colors:View]\nBackgroundNormal=300,0,0\n";
        let t = kde(odd).unwrap();
        assert_eq!(theme(&t).ui["background"], "#0A141E");
        assert_eq!(theme(&t).ui["view_background"], "#0A141E");
        assert_eq!(theme(&t).name, "KDE Plasma");
        // The disabled color does not replace the one in use, and an inactive header is not
        // the header.
        let kept = "\
[Colors:Window]
BackgroundNormal=10,20,30
BackgroundNormal[$d]=1,1,1
ForegroundNormal=200,200,200
[Colors:Header]
BackgroundNormal=40,50,60
[Colors:Header][Inactive]
BackgroundNormal=1,1,1
";
        let kept = kde(kept).unwrap();
        assert_eq!(theme(&kept).ui["background"], "#0A141E");
        assert_eq!(theme(&kept).ui["bar_background"], "#28323C");
    }

    /// Oxygen Dark's positive green is the dark green of a light page. On its dark window that
    /// green is nearly invisible, as a status color and as the tint of an added line.
    #[test]
    fn a_dark_positive_color_on_a_dark_scheme_still_reads() {
        let text = "\
[Colors:View]
BackgroundNormal=30,29,29
ForegroundNormal=255,230,222
ForegroundPositive=0,110,40
ForegroundNeutral=176,128,0
ForegroundNegative=191,3,3
DecorationFocus=240,213,194
[Colors:Window]
BackgroundNormal=38,36,35
ForegroundNormal=255,232,223
[Colors:Selection]
BackgroundNormal=247,159,82
ForegroundNormal=38,36,35
[General]
Name=Oxygen Dark
";
        let t = kde(text).unwrap();
        assert_eq!(theme(&t).name, "Oxygen Dark");
        let c = crate::ui::theme::custom_colors(true, theme(&t));
        for (what, fg) in [
            ("success", c.ui.success),
            ("warning", c.ui.warning),
            ("danger", c.ui.danger),
        ] {
            assert!(
                crate::ui::theme::contrast_ratio(fg, c.ui.background) >= 4.5,
                "{what} {fg:?} on {:?}",
                c.ui.background
            );
        }
        assert!(
            crate::ui::theme::contrast_ratio(c.conflict_marker, c.text_background) >= 3.0,
            "conflict_marker {:?}",
            c.conflict_marker
        );
        assert_ne!(c.added_line, c.text_background);
        assert!(
            crate::ui::theme::contrast_ratio(c.text, c.added_line) >= 4.5,
            "text on added {:?}",
            c.added_line
        );
        // The line is greener than the view, not only a shade darker.
        assert!(c.added_line.g() > c.added_line.r() && c.added_line.g() > c.text_background.g());
        // A bright red already tints a dark view: the removed line stays redder than the page,
        // without washing the ink toward white.
        assert!(
            c.removed_line.r() > c.removed_line.g() && c.removed_line.r() > c.text_background.r()
        );
        // The same gold, on a light page, is too pale to read as a warning.
        let light = text
            .replace("BackgroundNormal=30,29,29", "BackgroundNormal=255,255,255")
            .replace("BackgroundNormal=38,36,35", "BackgroundNormal=214,210,208")
            .replace("ForegroundNormal=255,232,223", "ForegroundNormal=34,31,30")
            .replace("ForegroundNormal=255,230,222", "ForegroundNormal=34,31,30");
        let light = kde(&light).unwrap();
        let c = crate::ui::theme::custom_colors(false, theme(&light));
        for (what, fg) in [
            ("success", c.ui.success),
            ("warning", c.ui.warning),
            ("danger", c.ui.danger),
        ] {
            assert!(
                crate::ui::theme::contrast_ratio(fg, c.ui.background) >= 4.5,
                "{what} {fg:?} on {:?}",
                c.ui.background
            );
        }
    }

    /// A mid gray is darker than half and still too light for white text. Washing a pale ink
    /// toward white leaves it unreadable; it has to move toward black.
    #[test]
    fn a_pale_color_on_a_mid_gray_scheme_moves_toward_black() {
        let text = "\
[Colors:Window]
BackgroundNormal=128,128,128
ForegroundNormal=255,255,255
[Colors:View]
BackgroundNormal=128,128,128
ForegroundNormal=255,255,255
ForegroundNeutral=255,220,80
";
        let t = kde(text).unwrap();
        let c = crate::ui::theme::custom_colors(true, theme(&t));
        assert!(
            crate::ui::theme::contrast_ratio(c.ui.warning, c.ui.background) >= 4.5,
            "warning {:?} on {:?}",
            c.ui.warning,
            c.ui.background
        );
        assert!(c.ui.warning.r() < 80, "{:?}", c.ui.warning);
    }

    /// Moved lines are an 8% tint. They stay quieter than a changed line, both when the focus
    /// color already shows at 15% and when it has to be shifted first.
    #[test]
    fn a_faint_tint_stays_fainter_than_a_changed_line() {
        let base = "\
[Colors:Window]
BackgroundNormal=38,36,35
ForegroundNormal=255,232,223
[Colors:View]
BackgroundNormal=30,29,29
ForegroundNormal=255,230,222
";
        let shown = kde(&format!("{base}DecorationFocus=110,99,99\n")).unwrap();
        let c = crate::ui::theme::custom_colors(true, theme(&shown));
        let dist = |a: egui::Color32, b: egui::Color32| {
            i32::from(a.r().abs_diff(b.r()))
                + i32::from(a.g().abs_diff(b.g()))
                + i32::from(a.b().abs_diff(b.b()))
        };
        assert!(
            dist(c.moved_line, c.text_background) < dist(c.changed_line, c.text_background),
            "moved {:?} vs changed {:?}",
            c.moved_line,
            c.changed_line
        );
        // A focus as dark as the view would vanish at 15%. After the shift, moved stays the
        // quieter of the two.
        let shifted = kde(&format!("{base}DecorationFocus=40,35,32\n")).unwrap();
        let c = crate::ui::theme::custom_colors(true, theme(&shifted));
        assert!(
            dist(c.moved_line, c.text_background) < dist(c.changed_line, c.text_background),
            "moved {:?} vs changed {:?}",
            c.moved_line,
            c.changed_line
        );
        assert_ne!(c.moved_line, c.text_background);
    }

    /// The header group is the toolbar color, except when it is the opposite lightness of the
    /// window: the window's text is also the toolbar's text.
    #[test]
    fn a_header_the_window_text_cannot_read_is_not_the_toolbar() {
        let text = "\
[Colors:Window]
BackgroundNormal=239,240,241
ForegroundNormal=35,38,41
[Colors:Header]
BackgroundNormal=24,21,19
";
        let t = kde(text).unwrap();
        let c = crate::ui::theme::custom_colors(false, theme(&t));
        assert!(
            crate::ui::theme::contrast_ratio(c.ui.text, c.ui.bar_background) >= 4.5,
            "text on bar {:?}",
            c.ui.bar_background
        );
        // Not the dark complementary-like header.
        assert!(c.ui.bar_background.r() > 200, "{:?}", c.ui.bar_background);
        let kept = text.replace("BackgroundNormal=24,21,19", "BackgroundNormal=222,224,226");
        let kept = crate::ui::theme::custom_colors(false, theme(&kde(&kept).unwrap()));
        assert_eq!(
            (
                kept.ui.bar_background.r(),
                kept.ui.bar_background.g(),
                kept.ui.bar_background.b()
            ),
            (0xDE, 0xE0, 0xE2)
        );
    }

    /// A selection label that nearly matches the accent is lifted. Breeze's pale white is not.
    #[test]
    fn a_selection_label_that_vanishes_on_the_accent_is_lifted() {
        let text = "\
[Colors:Window]
BackgroundNormal=32,35,38
ForegroundNormal=252,252,252
[Colors:Selection]
BackgroundNormal=61,174,233
ForegroundNormal=70,180,230
";
        let t = kde(text).unwrap();
        let c = crate::ui::theme::custom_colors(true, theme(&t));
        assert!(
            crate::ui::theme::contrast_ratio(c.ui.accent_text, c.ui.accent) >= 3.0,
            "accent_text {:?} on {:?}",
            c.ui.accent_text,
            c.ui.accent
        );
    }

    /// A near-gray ink on a mid-gray view is shifted toward black, not washed toward white.
    #[test]
    fn a_line_tint_on_a_mid_gray_view_moves_toward_black() {
        let text = "\
[Colors:Window]
BackgroundNormal=128,128,128
ForegroundNormal=0,0,0
[Colors:View]
BackgroundNormal=128,128,128
ForegroundNormal=0,0,0
ForegroundPositive=140,140,140
";
        let t = kde(text).unwrap();
        let c = crate::ui::theme::custom_colors(true, theme(&t));
        assert!(
            c.added_line.r() < c.text_background.r(),
            "added {:?} should be darker than {:?}",
            c.added_line,
            c.text_background
        );
        assert_ne!(c.added_line, c.text_background);
    }

    /// Official Plasma scheme files from the Breeze and Oxygen repositories (see
    /// `tests/fixtures/kde`). Localized `Name[…]` keys are not the theme name; an inactive
    /// header is not the toolbar; Oxygen Dark's positive green still reads.
    #[test]
    fn official_kde_color_schemes_map_without_losing_their_colors() {
        let oxygen = include_str!("../../tests/fixtures/kde/OxygenDark.colors");
        let t = kde(oxygen).unwrap();
        assert_eq!(theme(&t).name, "Oxygen Dark");
        assert!(t.dark.is_some() && t.light.is_none());
        let c = crate::ui::theme::custom_colors(true, theme(&t));
        assert!(
            crate::ui::theme::contrast_ratio(c.ui.success, c.ui.background) >= 4.5,
            "success {:?} on {:?}",
            c.ui.success,
            c.ui.background
        );
        assert!(
            crate::ui::theme::contrast_ratio(c.text, c.added_line) >= 4.5,
            "text on added {:?}",
            c.added_line
        );
        assert!(c.added_line.g() > c.text_background.g());
        // Complementary is near-black; it is not the toolbar (there is no Header group).
        assert!(
            crate::ui::theme::contrast_ratio(c.ui.text, c.ui.bar_background) >= 4.5,
            "text on bar {:?}",
            c.ui.bar_background
        );

        let breeze = include_str!("../../tests/fixtures/kde/BreezeDark.colors");
        let t = kde(breeze).unwrap();
        assert_eq!(theme(&t).name, "Breeze Dark");
        let ui = |k: &str| theme(&t).ui[k].as_str();
        assert_eq!(ui("background"), "#202326");
        assert_eq!(ui("bar_background"), "#292C30");
        assert_eq!(ui("accent_text"), "#FCFCFC");
        let c = crate::ui::theme::custom_colors(true, theme(&t));
        assert!(crate::ui::theme::contrast_ratio(c.ui.success, c.ui.background) >= 4.5);
        assert!(crate::ui::theme::contrast_ratio(c.text, c.added_line) >= 4.5);
    }

    /// Every official scheme that feeds a shipped theme: name, appearance, and readable
    /// status and diff colors.
    #[test]
    fn every_shipped_kde_scheme_source_maps_with_readable_colors() {
        let cases: &[(&str, &str, bool)] = &[
            (
                "Breeze Light",
                include_str!("../../tests/fixtures/kde/BreezeLight.colors"),
                false,
            ),
            (
                "Breeze Dark",
                include_str!("../../tests/fixtures/kde/BreezeDark.colors"),
                true,
            ),
            (
                "Breeze Classic",
                include_str!("../../tests/fixtures/kde/BreezeClassic.colors"),
                false,
            ),
            (
                "Oxygen",
                include_str!("../../tests/fixtures/kde/Oxygen.colors"),
                false,
            ),
            (
                "Oxygen Cold",
                include_str!("../../tests/fixtures/kde/OxygenCold.colors"),
                false,
            ),
            (
                "Oxygen Dark",
                include_str!("../../tests/fixtures/kde/OxygenDark.colors"),
                true,
            ),
            (
                "Zion",
                include_str!("../../tests/fixtures/kde/Zion.colors"),
                false,
            ),
            (
                "Zion (Reversed)",
                include_str!("../../tests/fixtures/kde/ZionReversed.colors"),
                true,
            ),
        ];
        for (name, text, dark) in cases {
            let t = kde(text).unwrap_or_else(|| panic!("{name} should map"));
            assert_eq!(theme(&t).name, *name, "{name}");
            assert_eq!(t.dark.is_some(), *dark, "{name} appearance");
            assert_eq!(t.light.is_some(), !*dark, "{name} appearance");
            let c = crate::ui::theme::custom_colors(*dark, theme(&t));
            assert!(
                crate::ui::theme::contrast_ratio(c.ui.success, c.ui.background) >= 4.5,
                "{name} success {:?} on {:?}",
                c.ui.success,
                c.ui.background
            );
            assert!(
                crate::ui::theme::contrast_ratio(c.ui.danger, c.ui.background) >= 4.5,
                "{name} danger {:?} on {:?}",
                c.ui.danger,
                c.ui.background
            );
            assert!(
                crate::ui::theme::contrast_ratio(c.ui.text, c.ui.bar_background) >= 4.5,
                "{name} text on bar {:?}",
                c.ui.bar_background
            );
            for (label, line) in [
                ("added", c.added_line),
                ("removed", c.removed_line),
                ("changed", c.changed_line),
                ("conflict", c.conflict_line),
            ] {
                assert!(
                    crate::ui::theme::contrast_ratio(c.text, line) >= 4.5,
                    "{name} text on {label} {:?}",
                    line
                );
            }
        }
    }

    /// Light/dark Plasma scheme pairs that make each shipped KDE-derived theme file.
    fn kde_theme_pairs() -> &'static [(&'static str, &'static str, &'static str, &'static str)] {
        &[
            (
                "breeze.json",
                "Breeze",
                include_str!("../../tests/fixtures/kde/BreezeLight.colors"),
                include_str!("../../tests/fixtures/kde/BreezeDark.colors"),
            ),
            (
                "breeze-classic.json",
                "Breeze Classic",
                include_str!("../../tests/fixtures/kde/BreezeClassic.colors"),
                include_str!("../../tests/fixtures/kde/BreezeDark.colors"),
            ),
            (
                "oxygen.json",
                "Oxygen",
                include_str!("../../tests/fixtures/kde/Oxygen.colors"),
                include_str!("../../tests/fixtures/kde/OxygenDark.colors"),
            ),
            (
                "oxygen-cold.json",
                "Oxygen Cold",
                include_str!("../../tests/fixtures/kde/OxygenCold.colors"),
                include_str!("../../tests/fixtures/kde/OxygenDark.colors"),
            ),
            (
                "zion.json",
                "Zion",
                include_str!("../../tests/fixtures/kde/Zion.colors"),
                include_str!("../../tests/fixtures/kde/ZionReversed.colors"),
            ),
        ]
    }

    /// Rebuilds a shipped KDE theme from its official schemes, keeping any syntax colors.
    fn kde_theme_from_schemes(
        name: &str,
        light_src: &str,
        dark_src: &str,
        syntax_from: Option<&Imported>,
    ) -> Imported {
        use crate::ui::theme_file::export;
        let mut light = kde(light_src).and_then(|t| t.light).expect("light scheme");
        let mut dark = kde(dark_src).and_then(|t| t.dark).expect("dark scheme");
        // Scheme names (Breeze Light, …) are not the file's theme name.
        light.name.clear();
        dark.name.clear();
        if let Some(shipped) = syntax_from {
            if let (Some(sl), Some(sd)) = (&shipped.light, &shipped.dark) {
                light.syntax = sl.syntax.clone();
                dark.syntax = sd.syntax.clone();
            }
        }
        import(&export(name, &light, &dark)).unwrap()
    }

    /// The five KDE-derived themes in `assets/themes/` are the current importer applied to the
    /// official scheme pairs in `tests/fixtures/kde/` (Breeze keeps its Kate syntax colors).
    #[test]
    fn shipped_kde_themes_match_official_scheme_import() {
        use crate::ui::theme_file::read_file;

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes");
        for (file, name, light_src, dark_src) in kde_theme_pairs() {
            let path = dir.join(file);
            let shipped = read_file(&path).unwrap_or_else(|e| panic!("{file}: {e}"));
            let expected = kde_theme_from_schemes(name, light_src, dark_src, Some(&shipped));
            assert_eq!(
                expected.light.as_ref(),
                shipped.light.as_ref(),
                "{file} light drifted from kde() of its scheme"
            );
            assert_eq!(
                expected.dark.as_ref(),
                shipped.dark.as_ref(),
                "{file} dark drifted from kde() of its scheme"
            );
        }
    }

    /// Writes the five KDE theme files from the fixtures. Run with
    /// `OXIDEMERGE_WRITE_KDE_THEMES=1 cargo test write_shipped_kde_themes_from_fixtures -- --ignored`.
    #[test]
    #[ignore]
    fn write_shipped_kde_themes_from_fixtures() {
        use crate::ui::theme_file::{export, read_file};

        if std::env::var_os("OXIDEMERGE_WRITE_KDE_THEMES").is_none() {
            return;
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes");
        for (file, name, light_src, dark_src) in kde_theme_pairs() {
            let path = dir.join(file);
            let syntax = read_file(&path).ok();
            let rebuilt = kde_theme_from_schemes(name, light_src, dark_src, syntax.as_ref());
            let text = export(
                name,
                rebuilt.light.as_ref().unwrap(),
                rebuilt.dark.as_ref().unwrap(),
            );
            std::fs::write(&path, text).unwrap();
            eprintln!("wrote {}", path.display());
        }
    }
}
