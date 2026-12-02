//! Design system: UI palette, diff colors and the egui style built from them.

use crate::ui::theme_file::{CustomTheme, Overrides};
use egui::epaint::Shadow;
use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle};

/// Font family with a heavier weight, used for titles (falls back to the regular face).
pub const SEMIBOLD: &str = "semibold";

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Type scale, in egui points, for the interface font size in use (see [`set_ui_px`]): body
/// text is that size and the others keep their proportions to it.
pub mod size {
    fn scaled(classic: f32) -> f32 {
        classic * super::ui_scale()
    }
    /// Shortcut hints, counts and secondary lines.
    pub fn caption() -> f32 {
        scaled(11.5)
    }
    /// Column headers, chips, badges and details.
    pub fn small() -> f32 {
        scaled(12.0)
    }
    /// Dense rows and compact action bars.
    pub fn dense() -> f32 {
        scaled(13.0)
    }
    /// Buttons and other controls.
    pub fn control() -> f32 {
        scaled(13.5)
    }
    /// Monospace text outside the text, diff and binary views.
    pub fn mono() -> f32 {
        scaled(13.5)
    }
    pub fn body() -> f32 {
        scaled(14.0)
    }
    /// Section and card titles.
    pub fn subtitle() -> f32 {
        scaled(15.0)
    }
    /// Dialog titles.
    pub fn title() -> f32 {
        scaled(17.0)
    }
    pub fn heading() -> f32 {
        scaled(20.0)
    }
    /// The application name on the start page and in About.
    pub fn display() -> f32 {
        scaled(28.0)
    }
}

/// The interface font size in use, in egui points, as bits; set by [`set_ui_px`]. Tests run in
/// parallel, so each test thread has its own.
#[cfg(not(test))]
static UI_PX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(test)]
thread_local! {
    static UI_PX: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

/// Body text of the interface is `px` egui points from now on; call [`apply`] after it for the
/// egui style to follow.
pub fn set_ui_px(px: f32) {
    #[cfg(not(test))]
    UI_PX.store(px.to_bits(), std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    UI_PX.set(px);
}

/// Body text size of the interface, in egui points.
pub fn ui_px() -> f32 {
    #[cfg(not(test))]
    let px = f32::from_bits(UI_PX.load(std::sync::atomic::Ordering::Relaxed));
    #[cfg(test)]
    let px = UI_PX.get();
    if px > 0.0 {
        px
    } else {
        crate::ui::system_fonts::CLASSIC_PX
    }
}

/// The interface size against the size the type scale was made for.
pub fn ui_scale() -> f32 {
    ui_px() / crate::ui::system_fonts::CLASSIC_PX
}

/// An icon drawn `classic` px wide at the size the type scale was made for, grown with the
/// interface font so it keeps pace with the text beside it. Never shrunk below `classic`: the
/// icons are drawn for that size and get muddy smaller.
pub fn icon_px(classic: f32) -> f32 {
    (classic * ui_scale().max(1.0)).round()
}

/// The smallest window at the size the type scale was made for.
pub const MIN_WINDOW: egui::Vec2 = egui::vec2(640.0, 400.0);

/// The smallest window for the interface font in use: [`MIN_WINDOW`], grown with the text so
/// that dialogs whose rows don't wrap still fit.
pub fn min_window() -> egui::Vec2 {
    MIN_WINDOW * ui_scale().max(1.0)
}

/// [`min_window`], kept within a screen of `monitor` with room for the window's title bar and
/// the desktop's panels: past it, dialogs scroll.
pub fn min_window_on(monitor: Option<egui::Vec2>) -> egui::Vec2 {
    let grown = min_window();
    let Some(monitor) = monitor.filter(|m| m.x > 0.0 && m.y > 0.0) else {
        return grown;
    };
    let room = monitor - egui::vec2(MIN_WINDOW_MARGIN, 2.0 * MIN_WINDOW_MARGIN);
    grown.min(room).max(MIN_WINDOW)
}

/// Room left around the smallest window for the title bar and the desktop's panels.
const MIN_WINDOW_MARGIN: f32 = 48.0;

/// How much taller controls and rows are than at the size the type scale was made for, so that
/// bigger text fits: a row of text is about 1.3 times its size. Controls never shrink, as their
/// icons keep their size.
pub fn grow() -> f32 {
    ((ui_px() - crate::ui::system_fonts::CLASSIC_PX) * 1.3)
        .max(0.0)
        .round()
}

/// Corner radii, for `CornerRadius::same` and the painter.
pub mod radius {
    /// Marks inside text and small badges.
    pub const XS: u8 = 3;
    /// Controls inside rows.
    pub const SM: u8 = 5;
    /// Buttons, inputs and menu items.
    pub const MD: u8 = 7;
    /// Cards, menus and panels.
    pub const LG: u8 = 10;
    /// Dialogs, windows and pills.
    pub const XL: u8 = 12;
}

/// Spacing steps, for margins and the gaps between controls.
pub mod space {
    pub const XXS: i8 = 2;
    pub const XS: i8 = 4;
    pub const SM: i8 = 6;
    pub const MD: i8 = 8;
    /// Horizontal padding inside controls.
    pub const CONTROL: i8 = 10;
    pub const LG: i8 = 12;
    pub const XL: i8 = 16;
    /// Dialog margins.
    pub const XXL: i8 = 18;
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Colors of the application chrome (panels, controls, accents).
#[derive(Clone, Copy)]
pub struct Palette {
    /// Title bar, tab strip and status bar.
    pub chrome: Color32,
    /// Main content surface, cards and dialogs.
    pub surface: Color32,
    /// Toolbars and pane headers.
    pub surface_alt: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub control: Color32,
    pub control_hover: Color32,
    pub control_active: Color32,
    pub input: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    /// Labels of controls that cannot be used.
    pub text_disabled: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    /// Identity colors of the left, middle and right sides.
    pub sides: [Color32; 3],
    /// Folder icons in lists.
    pub folder: Color32,
    /// Checkerboard behind transparent images.
    pub checker: [Color32; 2],
}

/// Accessibility choices that change the palette and style.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Look {
    pub high_contrast: bool,
    pub reduce_motion: bool,
    pub compact: bool,
}

impl Look {
    pub fn of(cfg: &crate::config::Config) -> Self {
        Self {
            high_contrast: cfg.high_contrast,
            reduce_motion: cfg.reduce_motion,
            compact: cfg.compact_density,
        }
    }

    fn bits(self) -> u8 {
        self.high_contrast as u8 | (self.reduce_motion as u8) << 1 | (self.compact as u8) << 2
    }

    fn from_bits(b: u8) -> Self {
        Self {
            high_contrast: b & 1 != 0,
            reduce_motion: b & 2 != 0,
            compact: b & 4 != 0,
        }
    }
}

static LOOK: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The look in use, set by [`apply`].
pub fn look() -> Look {
    Look::from_bits(LOOK.load(std::sync::atomic::Ordering::Relaxed))
}

/// Extra height of a text row beyond its font, by density.
pub fn row_padding() -> f32 {
    if look().compact {
        0.0
    } else {
        2.0
    }
}

pub fn palette(dark: bool) -> Palette {
    palette_for(dark, look())
}

pub fn palette_for(dark: bool, look: Look) -> Palette {
    with_custom(dark, |t| palette_with(dark, look, t))
}

/// The custom theme colors in use for each appearance, set by [`set_custom`]. Tests run in
/// parallel, so each test thread has its own.
#[cfg(not(test))]
static CUSTOM: std::sync::RwLock<[Overrides; 2]> = std::sync::RwLock::new([Overrides::NONE; 2]);

#[cfg(test)]
thread_local! {
    static CUSTOM: std::cell::Cell<[Overrides; 2]> =
        const { std::cell::Cell::new([Overrides::NONE; 2]) };
}

fn with_custom<R>(dark: bool, f: impl FnOnce(&Overrides) -> R) -> R {
    #[cfg(not(test))]
    let all = CUSTOM.read().map(|c| *c).unwrap_or([Overrides::NONE; 2]);
    #[cfg(test)]
    let all = CUSTOM.get();
    f(&all[dark as usize])
}

/// Uses the custom colors of the light and dark appearances in [`palette`] and [`colors`] from
/// now on; call [`apply`] after it for the egui style to follow.
pub fn set_custom(light: &CustomTheme, dark: &CustomTheme) {
    let all = [Overrides::of(light), Overrides::of(dark)];
    #[cfg(not(test))]
    if let Ok(mut c) = CUSTOM.write() {
        *c = all;
    }
    #[cfg(test)]
    CUSTOM.set(all);
}

/// The syntax colors of the custom theme of the appearance in use (see [`set_custom`]).
pub fn syntax_colors(dark: bool) -> crate::ui::theme_file::SyntaxColors {
    with_custom(dark, |t| t.syntax)
}

/// The application colors of the appearance with the custom colors of `theme`, before the
/// accessibility choices.
pub fn custom_palette(dark: bool, theme: &CustomTheme) -> Palette {
    palette_with(dark, Look::default(), &Overrides::of(theme))
}

/// The compare-view colors of the appearance with the custom colors of `theme`, before the
/// accessibility choices.
pub fn custom_colors(dark: bool, theme: &CustomTheme) -> Colors {
    colors_with(dark, Look::default(), &Overrides::of(theme))
}

/// The palette of the appearance: the built-in colors, then the custom ones, then those of the
/// accessibility choices, which always win.
fn palette_with(dark: bool, look: Look, custom: &Overrides) -> Palette {
    let mut p = base_palette(dark);
    custom.apply_ui(&mut p);
    if look.high_contrast {
        if dark {
            p.chrome = rgb(0x000000);
            p.surface = rgb(0x0B0B0D);
            p.surface_alt = rgb(0x111215);
            p.border = rgb(0x6A6F7A);
            p.border_strong = rgb(0x9AA0AB);
            p.text = rgb(0xFFFFFF);
            p.text_dim = rgb(0xD0D4DB);
            p.text_disabled = rgb(0x8A909C);
            p.accent = rgb(0x9DB0FF);
            p.accent_hover = rgb(0xB8C6FF);
            p.accent_pressed = rgb(0xD2DBFF);
        } else {
            p.chrome = rgb(0xFFFFFF);
            p.surface_alt = rgb(0xFFFFFF);
            p.border = rgb(0x8A909C);
            p.border_strong = rgb(0x505662);
            p.text = rgb(0x000000);
            p.text_dim = rgb(0x30353F);
            p.text_disabled = rgb(0x6A707C);
            p.accent = rgb(0x2B3AB8);
            p.accent_hover = rgb(0x212D93);
            p.accent_pressed = rgb(0x18216E);
        }
    }
    p
}

fn base_palette(dark: bool) -> Palette {
    if dark {
        Palette {
            chrome: rgb(0x17181B),
            surface: rgb(0x1E1F23),
            surface_alt: rgb(0x232429),
            border: rgb(0x2F3137),
            border_strong: rgb(0x43464E),
            control: rgb(0x2A2C31),
            control_hover: rgb(0x34363C),
            control_active: rgb(0x3D4047),
            input: rgb(0x16171A),
            text: rgb(0xE4E6EA),
            text_dim: rgb(0x949AA4),
            text_disabled: rgb(0x5C616B),
            accent: rgb(0x7B93FF),
            accent_hover: rgb(0x93A6FF),
            accent_pressed: rgb(0xAEBCFF),
            accent_soft: rgb(0x2C3558),
            on_accent: rgb(0x10131F),
            success: rgb(0x4CC38A),
            warning: rgb(0xE8B04B),
            danger: rgb(0xF2706A),
            sides: [rgb(0x8C9EFF), rgb(0xC08CF0), rgb(0x4FD1BC)],
            folder: rgb(0xE0A42E),
            checker: [rgb(0x26272C), rgb(0x2E3035)],
        }
    } else {
        Palette {
            chrome: rgb(0xF1F2F5),
            surface: rgb(0xFFFFFF),
            surface_alt: rgb(0xF8F9FB),
            border: rgb(0xE1E4E9),
            border_strong: rgb(0xC9CED6),
            control: rgb(0xF0F1F4),
            control_hover: rgb(0xE6E8EC),
            control_active: rgb(0xDADDE3),
            input: rgb(0xFFFFFF),
            text: rgb(0x1D2128),
            text_dim: rgb(0x687080),
            text_disabled: rgb(0xAEB3BC),
            accent: rgb(0x4E62E0),
            accent_hover: rgb(0x3F52CC),
            accent_pressed: rgb(0x3343AE),
            accent_soft: rgb(0xE5E9FD),
            on_accent: rgb(0xFFFFFF),
            success: rgb(0x1F9254),
            warning: rgb(0xB7791F),
            danger: rgb(0xD63B3B),
            sides: [rgb(0x4E62E0), rgb(0x8E4EC6), rgb(0x0E8F7E)],
            folder: rgb(0xE0A42E),
            checker: [rgb(0xF4F5F7), rgb(0xE8EAEE)],
        }
    }
}

/// Colors used by the compare views.
#[derive(Clone, Copy)]
pub struct Colors {
    pub diff: Color32,
    pub diff_sel: Color32,
    pub added: Color32,
    pub added_sel: Color32,
    pub inline: Color32,
    pub inline_sel: Color32,
    pub missing: Color32,
    pub missing_sel: Color32,
    pub moved: Color32,
    pub ignored: Color32,
    pub conflict: Color32,
    pub conflict_sel: Color32,
    /// Removed and added lines of the inline view, and the changed text within them.
    pub removed: Color32,
    pub removed_sel: Color32,
    pub inline_removed: Color32,
    pub inline_added: Color32,
    /// Change markers in the gutter and the location pane.
    pub change_bar: Color32,
    pub conflict_bar: Color32,
    pub gutter_bg: Color32,
    pub gutter_text: Color32,
    pub text: Color32,
    pub text_bg: Color32,
    pub cursor_row: Color32,
    /// Behind selected text, columns and rows of a text compare, drawn translucent so that
    /// the line colors show through.
    pub selection: Color32,
    pub find_hit: Color32,
    /// Other places holding the selected text, or the word the text caret is in.
    pub same_text: Color32,
    pub folder_error: Color32,
    pub location_bg: Color32,
    pub viewport: Color32,
    pub table_grid: Color32,
    pub ui: Palette,
    /// Whether these are the colors of the dark appearance.
    pub dark: bool,
}

pub fn colors(dark: bool) -> Colors {
    colors_for(dark, look())
}

pub fn colors_for(dark: bool, look: Look) -> Colors {
    with_custom(dark, |t| colors_with(dark, look, t))
}

/// The compare-view colors: built-in, then custom, then those of the accessibility choices.
fn colors_with(dark: bool, look: Look, custom: &Overrides) -> Colors {
    let mut c = base_colors(dark, palette_with(dark, look, custom));
    let built_in = (c.text, c.text_bg);
    let built_in = if *custom == Overrides::NONE {
        built_in
    } else {
        let plain = base_colors(dark, palette_with(dark, look, &Overrides::NONE));
        (plain.text, plain.text_bg)
    };
    custom.apply_diff(&mut c);
    // A theme that colors the text or its background but not this highlight gets one made
    // for it, as the built-in one was not chosen to go with them.
    let sets_same_text = custom.sets_diff("same_text");
    let new_colors = (c.text, c.text_bg) != built_in;
    if look.high_contrast {
        let more = |a: Color32, b: Color32| a.lerp_to_gamma(b, 0.35);
        let toward = if dark { rgb(0xFFFFFF) } else { rgb(0x000000) };
        for col in [
            &mut c.inline,
            &mut c.inline_sel,
            &mut c.inline_added,
            &mut c.inline_removed,
            &mut c.change_bar,
            &mut c.conflict_bar,
        ] {
            *col = more(*col, toward);
        }
        // Row colors further from the background they are drawn on.
        let bg = c.text_bg;
        let away = |col: Color32| {
            let ch =
                |a: u8, b: u8| (b as f32 + (a as f32 - b as f32) * 1.7).clamp(0.0, 255.0) as u8;
            Color32::from_rgb(
                ch(col.r(), bg.r()),
                ch(col.g(), bg.g()),
                ch(col.b(), bg.b()),
            )
        };
        for col in [
            &mut c.diff,
            &mut c.diff_sel,
            &mut c.added,
            &mut c.added_sel,
            &mut c.removed,
            &mut c.removed_sel,
            &mut c.missing,
            &mut c.missing_sel,
            &mut c.moved,
            &mut c.conflict,
            &mut c.conflict_sel,
        ] {
            *col = away(*col);
        }
        c.text = c.ui.text;
        c.gutter_text = c.ui.text_dim;
        // Brighter highlights must not cost the text on them its contrast: WCAG AA for text.
        let (text, bg) = (c.text, c.text_bg);
        for col in [
            &mut c.diff,
            &mut c.diff_sel,
            &mut c.added,
            &mut c.added_sel,
            &mut c.inline,
            &mut c.inline_sel,
            &mut c.missing,
            &mut c.missing_sel,
            &mut c.moved,
            &mut c.ignored,
            &mut c.conflict,
            &mut c.conflict_sel,
            &mut c.removed,
            &mut c.removed_sel,
            &mut c.inline_removed,
            &mut c.inline_added,
            &mut c.same_text,
        ] {
            *col = readable(*col, text, bg, 4.5);
        }
    }
    // Last, to keep it apart from the line colors as they are drawn: one is made as well
    // where those come too close to the built-in one.
    if !sets_same_text && (new_colors || !stands_apart(c.same_text, &c)) {
        c.same_text = same_text_for(&c, if look.high_contrast { 4.5 } else { 3.0 });
    }
    c
}

/// WCAG contrast ratio of two opaque colors, from 1 to 21.
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let lum = |c: Color32| {
        let ch = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `col`, moved toward the background `bg` just far enough for `text` on it to have a contrast
/// of at least `min`. When no blend gets there, the most readable of those that keep a quarter
/// of `col`, so that the line still shows its kind.
pub(crate) fn readable(col: Color32, text: Color32, bg: Color32, min: f32) -> Color32 {
    let blend = |i: u8| col.lerp_to_gamma(bg, f32::from(i) * 0.05);
    (0..=20)
        .map(blend)
        .find(|&c| contrast_ratio(text, c) >= min)
        .unwrap_or_else(|| {
            (0..=15)
                .map(blend)
                .max_by(|a, b| contrast_ratio(text, *a).total_cmp(&contrast_ratio(text, *b)))
                .unwrap_or(col)
        })
}

/// How far apart two colors are, over their red, green and blue.
fn color_distance(a: Color32, b: Color32) -> i32 {
    let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).abs();
    d(a.r(), b.r()) + d(a.g(), b.g()) + d(a.b(), b.b())
}

/// The colors text can be drawn on in the compare views, other than
/// [`Colors::same_text`]: those of the lines, current ones included, and the highlights.
fn text_backgrounds(c: &Colors) -> [Color32; 18] {
    [
        c.text_bg,
        c.find_hit,
        c.diff,
        c.diff_sel,
        c.added,
        c.added_sel,
        c.removed,
        c.removed_sel,
        c.conflict,
        c.conflict_sel,
        c.moved,
        c.missing,
        c.missing_sel,
        c.ignored,
        c.inline,
        c.inline_sel,
        c.inline_added,
        c.inline_removed,
    ]
}

/// Whether `shade` looks like none of the [`text_backgrounds`] of `c`.
fn stands_apart(shade: Color32, c: &Colors) -> bool {
    text_backgrounds(c)
        .into_iter()
        .all(|o| color_distance(shade, o) > 24)
}

/// A highlight for [`Colors::same_text`] in the colors of `c`: a shade from the background
/// toward the text that keeps a contrast of `min` with it, the first that looks like none of
/// [`text_backgrounds`], or else the one least like them.
fn same_text_for(c: &Colors, min: f32) -> Color32 {
    let others = text_backgrounds(c);
    let nearest = |shade: Color32| others.map(|o| color_distance(shade, o)).into_iter().min();
    let shades = [
        0.22, 0.18, 0.26, 0.15, 0.30, 0.34, 0.12, 0.38, 0.42, 0.10, 0.46,
    ]
    .map(|t| readable(c.text_bg.lerp_to_gamma(c.text, t), c.text, c.text_bg, min));
    shades
        .into_iter()
        .find(|&shade| stands_apart(shade, c))
        .or_else(|| shades.into_iter().max_by_key(|&shade| nearest(shade)))
        .unwrap_or(c.same_text)
}

/// The built-in color behind selected text, in the fields of the application and, unless a
/// theme sets another, in the compare views.
fn selection_fill(dark: bool) -> Color32 {
    if dark {
        rgb(0x34407A)
    } else {
        rgb(0xD6DCFB)
    }
}

fn base_colors(dark: bool, ui: Palette) -> Colors {
    if dark {
        Colors {
            dark,
            diff: rgb(0x223449),
            diff_sel: rgb(0x2D4966),
            added: rgb(0x233C2B),
            added_sel: rgb(0x2A5135),
            inline: rgb(0x315D85),
            inline_sel: rgb(0x4075A4),
            missing: rgb(0x26272C),
            missing_sel: rgb(0x31333A),
            moved: rgb(0x23304A),
            ignored: rgb(0x232428),
            conflict: rgb(0x47272A),
            conflict_sel: rgb(0x5C2C30),
            removed: rgb(0x40262A),
            removed_sel: rgb(0x542D32),
            inline_removed: rgb(0x7C3A40),
            inline_added: rgb(0x2F6E40),
            change_bar: rgb(0x6AA8E8),
            conflict_bar: rgb(0xF2706A),
            gutter_bg: rgb(0x1B1C20),
            gutter_text: rgb(0x5F646E),
            text: rgb(0xDCDFE4),
            text_bg: ui.surface,
            cursor_row: ui.accent,
            selection: selection_fill(true),
            find_hit: rgb(0x2E5F96),
            same_text: rgb(0x4A4D57),
            folder_error: rgb(0x3D2427),
            location_bg: rgb(0x1B1C20),
            viewport: rgb(0xA9B6FF),
            table_grid: rgb(0x34363C),
            ui,
        }
    } else {
        Colors {
            dark,
            diff: rgb(0xE1EFFF),
            diff_sel: rgb(0xC4DEFF),
            added: rgb(0xE6F5D4),
            added_sel: rgb(0xD1EDAD),
            inline: rgb(0xA5CCFF),
            inline_sel: rgb(0x85B8F4),
            missing: rgb(0xF2F3F6),
            missing_sel: rgb(0xE7E9EE),
            moved: rgb(0xE5EDFF),
            ignored: rgb(0xF7F8FA),
            conflict: rgb(0xFFE4E4),
            conflict_sel: rgb(0xFFCACA),
            removed: rgb(0xFDECEC),
            removed_sel: rgb(0xFBD9D9),
            inline_removed: rgb(0xF5B8B8),
            inline_added: rgb(0xB5E3A0),
            change_bar: rgb(0x619BE0),
            conflict_bar: rgb(0xE05252),
            gutter_bg: rgb(0xF8F9FB),
            gutter_text: rgb(0xA2A9B4),
            text: rgb(0x1D2128),
            text_bg: ui.surface,
            cursor_row: ui.accent,
            selection: selection_fill(false),
            find_hit: rgb(0xBBD6FF),
            same_text: rgb(0xCDD1D9),
            folder_error: rgb(0xFFEDED),
            location_bg: rgb(0xF4F5F7),
            viewport: rgb(0x4E62E0),
            table_grid: rgb(0xE6E8EC),
            ui,
        }
    }
}

/// Installs the visual style (colors, spacing, rounding, typography) for the given mode and
/// look; the look also applies to [`palette`] and [`colors`] from now on.
pub fn apply(ctx: &egui::Context, dark: bool, look: Look) {
    LOOK.store(look.bits(), std::sync::atomic::Ordering::Relaxed);
    // Pin egui's own theme so it never swaps in its stock style behind ours.
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    let p = palette(dark);
    let mut style = (*ctx.global_style()).clone();

    style.text_styles = [
        (TextStyle::Small, FontId::proportional(size::caption())),
        (TextStyle::Body, FontId::proportional(size::body())),
        (TextStyle::Button, FontId::proportional(size::body())),
        (TextStyle::Heading, semibold(size::heading())),
        (TextStyle::Monospace, FontId::monospace(size::mono())),
    ]
    .into();

    let s = &mut style.spacing;
    let step = |n: i8| n as f32;
    s.item_spacing = egui::vec2(step(space::MD), step(space::SM));
    s.button_padding = egui::vec2(step(space::CONTROL), step(space::XS));
    s.interact_size = egui::vec2(28.0, 26.0 + grow());
    s.window_margin = Margin::same(space::XXL);
    s.menu_margin = Margin::same(space::SM);
    s.menu_spacing = step(space::XS);
    s.combo_height = 320.0;
    s.icon_width = 16.0;
    s.icon_width_inner = 9.0;
    s.icon_spacing = 6.0;
    s.slider_rail_height = 4.0;
    s.scroll = egui::style::ScrollStyle::thin();

    if look.compact {
        s.item_spacing = egui::vec2(step(space::SM), 3.0);
        s.button_padding = egui::vec2(step(space::MD), step(space::XXS));
        s.interact_size = egui::vec2(24.0, 22.0 + grow());
        s.window_margin = Margin::same(14);
    }

    style.interaction.tooltip_delay = 0.35;
    style.animation_time = if look.reduce_motion { 0.0 } else { 1.0 / 12.0 };
    style.scroll_animation = if look.reduce_motion {
        egui::style::ScrollAnimation::none()
    } else {
        egui::style::ScrollAnimation::default()
    };

    let v = &mut style.visuals;
    *v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.override_text_color = None;
    v.panel_fill = p.surface;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.window_corner_radius = CornerRadius::same(radius::XL);
    v.menu_corner_radius = CornerRadius::same(radius::LG);
    v.window_shadow = Shadow {
        offset: [0, 10],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 120 } else { 38 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 100 } else { 30 }),
    };
    v.window_highlight_topmost = false;
    v.faint_bg_color = p.surface_alt;
    v.extreme_bg_color = p.input;
    v.code_bg_color = p.control;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.danger;
    v.selection.bg_fill = selection_fill(dark);
    v.selection.stroke = Stroke::new(1.0_f32, if dark { rgb(0xDDE3FF) } else { rgb(0x2B3AA8) });
    v.slider_trailing_fill = true;
    v.striped = false;
    v.text_cursor.stroke = Stroke::new(2.0_f32, p.accent);
    // Binning places each glyph at a quarter pixel, which egui's own notes say looks blurrier;
    // glyphs on whole pixels keep their hinted stems sharp. The interface fonts turn it back on
    // for themselves (see `fonts::code_only_fonts`), as their letters are unevenly spaced
    // without it.
    v.text_options.subpixel_binning = false;

    let control = CornerRadius::same(radius::MD);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    w.noninteractive.corner_radius = control;

    w.inactive.bg_fill = p.control;
    w.inactive.weak_bg_fill = p.control;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    w.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    w.inactive.corner_radius = control;
    w.inactive.expansion = 0.0;

    w.hovered.bg_fill = p.control_hover;
    w.hovered.weak_bg_fill = p.control_hover;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
    w.hovered.fg_stroke = Stroke::new(1.5_f32, p.text);
    w.hovered.corner_radius = control;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.control_active;
    w.active.weak_bg_fill = p.control_active;
    w.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    w.active.fg_stroke = Stroke::new(1.5_f32, p.text);
    w.active.corner_radius = control;
    w.active.expansion = 0.0;

    w.open.bg_fill = p.control_hover;
    w.open.weak_bg_fill = p.control_hover;
    w.open.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
    w.open.fg_stroke = Stroke::new(1.0_f32, p.text);
    w.open.corner_radius = control;
    w.open.expansion = 0.0;

    ctx.set_global_style(style);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_color_keeps_its_hue_when_no_blend_is_readable_enough() {
        let (text, bg) = (Color32::from_gray(120), Color32::from_gray(100));
        let col = Color32::from_rgb(200, 40, 40);
        let c = readable(col, text, bg, 4.5);
        assert_ne!(c, bg);
        assert!(c.r() > c.g() + 20, "{c:?} lost its red");
        // A reachable target still moves no further than needed.
        let white = Color32::WHITE;
        assert_eq!(
            readable(Color32::from_gray(30), white, Color32::BLACK, 4.5),
            Color32::from_gray(30)
        );
    }

    #[test]
    fn the_text_cursor_stands_out_on_every_line_color_in_every_look() {
        let mut low = Vec::new();
        for dark in [false, true] {
            for high_contrast in [false, true] {
                let look = Look {
                    high_contrast,
                    ..Default::default()
                };
                let c = colors_for(dark, look);
                let backgrounds = [
                    ("text", c.text_bg),
                    ("diff", c.diff),
                    ("diff_sel", c.diff_sel),
                    ("added", c.added),
                    ("added_sel", c.added_sel),
                    ("inline", c.inline),
                    ("inline_sel", c.inline_sel),
                    ("missing", c.missing),
                    ("missing_sel", c.missing_sel),
                    ("moved", c.moved),
                    ("ignored", c.ignored),
                    ("conflict", c.conflict),
                    ("conflict_sel", c.conflict_sel),
                    ("removed", c.removed),
                    ("removed_sel", c.removed_sel),
                    ("inline_removed", c.inline_removed),
                    ("inline_added", c.inline_added),
                ];
                for (name, bg) in backgrounds {
                    let ratio = contrast_ratio(c.text, bg);
                    // WCAG 2.1: 3:1 for the cursor (1.4.11); the high-contrast look also keeps
                    // the text on every line color at 4.5:1 (1.4.3).
                    let min = if high_contrast { 4.5 } else { 3.0 };
                    if ratio < min {
                        low.push(format!(
                            "dark {dark}, hc {high_contrast}: {name} {ratio:.2}:1"
                        ));
                    }
                }
            }
        }
        assert!(low.is_empty(), "{}", low.join("\n"));
        // The changed words still stand out on their lines in every look.
        for dark in [false, true] {
            for high_contrast in [false, true] {
                let look = Look {
                    high_contrast,
                    ..Default::default()
                };
                let c = colors_for(dark, look);
                let apart = |a: Color32, b: Color32| {
                    let d = |x: u8, y: u8| (x as i32 - y as i32).abs();
                    d(a.r(), b.r()) + d(a.g(), b.g()) + d(a.b(), b.b())
                };
                for (word, line) in [
                    (c.inline, c.diff),
                    (c.inline_sel, c.diff_sel),
                    (c.inline_added, c.added),
                    (c.inline_removed, c.removed),
                ] {
                    assert!(
                        apart(word, line) >= 30,
                        "dark {dark}, {look:?}: {word:?} on {line:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn high_contrast_look_strengthens_the_diff_colors() {
        for dark in [false, true] {
            let plain = colors_for(dark, Look::default());
            let hc = palette_for(
                dark,
                Look {
                    high_contrast: true,
                    ..Default::default()
                },
            );
            let base = palette_for(dark, Look::default());
            let contrast = |p: &Palette| (p.text.r() as i32 - p.surface.r() as i32).abs();
            assert!(contrast(&hc) > contrast(&base));
            let hc_colors = colors_for(
                dark,
                Look {
                    high_contrast: true,
                    ..Default::default()
                },
            );
            let off_bg = |c: &Colors, col: Color32| {
                let d = |x: u8, y: u8| (x as i32 - y as i32).abs();
                d(col.r(), c.text_bg.r()) + d(col.g(), c.text_bg.g()) + d(col.b(), c.text_bg.b())
            };
            for (a, b) in [(hc_colors.diff, plain.diff), (hc_colors.added, plain.added)] {
                assert!(off_bg(&hc_colors, a) > off_bg(&plain, b));
            }
        }
        let compact = Look {
            compact: true,
            ..Default::default()
        };
        assert_eq!(Look::from_bits(compact.bits()), compact);
    }

    #[test]
    fn the_same_text_highlight_is_told_apart_in_every_look() {
        for bits in 0..8 {
            let look = Look::from_bits(bits);
            for dark in [false, true] {
                let c = colors_for(dark, look);
                for hl in text_backgrounds(&c) {
                    assert!(
                        color_distance(c.same_text, hl) > 24,
                        "dark {dark}, {look:?}: same text vanishes on {hl:?}"
                    );
                }
                assert!(contrast_ratio(c.text, c.same_text) >= 4.5);
            }
        }
    }

    #[test]
    fn shipped_themes_show_the_same_text_highlight_in_every_look() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes");
        let mut lost = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let file = path.file_stem().unwrap().to_string_lossy().into_owned();
            let themes = crate::ui::theme_file::read_file(&path).unwrap();
            for (dark, theme) in themes.themes() {
                for bits in 0..8 {
                    let look = Look::from_bits(bits);
                    let c = colors_with(dark, look, &Overrides::of(theme));
                    let min = if look.high_contrast { 4.5 } else { 3.0 };
                    let readable = contrast_ratio(c.text, c.same_text);
                    if readable < min {
                        lost.push(format!("{file} dark={dark} {look:?}: text {readable:.2}:1"));
                    }
                    let nearest = text_backgrounds(&c)
                        .map(|o| color_distance(c.same_text, o))
                        .into_iter()
                        .min();
                    if nearest <= Some(24) {
                        lost.push(format!("{file} dark={dark} {look:?}: {nearest:?}"));
                    }
                }
            }
        }
        lost.sort();
        assert!(lost.is_empty(), "{} lost:\n{}", lost.len(), lost.join("\n"));
    }

    #[test]
    fn a_theme_without_a_same_text_color_gets_one_made_of_its_text_colors() {
        let theme = |colors: &[(&str, &str)]| CustomTheme {
            diff: colors
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        };
        let built_in = custom_colors(true, &theme(&[])).same_text;
        // Other colors leave the built-in one.
        let c = custom_colors(true, &theme(&[("find_hit", "#102030")]));
        assert_eq!(c.same_text, built_in);
        // New text colors bring a highlight between them.
        let own = [("text", "#002B36"), ("text_bg", "#FDF6E3")];
        let c = custom_colors(true, &theme(&own));
        assert_ne!(c.same_text, built_in);
        assert!(color_distance(c.same_text, c.text_bg) > 24);
        assert!(contrast_ratio(c.text, c.same_text) >= 3.0);
        // So does a new application background, which the compare views take.
        let surface = CustomTheme {
            ui: [("surface".to_string(), "#301030".to_string())].into(),
            ..Default::default()
        };
        let c = custom_colors(true, &surface);
        assert_ne!(c.same_text, built_in);
        assert!(color_distance(c.same_text, c.text_bg) > 24);
        // A color the theme sets is taken as it is.
        let set = [own[0], own[1], ("same_text", "#123456")];
        let c = custom_colors(true, &theme(&set));
        assert_eq!(c.same_text, rgb(0x123456));
    }

    #[test]
    fn a_theme_can_set_the_selection_color_of_the_compare_views() {
        for (dark, built_in) in [(false, 0xD6DCFB), (true, 0x34407A)] {
            let plain = custom_colors(dark, &CustomTheme::default());
            assert_eq!(plain.selection, rgb(built_in));
            // The fields of the application keep the built-in one.
            assert_eq!(selection_fill(dark), rgb(built_in));
            let theme = CustomTheme {
                diff: [("selection".to_string(), "#80A040".to_string())].into(),
                ..Default::default()
            };
            let c = custom_colors(dark, &theme);
            assert_eq!(c.selection, rgb(0x80A040));
            assert_eq!(c.same_text, plain.same_text);
        }
    }

    #[test]
    fn control_states_are_told_apart_in_every_look() {
        let dist = |a: Color32, b: Color32| {
            let d = |x: u8, y: u8| (x as i32 - y as i32).abs();
            d(a.r(), b.r()) + d(a.g(), b.g()) + d(a.b(), b.b())
        };
        for bits in 0..8 {
            for dark in [false, true] {
                let p = palette_for(dark, Look::from_bits(bits));
                // Rest, hover and pressed differ, for neutral and accent controls.
                assert!(dist(p.control, p.control_hover) > 10);
                assert!(dist(p.control_hover, p.control_active) > 10);
                assert!(dist(p.accent, p.accent_hover) > 20);
                assert!(dist(p.accent_hover, p.accent_pressed) > 20);
                // Disabled labels are dimmer than secondary text but still readable.
                assert!(dist(p.text_disabled, p.surface) < dist(p.text_dim, p.surface));
                assert!(dist(p.text_disabled, p.surface) > 120);
                // Sides keep distinct identity colors.
                assert!(dist(p.sides[0], p.sides[1]) > 60 && dist(p.sides[1], p.sides[2]) > 60);
            }
        }
    }
}
