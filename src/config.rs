//! Persistent user options.

use crate::core::diff::DiffOptions;
use crate::core::folder::FolderOptions;
use crate::core::patch::PatchStyle;
use crate::core::unpacker::Unpacker;
use crate::core::web::WebMode;
use crate::ui::theme_file::CustomTheme;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The columns of a folder compare's list besides the name, which is always shown, and the
/// folder, which the flat list shows and the tree does not need.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct FolderColumns {
    /// How the item compares.
    pub result: bool,
    /// Bounded content change magnitude for folder rows.
    #[serde(default)]
    pub changes: bool,
    /// Show the number of difference blocks beside the magnitude.
    #[serde(default = "default_true")]
    pub change_counts: bool,
    /// Draw added/modified/removed segments where available.
    #[serde(default)]
    pub stacked_changes: bool,
    /// Show each folder's aggregate change of its files.
    #[serde(default = "default_true")]
    pub directory_changes: bool,
    /// Display-only magnitude filter; does not affect the scan.
    #[serde(default)]
    pub change_filter: ChangeFilter,
    /// When to perform additional folder statistics work.
    #[serde(default)]
    pub statistics_policy: StatisticsPolicy,
    /// The newest modification time of the sides, and which side is newer.
    pub modified: bool,
    /// The modification time of each side, a column each.
    pub side_modified: bool,
    /// The size of each side, a column each.
    pub sizes: bool,
    /// The file name's extension.
    pub ext: bool,
    /// Sizes written short (1.2 KB), the exact number of bytes shown on hover.
    pub compact_sizes: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatisticsPolicy {
    #[default]
    Visible,
    All,
    Manual,
}

impl StatisticsPolicy {
    pub const ALL: [Self; 3] = [Self::Visible, Self::All, Self::Manual];
    pub fn key(self) -> &'static str {
        match self {
            Self::Visible => "folder.stats_policy_visible",
            Self::All => "folder.stats_policy_all",
            Self::Manual => "folder.stats_policy_manual",
        }
    }
    pub fn tip_key(self) -> &'static str {
        match self {
            Self::Visible => "folder.stats_policy_visible_tip",
            Self::All => "folder.stats_policy_all_tip",
            Self::Manual => "folder.stats_policy_manual_tip",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeFilter {
    #[default]
    All,
    Nonzero,
    Ten,
    Fifty,
    Unknown,
    Range {
        min: u8,
        max: u8,
    },
}

impl ChangeFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Nonzero,
        Self::Ten,
        Self::Fifty,
        Self::Unknown,
    ];
    pub fn label(self) -> String {
        match self {
            Self::All => crate::i18n::tr("folder.stats_filter_all").into(),
            Self::Nonzero => ">0%".into(),
            Self::Ten => "≥10%".into(),
            Self::Fifty => "≥50%".into(),
            Self::Unknown => crate::i18n::tr("folder.stats_filter_unknown").into(),
            Self::Range { min, max } => {
                let (min, max) = (min.min(max).min(100), max.max(min).min(100));
                format!("{min}–{max}%")
            }
        }
    }
    pub fn numeric(self) -> bool {
        !matches!(self, Self::All | Self::Unknown)
    }
    pub fn matches(self, metric: Option<crate::core::folder_statistics::ChangeStats>) -> bool {
        match self {
            Self::All => true,
            Self::Unknown => metric.is_none(),
            Self::Nonzero => metric.is_some_and(|m| m.changed > 0),
            Self::Ten => metric
                .is_some_and(|m| m.total > 0 && u128::from(m.changed) * 10 >= u128::from(m.total)),
            Self::Fifty => metric
                .is_some_and(|m| m.total > 0 && u128::from(m.changed) * 2 >= u128::from(m.total)),
            Self::Range { min, max } => metric.is_some_and(|m| {
                // A hand-edited, inverted range still means the values between its bounds.
                let (min, max) = (min.min(max), max.max(min));
                let min = u128::from(min.min(100));
                let max = u128::from(max.min(100));
                let total = u128::from(m.total.max(1));
                let changed = u128::from(m.changed) * 100;
                min * total <= changed && changed <= max * total
            }),
        }
    }
}

fn default_true() -> bool {
    true
}

impl Default for FolderColumns {
    fn default() -> Self {
        Self {
            result: true,
            changes: true,
            change_counts: true,
            stacked_changes: false,
            directory_changes: true,
            change_filter: ChangeFilter::All,
            statistics_policy: StatisticsPolicy::Visible,
            modified: false,
            side_modified: false,
            sizes: true,
            ext: true,
            compact_sizes: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    pub fn key(self) -> &'static str {
        match self {
            ThemeMode::System => "theme.system",
            ThemeMode::Light => "theme.light",
            ThemeMode::Dark => "theme.dark",
        }
    }
}

/// Visual row spacing; comparison and merge rules are independent of this preference.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum TextLayout {
    #[default]
    Compact,
    Aligned,
}

impl TextLayout {
    pub const ALL: [Self; 2] = [Self::Compact, Self::Aligned];
    pub fn key(self) -> &'static str {
        match self {
            Self::Compact => "view.layout_compact",
            Self::Aligned => "view.layout_aligned",
        }
    }
}

/// Where the open comparisons are listed. Missing or unknown values load as horizontal.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum TabLayoutMode {
    #[default]
    Horizontal,
    Vertical,
}

impl TabLayoutMode {
    pub const ALL: [Self; 2] = [Self::Horizontal, Self::Vertical];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Horizontal => "tab.layout_horizontal",
            Self::Vertical => "tab.layout_vertical",
        }
    }

    pub fn description_key(self) -> &'static str {
        match self {
            Self::Horizontal => "tab.layout_horizontal_desc",
            Self::Vertical => "tab.layout_vertical_desc",
        }
    }
}

/// What the image compare draws behind transparent pixels. Unknown values load as the
/// checkerboard.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImageBackground {
    #[default]
    Checker,
    Light,
    Dark,
}

/// The image compare's view settings, kept from one compare to the next. Missing or unreadable
/// entries load as their defaults without touching the other settings.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct ImageViewPrefs {
    /// The side-by-side panes pan together.
    pub link_panes: bool,
    /// Crosshairs at the pixel under the pointer and a card with its colors.
    pub inspector: bool,
    /// The list of difference regions below the images.
    pub regions: bool,
    /// Thumbnails of each region in that list.
    pub thumbnails: bool,
    pub background: ImageBackground,
}

impl Default for ImageViewPrefs {
    fn default() -> Self {
        ImageViewPrefs {
            link_panes: true,
            inspector: true,
            regions: true,
            thumbnails: false,
            background: ImageBackground::Checker,
        }
    }
}

/// Saved width of the vertical tab list, in logical pixels.
pub const VERTICAL_TAB_DEFAULT: f32 = 240.0;
pub const VERTICAL_TAB_MIN: f32 = 180.0;
pub const VERTICAL_TAB_MAX: f32 = 360.0;
/// Width of the collapsed tab rail, in logical pixels.
pub const VERTICAL_TAB_RAIL: f32 = 42.0;

/// Width of the band between the panes of a text compare, where the connectors and copy
/// arrows are, between two files; a three-way merge draws its two bands narrower.
pub const CONNECTOR_DEFAULT: f32 = 56.0;
/// Room for the two copy arrows side by side.
pub const CONNECTOR_MIN: f32 = 48.0;
pub const CONNECTOR_MAX: f32 = 120.0;
/// Width of one side's lane in the difference map of a text compare.
pub const MAP_LANE_DEFAULT: f32 = 8.0;
pub const MAP_LANE_MIN: f32 = 4.0;
pub const MAP_LANE_MAX: f32 = 24.0;
/// Space added under each line of a text compare, in logical pixels.
pub const LINE_SPACING_MAX: f32 = 12.0;

fn default_vertical_tab_width() -> f32 {
    VERTICAL_TAB_DEFAULT
}

/// A finite width inside the sidebar's preferred range. Anything else becomes
/// the nearest bound, or the default when the value is not a number.
pub fn clamp_vertical_tab_width(width: f32) -> f32 {
    if !width.is_finite() {
        return VERTICAL_TAB_DEFAULT;
    }
    width.clamp(VERTICAL_TAB_MIN, VERTICAL_TAB_MAX)
}

/// A font chosen in Options: a family and a size in points, each following the desktop when
/// unset.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct FontChoice {
    /// Font family ("" = the desktop's).
    pub family: String,
    /// Size in typographic points (0 = the desktop's).
    pub size: f32,
}

impl FontChoice {
    /// Smallest and largest sizes of the code font, in points.
    pub const SIZES: std::ops::RangeInclusive<f32> = 6.0..=40.0;
    /// Smallest and largest sizes of the interface font, in points: up to 24 egui points (24 pt on
    /// macOS, 18 pt elsewhere), for which the inside of the smallest window, grown to fit (see
    /// [`crate::ui::theme::min_window`]), is no bigger than a 1280 × 720 screen. On smaller
    /// screens it stops short of the screen, and dialogs scroll.
    pub const UI_SIZES: std::ops::RangeInclusive<f32> = 6.0..=if cfg!(target_os = "macos") {
        24.0
    } else {
        18.0
    };

    /// Makes the font `step` points bigger or smaller than the size in use, within `range`.
    pub fn step(
        &mut self,
        system: &crate::ui::system_fonts::SystemFont,
        step: f32,
        range: &std::ops::RangeInclusive<f32>,
    ) {
        let size = self.size_in(system, range) + step;
        self.size = size.clamp(*range.start(), *range.end());
    }

    /// The family to use: the chosen one, or `system`'s.
    pub fn family_or<'a>(&'a self, system: &'a crate::ui::system_fonts::SystemFont) -> &'a str {
        if self.family.is_empty() {
            &system.family
        } else {
            &self.family
        }
    }

    /// The size to use in points: the chosen one, or `system`'s.
    pub fn size_or(&self, system: &crate::ui::system_fonts::SystemFont) -> f32 {
        if self.size > 0.0 {
            self.size
        } else {
            system.size
        }
    }

    /// The sizes the scale slider of Options stops at, against the desktop's size.
    pub const SCALES: [f32; 6] = [0.8, 0.9, 1.0, 1.1, 1.2, 1.5];

    /// Smallest scale offered for the code font (same floor as the interface).
    pub const CODE_MIN_SCALE: f32 = 0.9;
    /// Smallest scale offered for the interface font: below it captions are hard to read.
    pub const UI_MIN_SCALE: f32 = 0.9;

    /// The size of the scale stop `stop` in points: the desktop's size times its scale, to a
    /// tenth of a point and within `range`.
    pub fn scale_size(
        system: &crate::ui::system_fonts::SystemFont,
        stop: usize,
        range: &std::ops::RangeInclusive<f32>,
    ) -> f32 {
        let scale = Self::SCALES[stop.min(Self::SCALES.len() - 1)];
        ((system.size * scale * 10.0).round() / 10.0).clamp(*range.start(), *range.end())
    }

    /// A scale for the slider label: whole numbers without a fraction, else one decimal, with
    /// `decimal` as the mark (`.` or `,`).
    pub fn format_scale(scale: f32, decimal: char) -> String {
        let raw = if (scale * 10.0).round() % 10.0 == 0.0 {
            format!("{scale:.0}")
        } else {
            format!("{scale:.1}")
        };
        let number = match decimal {
            ',' => raw.replace('.', ","),
            _ => raw,
        };
        format!("{number}\u{d7}")
    }

    /// The scale stops the slider shows, as indices into [`Self::SCALES`]: those at least
    /// `min_scale`, whose sizes differ once kept within `range`, as the 1.2× and 1.5× of a
    /// large desktop font can both be the largest size. Of stops of the same size, 1× is kept,
    /// or else the smallest scale.
    pub fn scale_stops(
        system: &crate::ui::system_fonts::SystemFont,
        range: &std::ops::RangeInclusive<f32>,
        min_scale: f32,
    ) -> Vec<usize> {
        let mut stops: Vec<usize> = Vec::new();
        for i in 0..Self::SCALES.len() {
            if Self::SCALES[i] + 0.001 < min_scale {
                continue;
            }
            let size = Self::scale_size(system, i, range);
            match stops.last_mut() {
                Some(last) if (Self::scale_size(system, *last, range) - size).abs() < 0.05 => {
                    if Self::SCALES[i] == 1.0 {
                        *last = i;
                    }
                }
                _ => stops.push(i),
            }
        }
        stops
    }

    /// The stop of [`Self::scale_stops`] the size in use is on, if any: 1× while it follows
    /// the desktop.
    pub fn scale_stop(
        &self,
        system: &crate::ui::system_fonts::SystemFont,
        range: &std::ops::RangeInclusive<f32>,
        min_scale: f32,
    ) -> Option<usize> {
        let stops = Self::scale_stops(system, range, min_scale);
        let one = stops.iter().position(|&i| Self::SCALES[i] == 1.0);
        if self.size <= 0.0 {
            return one;
        }
        let size = self.size_in(system, range);
        let on = |p: &usize| (Self::scale_size(system, stops[*p], range) - size).abs() < 0.05;
        one.filter(on).or_else(|| (0..stops.len()).find(on))
    }

    /// Where the size in use falls along [`Self::scale_stops`], in stops: 2.5 is halfway
    /// between the third and the fourth. A size past the first or last stop, such as one typed
    /// or kept from a scale no longer offered, is up to a stop beyond it (-0.5 is half the
    /// first step below the first stop), so that the slider doesn't show it on that stop.
    pub fn scale_at(
        &self,
        system: &crate::ui::system_fonts::SystemFont,
        range: &std::ops::RangeInclusive<f32>,
        min_scale: f32,
    ) -> f32 {
        if let Some(stop) = self.scale_stop(system, range, min_scale) {
            return stop as f32;
        }
        let stops = Self::scale_stops(system, range, min_scale);
        let size = self.size_in(system, range);
        let last = stops.len() - 1;
        let at = |p: usize| Self::scale_size(system, stops[p], range);
        // Past an end, in steps the size of the step beside it.
        let beyond = |from: f32, step: f32| {
            if step > 0.0 {
                ((size - from) / step).clamp(-1.0, 1.0)
            } else {
                0.0
            }
        };
        if size < at(0) {
            let step = if last > 0 { at(1) - at(0) } else { 0.0 };
            return beyond(at(0), step).min(0.0);
        }
        if size > at(last) {
            let step = if last > 0 {
                at(last) - at(last - 1)
            } else {
                0.0
            };
            return last as f32 + beyond(at(last), step).max(0.0);
        }
        (0..last)
            .find(|&p| size <= at(p + 1))
            .map_or(last as f32, |p| {
                let (a, b) = (at(p), at(p + 1));
                p as f32 + if b > a { (size - a) / (b - a) } else { 0.0 }
            })
    }

    /// Sets the size to the stop `stop` of [`Self::scale_stops`]; at 1× the font follows the
    /// desktop's size again.
    pub fn set_scale(
        &mut self,
        system: &crate::ui::system_fonts::SystemFont,
        stop: usize,
        range: &std::ops::RangeInclusive<f32>,
        min_scale: f32,
    ) {
        let stops = Self::scale_stops(system, range, min_scale);
        let i = stops[stop.min(stops.len() - 1)];
        self.size = if Self::SCALES[i] == 1.0 {
            0.0
        } else {
            Self::scale_size(system, i, range)
        };
    }

    /// Reads a size typed in points ("13", "12.5" or "12,5"): to a tenth of a point, or a
    /// quarter typed as one ("9.75", the size Windows shows its interface font at), within
    /// `range`, or `None` when it is no number.
    pub fn typed_size(text: &str, range: &std::ops::RangeInclusive<f32>) -> Option<f32> {
        let text = text.trim().trim_end_matches("pt").trim().replace(',', ".");
        let size: f32 = text.parse().ok().filter(|s: &f32| s.is_finite())?;
        let quarter = (size * 4.0).round() / 4.0;
        let size = if (size - quarter).abs() < 1e-3 {
            quarter
        } else {
            (size * 10.0).round() / 10.0
        };
        Some(size.clamp(*range.start(), *range.end()))
    }

    /// [`Self::size_or`] within `range`: the size used.
    pub fn size_in(
        &self,
        system: &crate::ui::system_fonts::SystemFont,
        range: &std::ops::RangeInclusive<f32>,
    ) -> f32 {
        self.size_or(system).clamp(*range.start(), *range.end())
    }
}

/// A tab of the previous session: what was compared, and how.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
pub struct SessionTab {
    /// The paths as text, to show; opened through [`SessionTab::paths`].
    pub paths: Vec<String>,
    /// Where a path is not valid Unicode, which text cannot hold: for each of `paths`, the path
    /// exactly as the system has it, `None` for one `paths` holds exactly. Empty when none is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raw: Vec<Option<String>>,
    /// "text", "binary", "image" or "web"; none for folder compares.
    pub kind: Option<String>,
    /// Compare rules file of the tab when it has its own ("" = none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<String>,
    /// The tab was pinned.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
}

impl SessionTab {
    pub fn new(paths: &[PathBuf], kind: Option<String>, rules: Option<String>) -> SessionTab {
        let raw: Vec<Option<String>> = paths
            .iter()
            .map(|p| p.to_str().is_none().then(|| encode_path(p)).flatten())
            .collect();
        SessionTab {
            paths: paths.iter().map(|p| p.display().to_string()).collect(),
            raw: if raw.iter().any(Option::is_some) {
                raw
            } else {
                Vec::new()
            },
            kind,
            rules,
            pinned: false,
        }
    }

    /// The paths compared, exact also where they are not valid Unicode. One written by another
    /// kind of system, which cannot name it, is taken as its text.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.paths
            .iter()
            .enumerate()
            .map(|(i, p)| {
                self.raw
                    .get(i)
                    .and_then(|r| r.as_deref())
                    .and_then(decode_path)
                    .unwrap_or_else(|| PathBuf::from(p))
            })
            .collect()
    }
}

/// `path` as text: its bytes in hex after `u:` on Unix, its UTF-16 units after `w:` on Windows.
fn encode_path(path: &std::path::Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bytes = path.as_os_str().as_bytes();
        Some(
            std::iter::once("u:".to_string())
                .chain(bytes.iter().map(|b| format!("{b:02x}")))
                .collect(),
        )
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let units = path.as_os_str().encode_wide();
        Some(
            std::iter::once("w:".to_string())
                .chain(units.map(|u| format!("{u:04x}")))
                .collect(),
        )
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// The path [`encode_path`] wrote as `text` on this kind of system; `None` for another kind.
fn decode_path(text: &str) -> Option<PathBuf> {
    let units = |hex: &str, width: usize| -> Option<Vec<u32>> {
        if !hex.len().is_multiple_of(width) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        (0..hex.len())
            .step_by(width)
            .map(|i| u32::from_str_radix(&hex[i..i + width], 16).ok())
            .collect()
    };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let bytes = units(text.strip_prefix("u:")?, 2)?;
        Some(PathBuf::from(std::ffi::OsString::from_vec(
            bytes.into_iter().map(|b| b as u8).collect(),
        )))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let wide = units(text.strip_prefix("w:")?, 4)?;
        Some(PathBuf::from(std::ffi::OsString::from_wide(
            &wide.into_iter().map(|u| u as u16).collect::<Vec<_>>(),
        )))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (text, units);
        None
    }
}

/// A named, saved set of tabs, for `File → Workspaces`: unlike [`Config::session`] (the one,
/// unnamed set the app reopens on its own at startup), a workspace is kept until the user
/// deletes it and is only reopened when asked to by name.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Workspace {
    pub name: String,
    pub tabs: Vec<SessionTab>,
    /// The panels beside the comparisons as they were, with their sizes.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub panels: BTreeMap<String, PanelLayout>,
}

/// Which panels are open beside the comparisons of one kind, and where.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct PanelLayout {
    pub outline: bool,
    pub inspector: bool,
    /// The Change inspector goes below the comparison rather than to its right.
    pub inspector_below: bool,
    /// The width of the Outline, the width of the inspector at the right and its height below,
    /// where a workspace keeps them; 0 where they have not been set.
    #[serde(skip_serializing_if = "unset")]
    pub sizes: [f32; 3],
}

fn unset(sizes: &[f32; 3]) -> bool {
    sizes.iter().all(|s| *s == 0.0)
}

impl Workspace {
    /// Whether `name` names this workspace: names are told apart regardless of case.
    pub fn is_named(&self, name: &str) -> bool {
        self.name.to_lowercase() == name.trim().to_lowercase()
    }
}

/// The workspaces to save, when this instance changed `base` (what it read) into `ours` while
/// another running OxideMerge may have saved `theirs` meanwhile: theirs stand, except for the
/// workspaces changed here, which are replaced, added or deleted as they were here. Names
/// match whatever their case, as [`Workspace::is_named`] does.
pub fn merge_workspaces(
    base: &[Workspace],
    ours: &[Workspace],
    theirs: &[Workspace],
) -> Vec<Workspace> {
    let find = |list: &[Workspace], name: &str| list.iter().find(|w| w.is_named(name)).cloned();
    let mut out = theirs.to_vec();
    let mut names: Vec<&str> = Vec::new();
    for w in base.iter().chain(ours) {
        if !names.iter().any(|&n| w.is_named(n)) {
            names.push(&w.name);
        }
    }
    for name in names {
        let ours = find(ours, name);
        if find(base, name) == ours {
            continue;
        }
        match (ours, out.iter().position(|w| w.is_named(name))) {
            (Some(w), Some(at)) => out[at] = w,
            (Some(w), None) => out.push(w),
            (None, Some(at)) => {
                out.remove(at);
            }
            (None, None) => {}
        }
    }
    out
}

/// The workspaces in the settings file now, as another running OxideMerge may have saved
/// them; `None` when the file can't be read, so nothing is merged from it. Unit tests share
/// one settings folder, so they never read it.
pub fn saved_workspaces() -> Option<Vec<Workspace>> {
    if cfg!(test) {
        return None;
    }
    let p = config_path()?;
    match std::fs::read(&p) {
        Ok(bytes) => std::str::from_utf8(&bytes)
            .ok()
            .and_then(Config::parse)
            .map(|c| c.workspaces),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Vec::new()),
        Err(_) => None,
    }
}

/// How many recent comparisons are kept, besides the pinned ones.
const RECENT_COMPARES: usize = 20;

/// Recent comparisons taken out of the list, and the names they had, to put back.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ClearedRecent {
    pub compares: Vec<Vec<String>>,
    pub names: Vec<RecentName>,
}

impl ClearedRecent {
    /// Adds those cleared `earlier` that are not among these.
    pub fn merge(&mut self, earlier: ClearedRecent) {
        for paths in earlier.compares {
            if !self.compares.contains(&paths) {
                self.compares.push(paths);
            }
        }
        for n in earlier.names {
            if !self.names.iter().any(|m| m.paths == n.paths) {
                self.names.push(n);
            }
        }
    }
}

/// A name given to a recent comparison.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct RecentName {
    pub paths: Vec<String>,
    pub name: String,
}

/// How to reach a server connected to before over SFTP or FTP, as the connection dialog's
/// fields hold it: everything but the secrets. The password, a key's passphrase and a proxy's
/// password are typed again each time, and are never written to the settings file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct RecentRemote {
    /// The URL scheme of the protocol: "sftp", "ftp", "ftpes" or "ftps".
    pub protocol: String,
    pub host: String,
    pub port: String,
    pub user: String,
    /// How to sign in: "password", "key" or "agent".
    pub sign_in: String,
    /// The private key file, when signing in with one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key_path: String,
    /// The proxy's URL, without its password.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub proxy: String,
    /// FTP in active mode.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub active: bool,
    /// FTPS: a client certificate, and its key when not in the same file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client_cert: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client_key: String,
}

impl RecentRemote {
    /// Whether `other` is the same user on the same server, reached the same way.
    pub fn same_server(&self, other: &RecentRemote) -> bool {
        self.protocol == other.protocol
            && self.host.eq_ignore_ascii_case(&other.host)
            && self.port == other.port
            && self.user == other.user
    }

    /// The server as a list shows it: `sftp://ann@example.com:2222`.
    pub fn label(&self) -> String {
        let user = if self.user.is_empty() {
            String::new()
        } else {
            format!("{}@", self.user)
        };
        format!("{}://{user}{}:{}", self.protocol, self.host, self.port)
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub struct PreviousTheme {
    pub light: CustomTheme,
    pub dark: CustomTheme,
    pub kde: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// How many different files *Open all in tabs* opens at once, unless the setting says otherwise.
pub const OPEN_DIFF_TABS_DEFAULT: usize = 30;

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    /// Language code ("" = follow the system language).
    pub language: String,
    pub theme: ThemeMode,
    /// Whether the dark palette is in use; follows `theme`, and the system when it is `System`.
    pub dark_mode: bool,
    /// Theme colors changed in the theme editor for the light appearance (none = built-in).
    #[serde(skip_serializing_if = "CustomTheme::is_default")]
    pub light_colors: CustomTheme,
    /// Theme colors changed in the theme editor for the dark appearance (none = built-in).
    #[serde(skip_serializing_if = "CustomTheme::is_default")]
    pub dark_colors: CustomTheme,
    /// Theme colors retained when the former accessibility option was migrated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_theme: Option<PreviousTheme>,
    #[serde(skip_serializing_if = "is_false")]
    pub migrated_accessible_kde: bool,
    /// Colors follow the KDE Plasma color scheme, and its light or dark appearance, instead.
    pub kde_colors: bool,
    /// Font of menus, dialogs, lists and toolbars.
    pub ui_font: FontChoice,
    /// Font of the text, diff and binary views.
    pub code_font: FontChoice,
    pub tab_size: usize,
    pub diff: DiffOptions,
    /// Compare rules file used by default ("" = none); `diff` holds its rules.
    pub rules: String,
    /// Whether the rules of the options of earlier versions were moved to rules files.
    pub rules_migrated: bool,
    /// Whether HTML reports open in the browser once saved.
    pub open_reports: bool,
    /// Whether PDF reports use US Letter pages rather than A4.
    pub pdf_letter: bool,
    /// Whether folder reports name the compared folders by their sides, not their paths.
    pub report_hide_paths: bool,
    /// How much of the differences HTML reports show.
    pub report_detail: crate::core::report::ReportDetail,
    /// Whether saving a file opened from a server writes it over in place, rather than
    /// replacing it through a staged copy (see [`crate::core::remote_stage`]).
    pub remote_in_place: bool,
    pub folder: FolderOptions,
    pub filter: String,
    pub recent_paths: Vec<String>,
    /// Recent comparisons, newest first: the 2 or 3 paths or URLs of each.
    pub recent_compares: Vec<Vec<String>>,
    /// The recent comparisons pinned to the top of the start page. They stay among
    /// `recent_compares` however many newer ones there are, and when the rest are cleared.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pinned_compares: Vec<Vec<String>>,
    /// Names given to recent comparisons, shown in place of their files' names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_names: Vec<RecentName>,
    /// The servers connected to over SFTP or FTP, newest first, to fill in the connection
    /// dialog with. Never a password, a passphrase or a proxy's password.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_remotes: Vec<RecentRemote>,
    pub recent_filters: Vec<String>,
    pub syntax_highlight: bool,
    /// Files larger than this many MiB (or 3,125 lines a MiB) are shown without syntax
    /// highlighting, which says so in the status bar.
    pub highlight_limit_mb: u32,
    /// When two files are compared in parts instead of being held in memory.
    pub large_files: crate::core::large_file::Mode,
    pub show_location_pane: bool,
    pub high_contrast: bool,
    /// No animated scrolling or pulsing indicators.
    pub reduce_motion: bool,
    /// Tighter spacing and shorter rows.
    pub compact_density: bool,
    pub text_layout: TextLayout,
    /// Horizontal strip or vertical list. Absent and invalid values stay horizontal.
    pub tab_layout: TabLayoutMode,
    /// Preferred width of the vertical list. A narrow window may draw it narrower
    /// without changing this value.
    #[serde(default = "default_vertical_tab_width")]
    pub vertical_tab_width: f32,
    /// The user collapsed the vertical list to its rail.
    pub vertical_tabs_collapsed: bool,
    /// Width of the band with the connectors between two panes of a text compare.
    pub connector_width: f32,
    /// Width of each side's lane in the difference map of a text compare.
    pub map_lane_width: f32,
    /// Space added under each line of a text compare.
    pub line_spacing: f32,
    pub show_line_numbers: bool,
    pub show_whitespace: bool,
    pub show_identical: bool,
    pub show_different: bool,
    pub show_unique: [bool; 3],
    pub tree_mode: bool,
    pub use_recycle_bin: bool,
    pub confirm_operations: bool,
    pub patch_style: PatchStyle,
    pub patch_context: usize,
    pub image_threshold: u8,
    /// Pixels on a side of the blocks differing pixels are grouped in to make regions; 0
    /// ([`crate::core::image_cmp::AUTO_BLOCK`]) picks a size for each comparison.
    pub image_block: u32,
    /// Image compares line up the rows of two images of one width before comparing their
    /// pixels, as a text compare lines up lines: content that only moved up or down is not
    /// a difference. Off, pixels are compared where they are.
    pub image_align_rows: bool,
    pub image_view: ImageViewPrefs,
    pub binary_bytes_per_line: usize,
    /// Binary compares look for blocks of bytes that moved to another offset.
    pub binary_moved_blocks: bool,
    pub unpackers: Vec<Unpacker>,
    pub web_mode: WebMode,
    pub restore_session: bool,
    /// Whether open comparisons and unsaved edits are kept in a recovery snapshot while the
    /// program runs, to offer them again after it ends without closing normally (see
    /// [`crate::core::recovery`]).
    pub recovery: bool,
    /// How many abandoned session snapshots to keep on disk (1–50; default
    /// [`crate::core::recovery::KEEP`]).
    pub recovery_keep: usize,
    /// Text compares fold long runs of unchanged lines.
    pub collapse_unchanged: bool,
    /// Text compares wrap long lines instead of scrolling sideways.
    pub word_wrap: bool,
    /// Saving over a file keeps its previous contents as `<name>.bak`.
    pub backup_on_save: bool,
    /// Whether the result of a three-way merge opened in the window is saved over its base file,
    /// as before 0.9.13, rather than to a file of its own that the first save asks for.
    pub merge_over_base: bool,
    /// Text compares show the current line of every side one above the other.
    pub show_line_detail: bool,
    /// Text compares mark lines edited or copied since the files were opened.
    pub show_edit_markers: bool,
    /// Text compares put a sign beside the number of a changed line (`~`, `+`, `−`, `↕`, `!`),
    /// which tells the kind of change without its color. High contrast shows them as well.
    pub show_change_signs: bool,
    /// Folder compares show the selected file's differences below the list.
    pub folder_file_pane: bool,
    /// The Outline and the Change inspector, by the kind of comparison they are beside.
    pub panels: BTreeMap<String, PanelLayout>,
    /// How many different files *Open all in tabs* opens at once. 0 opens every listed file.
    /// The default is [`OPEN_DIFF_TABS_DEFAULT`].
    pub open_diff_tabs_limit: usize,
    /// The columns a folder compare's list shows besides the name, and how sizes are written.
    pub folder_columns: FolderColumns,
    pub session: Vec<SessionTab>,
    pub session_active: usize,
    /// Named, saved sets of tabs the user can reopen any time (see [`Workspace`]), not only
    /// the single unnamed [`Config::session`] that is restored on its own at startup.
    pub workspaces: Vec<Workspace>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            language: String::new(),
            theme: ThemeMode::System,
            dark_mode: false,
            light_colors: CustomTheme::default(),
            dark_colors: CustomTheme::default(),
            previous_theme: None,
            migrated_accessible_kde: false,
            kde_colors: false,
            ui_font: FontChoice::default(),
            code_font: FontChoice::default(),
            tab_size: 4,
            diff: DiffOptions::default(),
            rules: String::new(),
            rules_migrated: false,
            open_reports: true,
            pdf_letter: false,
            remote_in_place: false,
            report_hide_paths: false,
            report_detail: Default::default(),
            folder: FolderOptions::default(),
            filter: "*.*".into(),
            recent_paths: Vec::new(),
            recent_compares: Vec::new(),
            pinned_compares: Vec::new(),
            recent_names: Vec::new(),
            recent_remotes: Vec::new(),
            recent_filters: vec![
                "*.*".into(),
                "*.c;*.cpp;*.h".into(),
                "*.rs;*.toml".into(),
                "!.git\\;!target\\".into(),
            ],
            syntax_highlight: true,
            highlight_limit_mb: crate::ui::syntax::DEFAULT_LIMIT_MB,
            large_files: crate::core::large_file::Mode::Auto,
            show_location_pane: true,
            high_contrast: false,
            reduce_motion: false,
            compact_density: false,
            text_layout: TextLayout::default(),
            tab_layout: TabLayoutMode::Horizontal,
            vertical_tab_width: VERTICAL_TAB_DEFAULT,
            connector_width: CONNECTOR_DEFAULT,
            map_lane_width: MAP_LANE_DEFAULT,
            line_spacing: 0.0,
            vertical_tabs_collapsed: false,
            show_line_numbers: true,
            show_whitespace: false,
            show_identical: true,
            show_different: true,
            show_unique: [true; 3],
            tree_mode: true,
            use_recycle_bin: true,
            confirm_operations: true,
            patch_style: PatchStyle::Unified,
            patch_context: 3,
            image_threshold: 0,
            image_block: crate::core::image_cmp::AUTO_BLOCK,
            image_align_rows: false,
            image_view: ImageViewPrefs::default(),
            binary_bytes_per_line: 16,
            binary_moved_blocks: true,
            unpackers: vec![Unpacker {
                enabled: false,
                pattern: "*.docx;*.odt;*.rtf".into(),
                command: "pandoc -t plain ${file}".into(),
            }],
            web_mode: WebMode::Markdown,
            restore_session: true,
            recovery: false,
            recovery_keep: crate::core::recovery::KEEP,
            collapse_unchanged: false,
            word_wrap: false,
            backup_on_save: false,
            merge_over_base: false,
            show_line_detail: false,
            show_edit_markers: true,
            show_change_signs: false,
            folder_file_pane: false,
            panels: BTreeMap::new(),
            open_diff_tabs_limit: OPEN_DIFF_TABS_DEFAULT,
            folder_columns: FolderColumns::default(),
            session: Vec::new(),
            session_active: 0,
            workspaces: Vec::new(),
        }
    }
}

/// The settings folder: `OXIDEMERGE_CONFIG_DIR` when set (for scripts and tests that must not
/// see the user's settings), else the platform's. Unit tests use a folder of their own.
pub fn config_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join("oxidemerge-test-config"));
    }
    if let Some(d) = std::env::var_os("OXIDEMERGE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    dirs::config_dir().map(|d| d.join("OxideMerge"))
}

pub fn config_dir_overridden() -> bool {
    cfg!(test) || std::env::var_os("OXIDEMERGE_CONFIG_DIR").is_some_and(|d| !d.is_empty())
}

/// A `oxidemerge.json` next to the executable enables portable mode.
pub fn config_path() -> Option<PathBuf> {
    if config_dir_overridden() {
        return config_dir().map(|d| d.join("config.json"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("oxidemerge.json");
            if p.exists() {
                return Some(p);
            }
        }
    }
    config_dir().map(|d| d.join("config.json"))
}

/// A settings file that could not be read: `Ok` with the copy of it kept, or `Err` with the
/// file itself when no copy could be made, which saving then leaves alone.
pub type Unreadable = Result<PathBuf, PathBuf>;

static UNREADABLE: std::sync::OnceLock<Unreadable> = std::sync::OnceLock::new();

/// The settings file [`Config::load`] could not read, if any.
pub fn unreadable() -> Option<&'static Unreadable> {
    UNREADABLE.get()
}

/// Drop or rewrite tab-layout values that would make the whole settings file unreadable.
/// Drops the image view settings that would not load, so they take their defaults and the
/// rest of the settings are kept.
fn sanitize_image_view(value: &mut serde_json::Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    let Some(view) = obj.get_mut("image_view") else {
        return;
    };
    let Some(view) = view.as_object_mut() else {
        obj.remove("image_view");
        return;
    };
    view.retain(|key, v| match key.as_str() {
        "background" => matches!(v.as_str(), Some("checker" | "light" | "dark")),
        _ => v.is_boolean(),
    });
}

fn sanitize_tab_layout(value: &mut serde_json::Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    match obj.get("tab_layout").map(|v| v.as_str().map(str::to_owned)) {
        Some(None) => {
            obj.remove("tab_layout");
        }
        Some(Some(text)) => {
            let text = match text.to_ascii_lowercase().as_str() {
                "vertical" => "vertical",
                _ => "horizontal",
            };
            obj.insert("tab_layout".into(), serde_json::Value::from(text));
        }
        None => {}
    }
    for key in [
        "vertical_tab_width",
        "connector_width",
        "map_lane_width",
        "line_spacing",
    ] {
        if obj
            .get(key)
            .is_some_and(|w| !w.as_f64().is_some_and(|n| n.is_finite()))
        {
            obj.remove(key);
        }
    }
    if obj
        .get("vertical_tabs_collapsed")
        .is_some_and(|v| !v.is_boolean())
    {
        obj.remove("vertical_tabs_collapsed");
    }
}

impl Config {
    /// Whether text compares show the signs of changed lines: when asked for, and always with
    /// high contrast, where the kind of change must not rest on color alone.
    pub fn change_signs(&self) -> bool {
        self.show_change_signs || self.high_contrast
    }

    /// Puts the text compare's sizes back inside their ranges.
    pub fn clamp_text_sizes(&mut self) {
        self.connector_width = self.connector_width.clamp(CONNECTOR_MIN, CONNECTOR_MAX);
        self.map_lane_width = self.map_lane_width.clamp(MAP_LANE_MIN, MAP_LANE_MAX);
        self.line_spacing = self.line_spacing.clamp(0.0, LINE_SPACING_MAX);
    }

    /// Width of each band between the panes of a text compare of `panes` files.
    pub fn connector_band(&self, panes: usize) -> f32 {
        let w = self.connector_width.clamp(CONNECTOR_MIN, CONNECTOR_MAX);
        if panes == 2 {
            w
        } else {
            // As before: 44 by default, and never so narrow the arrows overlap.
            (w * 44.0 / CONNECTOR_DEFAULT).round().max(44.0)
        }
    }

    /// Width of each side's lane of the location pane, when it is shown.
    pub fn location_lane(&self) -> Option<f32> {
        self.show_location_pane
            .then(|| self.map_lane_width.clamp(MAP_LANE_MIN, MAP_LANE_MAX))
    }

    /// Width of the difference map of a compare of `panes` files, when it is shown.
    pub fn map_width(&self, panes: usize) -> f32 {
        14.0 + self.map_lane_width.clamp(MAP_LANE_MIN, MAP_LANE_MAX) * panes as f32
    }

    /// The code font size in egui points: the chosen one, or the desktop's.
    pub fn code_px(&self) -> f32 {
        crate::ui::system_fonts::pt_to_px(
            self.code_font
                .size_in(crate::ui::system_fonts::code(), &FontChoice::SIZES),
        )
    }

    /// The interface font size in egui points: the chosen one, or the desktop's.
    pub fn ui_px(&self) -> f32 {
        crate::ui::system_fonts::pt_to_px(
            self.ui_font
                .size_in(crate::ui::system_fonts::ui(), &FontChoice::UI_SIZES),
        )
    }

    /// The font families chosen in Options, each "" to follow the desktop.
    pub fn chosen_families(&self) -> crate::ui::fonts::Families {
        crate::ui::fonts::Families {
            ui: self.ui_font.family.clone(),
            code: self.code_font.family.clone(),
            code_is_desktops: self.code_font.family.is_empty(),
        }
    }

    /// The font families to install: the chosen ones, or the desktop's.
    pub fn font_families(&self) -> crate::ui::fonts::Families {
        use crate::ui::system_fonts as sys;
        crate::ui::fonts::Families {
            ui: self.ui_font.family_or(sys::ui()).to_string(),
            code: self.code_font.family_or(sys::code()).to_string(),
            code_is_desktops: self.code_font.family.is_empty(),
        }
    }

    /// Comparison settings with the trusted local converter configuration attached.
    pub fn comparison_options(&self) -> crate::core::diff::DiffOptions {
        let mut options = self.diff.clone();
        options.unpackers = self.unpackers.clone();
        options
    }

    pub fn load() -> Config {
        let Some(p) = config_path() else {
            return Config::default();
        };
        let (cfg, unreadable) = Config::load_from(&p);
        if let Some(u) = unreadable {
            let _ = UNREADABLE.set(u);
        }
        cfg
    }

    /// The settings in `p`. Ones that are there but can't be read are copied to
    /// `<name>.bad` first, as saving the defaults would replace them. An empty file, as made
    /// for portable use, holds the defaults.
    fn load_from(p: &std::path::Path) -> (Config, Option<Unreadable>) {
        let bytes = match std::fs::read(p) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Config::default(), None),
            Err(_) => return (Config::default(), Some(Err(p.to_path_buf()))),
        };
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return (Config::default(), None);
        }
        if let Some(cfg) = std::str::from_utf8(&bytes).ok().and_then(Config::parse) {
            return (cfg, None);
        }
        let mut kept = p.as_os_str().to_owned();
        kept.push(".bad");
        let kept = PathBuf::from(kept);
        let copied = crate::core::fsutil::write_atomic_with(&kept, &bytes, false);
        let unreadable = match copied {
            Ok(()) => Ok(kept),
            Err(_) => Err(p.to_path_buf()),
        };
        (Config::default(), Some(unreadable))
    }

    pub(crate) fn parse(s: &str) -> Option<Config> {
        let mut value: serde_json::Value = serde_json::from_str(s).ok()?;
        // Settings from when web pages could be compared as screenshots: those modes are gone,
        // so open the pages formatted instead of dropping all the settings as unreadable.
        if let Some(mode) = value.get_mut("web_mode") {
            if matches!(mode.as_str(), Some("Screenshot" | "FullScreenshot")) {
                *mode = serde_json::Value::from("Markdown");
            }
        }
        sanitize_tab_layout(&mut value);
        sanitize_image_view(&mut value);
        let has_theme = value.get("theme").is_some();
        let old_color_blind =
            value.get("color_blind_colors").and_then(|v| v.as_bool()) == Some(true);
        // Settings from before the interface and code fonts: a code size other than the
        // default, in egui points, becomes the code font's size.
        let old_font_size = value
            .get("font_size")
            .and_then(serde_json::Value::as_f64)
            .filter(|_| value.get("code_font").is_none())
            .map(|px| px as f32)
            .filter(|px| *px > 0.0 && (*px - crate::ui::system_fonts::CLASSIC_PX).abs() > 0.01);
        let mut cfg: Config = serde_json::from_value(value).ok()?;
        cfg.vertical_tab_width = clamp_vertical_tab_width(cfg.vertical_tab_width);
        cfg.clamp_text_sizes();
        if old_color_blind {
            if let Ok(preset) = crate::ui::theme_file::import(include_str!(
                "../assets/themes/colorblind-blue-orange.json"
            )) {
                cfg.previous_theme = Some(PreviousTheme {
                    light: cfg.light_colors.clone(),
                    dark: cfg.dark_colors.clone(),
                    kde: cfg.kde_colors,
                });
                cfg.migrated_accessible_kde = cfg.kde_colors;
                for (current, accessible) in [
                    (&mut cfg.light_colors, preset.light),
                    (&mut cfg.dark_colors, preset.dark),
                ] {
                    if let Some(accessible) = accessible {
                        if current.name.is_empty() {
                            current.name = accessible.name.clone();
                        }
                        current.diff.extend(accessible.diff);
                        for key in ["success", "danger"] {
                            if let Some(color) = accessible.ui.get(key) {
                                current.ui.insert(key.to_owned(), color.clone());
                            }
                        }
                    }
                }
            }
        }
        // Settings from before the theme choice existed: keep an explicit dark mode.
        if !has_theme && cfg.dark_mode {
            cfg.theme = ThemeMode::Dark;
        }
        if let Some(px) = old_font_size {
            let pt = crate::ui::system_fonts::px_to_pt(px);
            cfg.code_font.size = (pt * 10.0).round() / 10.0;
        }
        // A size out of range, written by hand, is kept as the nearest one any platform allows;
        // the interface's, smaller on some platforms than others, is kept as read for those
        // that allow it, and used as the nearest one allowed here (see `FontChoice::size_in`).
        for font in [&mut cfg.ui_font, &mut cfg.code_font] {
            if font.size > 0.0 {
                font.size = font
                    .size
                    .clamp(*FontChoice::SIZES.start(), *FontChoice::SIZES.end());
            } else {
                font.size = 0.0;
            }
        }
        Some(cfg)
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let Some(p) = config_path() else {
            anyhow::bail!("{}", crate::i18n::tr("msg.no_config"));
        };
        if let Some(Err(left)) = unreadable() {
            anyhow::bail!("{}", unreadable_message(left, None));
        }
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| anyhow::anyhow!("{}: {e}", d.display()))?;
        }
        let s = serde_json::to_string_pretty(self)?;
        // One save at a time: on Windows, a file replaced while another save replaces it too
        // can be refused ("Access is denied"), as unit tests running side by side found.
        static SAVING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _saving = SAVING.lock().unwrap_or_else(|e| e.into_inner());
        let save = || crate::core::fsutil::write_atomic_with(&p, s.as_bytes(), false);
        // Another program that was started for the first time as well can have made the file
        // meanwhile, which only a file that was there before is replaced for.
        let made_meanwhile = |e: &anyhow::Error| {
            e.chain().any(|e| {
                let e = e.downcast_ref::<std::io::Error>();
                e.is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
            })
        };
        save().or_else(|e| if made_meanwhile(&e) { save() } else { Err(e) })
    }

    pub fn add_recent_path(&mut self, p: &str) {
        if p.trim().is_empty() {
            return;
        }
        self.recent_paths.retain(|x| x != p);
        self.recent_paths.insert(0, p.to_string());
        self.recent_paths.truncate(20);
    }

    pub fn add_recent_compare(&mut self, paths: &[String]) {
        if paths.len() < 2 || paths.iter().any(|p| p.trim().is_empty()) {
            return;
        }
        self.recent_compares.retain(|x| x != paths);
        self.recent_compares.insert(0, paths.to_vec());
        self.trim_recent_compares();
    }

    /// Puts back recent comparisons that were cleared, after any made since, with their names.
    pub fn restore_recent_compares(&mut self, cleared: ClearedRecent) {
        for paths in cleared.compares {
            if !self.recent_compares.contains(&paths) {
                self.recent_compares.push(paths);
            }
        }
        for n in cleared.names {
            if self.recent_name(&n.paths).is_none() {
                self.recent_names.push(n);
            }
        }
        self.trim_recent_compares();
    }

    /// Keeps the 20 newest recent comparisons, and every pinned one besides, with the names
    /// of those kept.
    fn trim_recent_compares(&mut self) {
        let mut unpinned = 0;
        let pinned = &self.pinned_compares;
        self.recent_compares.retain(|x| {
            if pinned.contains(x) {
                return true;
            }
            unpinned += 1;
            unpinned <= RECENT_COMPARES
        });
        let kept = &self.recent_compares;
        self.recent_names.retain(|n| kept.contains(&n.paths));
    }

    /// Forgets a recent comparison, with its pin and name.
    pub fn remove_recent_compare(&mut self, paths: &[String]) {
        self.recent_compares.retain(|x| x != paths);
        self.pinned_compares.retain(|x| x != paths);
        self.recent_names.retain(|n| n.paths != paths);
    }

    /// Takes the recent comparisons that are not pinned out of the list, with their names, to
    /// clear it.
    pub fn take_unpinned_compares(&mut self) -> ClearedRecent {
        let pinned = &self.pinned_compares;
        let (kept, compares): (Vec<_>, Vec<_>) = std::mem::take(&mut self.recent_compares)
            .into_iter()
            .partition(|x| pinned.contains(x));
        self.recent_compares = kept;
        let (names, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.recent_names)
            .into_iter()
            .partition(|n| compares.contains(&n.paths));
        self.recent_names = kept;
        ClearedRecent { compares, names }
    }

    pub fn is_pinned(&self, paths: &[String]) -> bool {
        self.pinned_compares.iter().any(|x| x == paths)
    }

    /// Pins a recent comparison to the top of the start page, or unpins it.
    pub fn set_pinned(&mut self, paths: &[String], pin: bool) {
        self.pinned_compares.retain(|x| x != paths);
        if pin && self.recent_compares.iter().any(|x| x == paths) {
            self.pinned_compares.push(paths.to_vec());
        }
        self.trim_recent_compares();
    }

    /// The name given to a recent comparison, if any.
    pub fn recent_name(&self, paths: &[String]) -> Option<&str> {
        self.recent_names
            .iter()
            .find(|n| n.paths == paths)
            .map(|n| n.name.as_str())
    }

    /// Names a recent comparison, or takes its name away when `name` is blank.
    pub fn set_recent_name(&mut self, paths: &[String], name: &str) {
        self.recent_names.retain(|n| n.paths != paths);
        let name = name.trim();
        if !name.is_empty() && self.recent_compares.iter().any(|x| x == paths) {
            self.recent_names.push(RecentName {
                paths: paths.to_vec(),
                name: name.to_owned(),
            });
        }
    }

    /// The recent comparisons in the order the start page lists them: pinned ones first,
    /// in the order they were pinned, then the rest, newest first.
    pub fn recent_compares_listed(&self) -> Vec<&Vec<String>> {
        let pinned = self
            .pinned_compares
            .iter()
            .filter(|p| self.recent_compares.contains(p));
        let rest = self
            .recent_compares
            .iter()
            .filter(|p| !self.pinned_compares.contains(p));
        pinned.chain(rest).collect()
    }

    /// Remembers a server connected to, ahead of the others, in place of what was kept for
    /// the same user on it before.
    pub fn add_recent_remote(&mut self, remote: RecentRemote) {
        if remote.host.trim().is_empty() {
            return;
        }
        self.recent_remotes.retain(|r| !r.same_server(&remote));
        self.recent_remotes.insert(0, remote);
        self.recent_remotes.truncate(10);
    }

    pub fn add_recent_filter(&mut self, f: &str) {
        if f.trim().is_empty() {
            return;
        }
        self.recent_filters.retain(|x| x != f);
        self.recent_filters.insert(0, f.to_string());
        self.recent_filters.truncate(20);
    }
}

/// What the user is told about a settings file [`Config::load`] could not read.
pub fn unreadable_message(file: &std::path::Path, kept: Option<&std::path::Path>) -> String {
    let file = ("file", file.display().to_string());
    match kept {
        Some(k) => crate::i18n::trf(
            "msg.config_kept",
            &[file, ("kept", k.display().to_string())],
        ),
        None => crate::i18n::trf("msg.config_left", &[file]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_signs_are_off_by_default_and_on_with_high_contrast() {
        let mut c = Config::default();
        assert!(!c.change_signs());
        c.high_contrast = true;
        assert!(c.change_signs());
        c.high_contrast = false;
        c.show_change_signs = true;
        assert!(c.change_signs());
        // A settings file from before the option keeps the gutter clean.
        let old: Config = serde_json::from_str("{}").unwrap();
        assert!(!old.show_change_signs);
    }

    #[test]
    fn pinned_recent_comparisons_outlast_newer_ones_and_clearing() {
        let mut cfg = Config::default();
        let pair = |n: usize| vec![format!("/l/{n}"), format!("/r/{n}")];
        cfg.add_recent_compare(&pair(0));
        cfg.set_pinned(&pair(0), true);
        cfg.set_recent_name(&pair(0), " First ");
        cfg.add_recent_compare(&pair(1));
        cfg.set_recent_name(&pair(1), "Second");
        for n in 2..30 {
            cfg.add_recent_compare(&pair(n));
        }
        // 20 newest, and the pinned one besides; names go with what is dropped.
        assert_eq!(cfg.recent_compares.len(), 21);
        assert!(cfg.recent_compares.contains(&pair(0)));
        assert!(!cfg.recent_compares.contains(&pair(1)));
        assert_eq!(cfg.recent_name(&pair(0)), Some("First"));
        assert_eq!(cfg.recent_name(&pair(1)), None);
        assert_eq!(cfg.recent_compares_listed()[0], &pair(0));
        assert_eq!(cfg.recent_compares_listed()[1], &pair(29));

        cfg.set_recent_name(&pair(29), "Newest");
        let cleared = cfg.take_unpinned_compares();
        assert_eq!(cleared.compares.len(), 20);
        assert_eq!(cfg.recent_name(&pair(29)), None);
        assert_eq!(cfg.recent_compares, [pair(0)]);
        // A comparison made before putting them back keeps the names of those cleared.
        cfg.add_recent_compare(&pair(40));
        cfg.restore_recent_compares(cleared);
        assert_eq!(cfg.recent_compares.len(), 21);
        assert_eq!(cfg.recent_name(&pair(29)), Some("Newest"));

        // A blank name takes it away; only listed comparisons are pinned or named.
        cfg.set_recent_name(&pair(0), "  ");
        assert_eq!(cfg.recent_name(&pair(0)), None);
        cfg.set_pinned(&pair(1), true);
        cfg.set_recent_name(&pair(1), "Gone");
        assert!(!cfg.is_pinned(&pair(1)));
        assert_eq!(cfg.recent_name(&pair(1)), None);

        cfg.set_recent_name(&pair(0), "Kept");
        cfg.remove_recent_compare(&pair(0));
        assert!(!cfg.is_pinned(&pair(0)));
        assert_eq!(cfg.recent_name(&pair(0)), None);
        assert_eq!(cfg.recent_names.len(), 1);
    }

    fn ws(name: &str, n: usize) -> Workspace {
        Workspace {
            name: name.into(),
            tabs: vec![SessionTab::default(); n],
            panels: BTreeMap::new(),
        }
    }

    #[test]
    fn workspaces_saved_by_another_instance_are_kept() {
        let base = vec![ws("a", 1), ws("b", 1), ws("gone", 1)];
        // Here: "b" replaced, "gone" deleted, "new" added.
        let ours = vec![ws("a", 1), ws("b", 2), ws("new", 1)];
        // Meanwhile, elsewhere: "a" replaced, "other" added.
        let theirs = vec![ws("a", 3), ws("b", 1), ws("gone", 1), ws("other", 1)];
        assert_eq!(
            merge_workspaces(&base, &ours, &theirs),
            vec![ws("a", 3), ws("b", 2), ws("other", 1), ws("new", 1)]
        );
        // Nothing changed here: whatever was saved elsewhere stands as it is.
        assert_eq!(merge_workspaces(&base, &base, &theirs), theirs);
        // Names match whatever their case: renaming "a" to "A" here replaces it, once.
        let ours = vec![ws("A", 1), ws("b", 1), ws("gone", 1)];
        assert_eq!(
            merge_workspaces(&base, &ours, &theirs),
            vec![ws("A", 1), ws("b", 1), ws("gone", 1), ws("other", 1)]
        );
    }

    #[test]
    fn session_paths_come_back_exactly_even_when_not_valid_unicode() {
        #[cfg(unix)]
        let odd = {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_vec(b"/data/caf\xe9.txt".to_vec()))
        };
        #[cfg(windows)]
        let odd = {
            use std::os::windows::ffi::OsStringExt;
            let mut wide: Vec<u16> = r"C:\data\caf".encode_utf16().collect();
            wide.extend([0xd800, u16::from(b'.'), u16::from(b't')]);
            PathBuf::from(std::ffi::OsString::from_wide(&wide))
        };
        let plain = PathBuf::from("/data/plain ✓.txt");
        assert!(odd.to_str().is_none());

        let tab = SessionTab::new(&[odd.clone(), plain.clone()], Some("text".into()), None);
        let json = serde_json::to_string(&tab).unwrap();
        let back: SessionTab = serde_json::from_str(&json).unwrap();
        assert_eq!(back.paths(), [odd, plain.clone()]);
        assert_eq!(back.paths[1], plain.display().to_string());

        let tab = SessionTab::new(std::slice::from_ref(&plain), None, None);
        let json = serde_json::to_string(&tab).unwrap();
        assert!(!json.contains("raw"), "{json}");

        // Written before paths were kept exactly, or by another kind of system.
        let old: SessionTab =
            serde_json::from_str(r#"{"paths": ["/a.txt"], "kind": null}"#).unwrap();
        assert_eq!(old.paths(), [PathBuf::from("/a.txt")]);
        for other in ["x:00", "u:zz", "u:c", "u:+0", "w:d80", "w:+0d8"] {
            let tab = SessionTab {
                paths: vec!["/shown.txt".into()],
                raw: vec![Some(other.into())],
                ..Default::default()
            };
            assert_eq!(tab.paths(), [PathBuf::from("/shown.txt")], "{other}");
        }
    }

    #[test]
    fn a_hand_edited_workspace_missing_a_field_keeps_the_settings() {
        let cfg = Config::parse(r#"{"language": "ja", "workspaces": [{"name": "x"}]}"#).unwrap();
        assert_eq!(cfg.language, "ja");
        assert_eq!(cfg.workspaces, vec![ws("x", 0)]);
    }

    #[test]
    fn image_view_settings_round_trip_and_bad_values_keep_the_other_settings() {
        let mut cfg = Config::default();
        assert_eq!(cfg.image_view, ImageViewPrefs::default());
        cfg.image_view = ImageViewPrefs {
            link_panes: false,
            inspector: false,
            regions: false,
            thumbnails: true,
            background: ImageBackground::Dark,
        };
        cfg.image_block = 4;
        let text = serde_json::to_string(&cfg).unwrap();
        assert_eq!(Config::parse(&text).unwrap().image_view, cfg.image_view);

        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        value["image_view"]["background"] = "plaid".into();
        value["image_view"]["thumbnails"] = 3.into();
        let loaded = Config::parse(&value.to_string()).unwrap();
        assert_eq!(loaded.image_view.background, ImageBackground::Checker);
        assert!(!loaded.image_view.thumbnails);
        assert!(!loaded.image_view.inspector);
        assert_eq!(loaded.image_block, 4);

        value["image_view"] = "nonsense".into();
        let loaded = Config::parse(&value.to_string()).unwrap();
        assert_eq!(loaded.image_view, ImageViewPrefs::default());
        assert_eq!(loaded.image_block, 4);
    }

    #[test]
    fn open_diff_tabs_limit_defaults_to_thirty_when_the_setting_is_absent() {
        let cfg = Config::parse(r#"{"language":"en"}"#).unwrap();
        assert_eq!(cfg.open_diff_tabs_limit, OPEN_DIFF_TABS_DEFAULT);
        let cfg = Config::parse(r#"{"open_diff_tabs_limit":0}"#).unwrap();
        assert_eq!(cfg.open_diff_tabs_limit, 0);
    }

    #[test]
    fn text_compare_sizes_default_clamp_and_survive_bad_values() {
        let cfg = Config::parse(r#"{"language":"ja"}"#).unwrap();
        assert_eq!(
            (cfg.connector_width, cfg.map_lane_width, cfg.line_spacing),
            (CONNECTOR_DEFAULT, MAP_LANE_DEFAULT, 0.0)
        );
        // The bands and the map are as wide as before by default.
        assert_eq!((cfg.connector_band(2), cfg.connector_band(3)), (56.0, 44.0));
        assert_eq!((cfg.map_width(2), cfg.map_width(3)), (30.0, 38.0));

        let cfg = Config::parse(
            r#"{"language":"ja","connector_width":5000,"map_lane_width":1,"line_spacing":-3}"#,
        )
        .unwrap();
        assert_eq!(cfg.language, "ja");
        assert_eq!(
            (cfg.connector_width, cfg.map_lane_width, cfg.line_spacing),
            (CONNECTOR_MAX, MAP_LANE_MIN, 0.0)
        );
        assert_eq!(cfg.connector_band(3), 94.0);

        let cfg = Config::parse(
            r#"{"language":"ja","connector_width":null,"map_lane_width":"wide","line_spacing":6}"#,
        )
        .unwrap();
        assert_eq!(cfg.language, "ja");
        assert_eq!(
            (cfg.connector_width, cfg.map_lane_width, cfg.line_spacing),
            (CONNECTOR_DEFAULT, MAP_LANE_DEFAULT, 6.0)
        );
    }

    #[test]
    fn tab_layout_defaults_round_trip_and_bad_values_keep_the_other_settings() {
        let cfg = Config::parse(r#"{"language":"ja"}"#).unwrap();
        assert_eq!(cfg.language, "ja");
        assert_eq!(cfg.tab_layout, TabLayoutMode::Horizontal);
        assert_eq!(cfg.vertical_tab_width, VERTICAL_TAB_DEFAULT);
        assert!(!cfg.vertical_tabs_collapsed);

        let cfg = Config::parse(
            r#"{"tab_layout":"nope","language":"de","vertical_tab_width":10000,"vertical_tabs_collapsed":true}"#,
        )
        .unwrap();
        assert_eq!(cfg.language, "de");
        assert_eq!(cfg.tab_layout, TabLayoutMode::Horizontal);
        assert_eq!(cfg.vertical_tab_width, VERTICAL_TAB_MAX);
        assert!(cfg.vertical_tabs_collapsed);

        let cfg = Config::parse(r#"{"vertical_tab_width":0}"#).unwrap();
        assert_eq!(cfg.vertical_tab_width, VERTICAL_TAB_MIN);

        let cfg = Config::parse(
            r#"{"tab_layout":12,"vertical_tab_width":null,"vertical_tabs_collapsed":"yes","theme":"Dark"}"#,
        )
        .unwrap();
        assert_eq!(cfg.tab_layout, TabLayoutMode::Horizontal);
        assert_eq!(cfg.vertical_tab_width, VERTICAL_TAB_DEFAULT);
        assert!(!cfg.vertical_tabs_collapsed);
        assert_eq!(cfg.theme, ThemeMode::Dark);

        let cfg = Config {
            tab_layout: TabLayoutMode::Vertical,
            vertical_tab_width: 200.0,
            vertical_tabs_collapsed: true,
            language: "fr".into(),
            ..Config::default()
        };
        let back = Config::parse(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.tab_layout, TabLayoutMode::Vertical);
        assert_eq!(back.vertical_tab_width, 200.0);
        assert!(back.vertical_tabs_collapsed);
        assert_eq!(back.language, "fr");
    }

    #[test]
    fn unreadable_settings_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.json");
        assert_eq!(Config::load_from(&p), (Config::default(), None));
        std::fs::write(&p, r#"{"language": "ja"}"#).unwrap();
        assert_eq!(Config::load_from(&p).0.language, "ja");
        for bad in [&br#"{"language": 3}"#[..], b"{", b"\xff\xfe"] {
            std::fs::write(&p, bad).unwrap();
            let kept = dir.path().join("config.json.bad");
            assert_eq!(
                Config::load_from(&p),
                (Config::default(), Some(Ok(kept.clone())))
            );
            assert_eq!(std::fs::read(&kept).unwrap(), bad);
            assert_eq!(std::fs::read(&p).unwrap(), bad);
        }
        // An empty file is how portable use starts.
        std::fs::remove_file(dir.path().join("config.json.bad")).unwrap();
        for empty in [&b""[..], b" \n"] {
            std::fs::write(&p, empty).unwrap();
            assert_eq!(Config::load_from(&p), (Config::default(), None));
        }
        assert!(!dir.path().join("config.json.bad").exists());
        // A file that is there but can't be read is never saved over.
        let unreadable = dir.path().join("folder.json");
        std::fs::create_dir(&unreadable).unwrap();
        assert_eq!(
            Config::load_from(&unreadable),
            (Config::default(), Some(Err(unreadable.clone())))
        );
    }

    #[test]
    fn text_layout_defaults_and_roundtrips_without_changing_comparison_rules() {
        let old = Config::parse("{}").unwrap();
        assert_eq!(old.text_layout, TextLayout::Compact);
        for text_layout in TextLayout::ALL {
            let cfg = Config {
                text_layout,
                ..old.clone()
            };
            let reopened = Config::parse(&serde_json::to_string(&cfg).unwrap()).unwrap();
            assert_eq!(reopened, cfg);
            assert_eq!(reopened.diff, old.diff);
        }
    }

    #[test]
    fn removed_screenshot_web_modes_open_formatted() {
        for old in ["Screenshot", "FullScreenshot"] {
            let cfg =
                Config::parse(&format!(r#"{{"web_mode": "{old}", "web_browser": "x"}}"#)).unwrap();
            assert_eq!(cfg.web_mode, WebMode::Markdown);
        }
        let cfg = Config::parse(r#"{"web_mode": "Html"}"#).unwrap();
        assert_eq!(cfg.web_mode, WebMode::Html);
    }

    #[test]
    fn old_dark_mode_becomes_explicit_theme() {
        let cfg = Config::parse(r#"{"dark_mode": true}"#).unwrap();
        assert_eq!(cfg.theme, ThemeMode::Dark);
        let cfg = Config::parse(r#"{"dark_mode": false}"#).unwrap();
        assert_eq!(cfg.theme, ThemeMode::System);
        let cfg = Config::parse(r#"{"dark_mode": true, "theme": "System"}"#).unwrap();
        assert_eq!(cfg.theme, ThemeMode::System);
    }

    #[test]
    fn old_color_blind_setting_migrates_both_appearances_and_keeps_other_colors() {
        let cfg = Config::parse(r##"{"color_blind_colors":true,"kde_colors":true,"light_colors":{"name":"Mine","ui":{"background":"#123456"},"diff":{"added_line":"#00FF00"}}}"##).unwrap();
        assert!(cfg.kde_colors && cfg.migrated_accessible_kde);
        let previous = cfg.previous_theme.as_ref().unwrap();
        assert!(previous.kde);
        assert_eq!(previous.light.diff.get("added_line").unwrap(), "#00FF00");
        assert_eq!(cfg.light_colors.name, "Mine");
        assert_eq!(cfg.light_colors.ui.get("background").unwrap(), "#123456");
        assert_ne!(cfg.light_colors.diff.get("added_line").unwrap(), "#00FF00");
        assert!(!cfg.dark_colors.diff.is_empty());
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(!saved.contains("color_blind_colors"));
        assert_eq!(Config::parse(&saved).unwrap(), cfg);
    }

    #[test]
    fn edited_theme_colors_are_kept_and_damaged_ones_do_not_lose_the_settings() {
        let mut cfg = Config::default();
        cfg.dark_colors.name = "Dusk".into();
        cfg.dark_colors
            .ui
            .insert("background".into(), "#2A2B30".into());
        cfg.light_colors
            .diff
            .insert("added_line".into(), "#DCEFD8".into());
        let reopened = Config::parse(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(reopened, cfg);
        // Unchanged themes are not written at all.
        let plain = serde_json::to_string(&Config::default()).unwrap();
        assert!(!plain.contains("light_colors") && !plain.contains("dark_colors"));
        // A color that can't be read loses only itself.
        let cfg = Config::parse(
            r##"{"tab_size": 3, "dark_colors": {"ui": {"background": 3, "text": "#FFFFFF"}}}"##,
        )
        .unwrap();
        assert_eq!(cfg.tab_size, 3);
        assert_eq!(cfg.dark_colors.ui.len(), 1);
    }

    #[test]
    fn an_old_code_size_becomes_the_code_font_size() {
        use crate::ui::system_fonts::{pt_to_px, px_to_pt};
        let cfg = Config::parse(r#"{"font_size": 18.0}"#).unwrap();
        assert_eq!(cfg.code_font.size, (px_to_pt(18.0) * 10.0).round() / 10.0);
        // The size stays as it was, to a tenth of a point.
        let cfg = Config::parse(r#"{"font_size": 15.0}"#).unwrap();
        assert!((cfg.code_px() - 15.0).abs() < 0.1, "{}", cfg.code_px());
        assert!((cfg.code_px() - pt_to_px(cfg.code_font.size)).abs() < 1e-4);
        assert_eq!(cfg.code_font.family, "");
        // The old default follows the desktop, as a new setting would.
        let cfg = Config::parse(r#"{"font_size": 14.0}"#).unwrap();
        assert_eq!(cfg.code_font, FontChoice::default());
        // A code font saved already wins.
        let cfg =
            Config::parse(r#"{"font_size": 20.0, "code_font": {"family": "Hack", "size": 0}}"#)
                .unwrap();
        assert_eq!(cfg.code_font.family, "Hack");
        assert_eq!(cfg.code_font.size, 0.0);
        // Fonts are written as a family and a size, and read back.
        let cfg = Config {
            ui_font: FontChoice {
                family: "Inter".into(),
                size: 11.0,
            },
            ..Default::default()
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains(r#""ui_font":{"family":"Inter","size":11.0}"#));
        assert!(!json.contains("font_size"));
        assert_eq!(Config::parse(&json).unwrap(), cfg);
    }

    #[test]
    fn unset_fonts_follow_the_desktop() {
        use crate::ui::system_fonts as sys;
        let cfg = Config::default();
        assert_eq!(cfg.ui_px(), sys::pt_to_px(sys::ui().size));
        assert_eq!(cfg.code_px(), sys::pt_to_px(sys::code().size));
        assert_eq!(cfg.font_families().ui, sys::ui().family);
        let cfg = Config {
            code_font: FontChoice {
                size: 100.0,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(cfg.code_px(), sys::pt_to_px(*FontChoice::SIZES.end()));
    }

    #[test]
    fn font_scale_stops_follow_the_desktop_size_and_typed_sizes_are_read() {
        let system = crate::ui::system_fonts::SystemFont {
            family: String::new(),
            label: String::new(),
            size: 13.0,
        };
        let range = FontChoice::SIZES;
        let min = FontChoice::CODE_MIN_SCALE;
        let mut font = FontChoice::default();
        // Following the desktop is 1x (0.8x is not offered for code or interface).
        assert_eq!(font.scale_stop(&system, &range, min), Some(1));
        assert_eq!(font.scale_at(&system, &range, min), 1.0);
        assert_eq!(
            FontChoice::scale_stops(&system, &range, min),
            [1, 2, 3, 4, 5]
        );
        // Each SCALES entry is the desktop's size times its scale, to a tenth of a point.
        let sizes: Vec<f32> = (0..FontChoice::SCALES.len())
            .map(|i| FontChoice::scale_size(&system, i, &range))
            .collect();
        assert_eq!(sizes, [10.4, 11.7, 13.0, 14.3, 15.6, 19.5]);
        // Slider stop 3 is 1.2x among the offered stops (0.9 … 1.5).
        font.set_scale(&system, 3, &range, min);
        assert_eq!(font.size, 15.6);
        assert_eq!(font.scale_stop(&system, &range, min), Some(3));
        // 1x follows the desktop again rather than keeping its size.
        font.set_scale(&system, 1, &range, min);
        assert_eq!(font.size, 0.0);
        // The desktop's size set by hand is on 1x too.
        font.size = 13.0;
        assert_eq!(font.scale_stop(&system, &range, min), Some(1));
        // A size between two stops falls between them on the slider.
        font.size = 17.55;
        assert_eq!(font.scale_stop(&system, &range, min), None);
        let at = font.scale_at(&system, &range, min);
        assert!((at - 3.5).abs() < 0.01, "{at}");
        // Past the end stops, up to a stop beyond them, rather than on them: a size kept from
        // a scale no longer offered is not shown as the nearest stop.
        font.size = 40.0;
        assert_eq!(font.scale_at(&system, &range, min), 5.0);
        font.size = 6.0;
        assert_eq!(font.scale_at(&system, &range, min), -1.0);
        // 0.8x (10.4) is below the first offered stop (0.9x); halfway below that stop is -0.5.
        font.size = 11.05;
        let at = font.scale_at(&system, &range, min);
        assert!((at - (-0.5)).abs() < 0.01, "{at}");
        font.size = 10.4;
        assert_eq!(font.scale_stop(&system, &range, min), None);
        assert_eq!(font.scale_at(&system, &range, min), -1.0);
        // Interface and code both omit 0.8x.
        assert_eq!(
            FontChoice::scale_stops(&system, &range, FontChoice::UI_MIN_SCALE),
            [1, 2, 3, 4, 5]
        );
        assert_eq!(FontChoice::format_scale(1.0, '.'), "1\u{d7}");
        assert_eq!(FontChoice::format_scale(0.8, ','), "0,8\u{d7}");
        // A stop past the largest size allowed stops at it.
        let ui = 6.0..=18.0;
        assert_eq!(FontChoice::scale_size(&system, 5, &ui), 18.0);
        // Stops of the same size once kept in range are shown once, and the largest is
        // reached: 1.2x and 1.5x of 15.0 are both 18.
        let large = crate::ui::system_fonts::SystemFont {
            size: 15.0,
            ..system.clone()
        };
        assert_eq!(FontChoice::scale_stops(&large, &ui, min), [1, 2, 3, 4]);
        let mut font = FontChoice::default();
        font.set_scale(&large, 3, &ui, min);
        assert_eq!(font.size, 18.0);
        assert_eq!(font.scale_stop(&large, &ui, min), Some(3));
        assert_eq!(font.scale_at(&large, &ui, min), 3.0);
        // 1x is kept over a smaller scale of the same size.
        let tiny = crate::ui::system_fonts::SystemFont {
            size: 6.0,
            ..system.clone()
        };
        let tiny_stops = FontChoice::scale_stops(&tiny, &ui, min);
        assert_eq!(tiny_stops[0], 2);
        // Typed sizes: points, a comma for the decimal, a unit, and the range.
        assert_eq!(FontChoice::typed_size(" 12.5 ", &range), Some(12.5));
        assert_eq!(FontChoice::typed_size("12,5", &range), Some(12.5));
        assert_eq!(FontChoice::typed_size("14pt", &range), Some(14.0));
        assert_eq!(FontChoice::typed_size("13.26", &range), Some(13.3));
        assert_eq!(FontChoice::typed_size("9.75", &range), Some(9.75));
        assert_eq!(FontChoice::typed_size("9,25 pt", &range), Some(9.25));
        assert_eq!(FontChoice::typed_size("99", &range), Some(40.0));
        assert_eq!(FontChoice::typed_size("2", &range), Some(6.0));
        assert_eq!(FontChoice::typed_size("big", &range), None);
        assert_eq!(FontChoice::typed_size("", &range), None);
        assert_eq!(FontChoice::typed_size("NaN", &range), None);
    }

    #[test]
    fn font_sizes_step_by_a_point_within_their_range() {
        let system = crate::ui::system_fonts::code();
        let code = FontChoice::SIZES;
        let mut font = FontChoice::default();
        font.step(system, 1.0, &code);
        assert_eq!(font.size, system.size + 1.0);
        font.size = *code.end();
        font.step(system, 1.0, &code);
        assert_eq!(font.size, *code.end());
        font.size = *code.start();
        font.step(system, -1.0, &code);
        assert_eq!(font.size, *code.start());
        let ui = FontChoice::UI_SIZES;
        // The interface font stops at its own, smaller largest size.
        let mut font = FontChoice {
            size: *ui.end(),
            ..Default::default()
        };
        font.step(system, 5.0, &ui);
        assert_eq!(font.size, *ui.end());
        let cfg = Config {
            ui_font: FontChoice {
                size: 40.0,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(cfg.ui_px(), crate::ui::system_fonts::pt_to_px(*ui.end()));
        // Read from the settings, the size is the one used.
        let cfg = Config::parse(
            r#"{"ui_font": {"family": "", "size": 40}, "code_font": {"family": "", "size": 2}}"#,
        )
        .unwrap();
        assert_eq!(cfg.ui_font.size, *FontChoice::SIZES.end());
        assert_eq!(cfg.ui_px(), crate::ui::system_fonts::pt_to_px(*ui.end()));
        assert_eq!(cfg.code_font.size, *FontChoice::SIZES.start());
        // A size another platform allows is kept, and shown and stepped as the one used here.
        let mac = Config::parse(r#"{"ui_font": {"family": "", "size": 24}}"#).unwrap();
        assert_eq!(mac.ui_font.size, 24.0);
        let system = crate::ui::system_fonts::ui();
        assert_eq!(mac.ui_font.size_in(system, &ui), 24.0_f32.min(*ui.end()));
        let mut stepped = mac.ui_font.clone();
        stepped.step(system, -1.0, &ui);
        assert_eq!(stepped.size, 24.0_f32.min(*ui.end()) - 1.0);
        let cfg = Config::parse(r#"{"ui_font": {"family": "", "size": -3}}"#).unwrap();
        assert_eq!(cfg.ui_font.size, 0.0);
    }
}
